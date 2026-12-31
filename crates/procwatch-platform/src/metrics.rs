use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct ProcessMetrics {
    pub uptime_ms: u64,
    pub memory_bytes: u64,
    pub cpu_percent: f32,
}

#[derive(Default)]
struct Sampler {
    samples: HashMap<u32, Sample>,
    sampled_at: Option<Instant>,
}

struct Sample {
    started_at: u64,
    cpu_ms: u64,
    metrics: ProcessMetrics,
}

// sysinfo treats zero previous Linux user/system ticks as an uninitialized
// sample. A process launched just before the first refresh can legitimately
// have zero ticks. Track the presence of the baseline separately from its value.
fn cpu_percent(previous_ms: u64, current_ms: u64, elapsed: Duration) -> f32 {
    if elapsed.is_zero() {
        return 0.0;
    }
    (current_ms.saturating_sub(previous_ms) as f64 * 100.0 / (1000.0 * elapsed.as_secs_f64()))
        as f32
}

/// CPU counters need two refreshes separated by the OS sampling interval.
/// Keep counters between daemon/TUI requests and warm up new standalone queries.
pub async fn sample_process_metrics(pids: Vec<u32>) -> HashMap<u32, ProcessMetrics> {
    if pids.is_empty() {
        return HashMap::new();
    }
    tokio::task::spawn_blocking(move || {
        static SAMPLER: OnceLock<Mutex<Sampler>> = OnceLock::new();
        let mut sampler = SAMPLER
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ids: Vec<_> = pids.iter().copied().map(sysinfo::Pid::from_u32).collect();
        let new_pids = pids.iter().any(|pid| !sampler.samples.contains_key(pid));
        if new_pids
            || sampler
                .sampled_at
                .is_none_or(|at| at.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL)
        {
            let warming_up = refresh(&mut sampler, &ids);
            if warming_up {
                std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
                refresh(&mut sampler, &ids);
            }
        }
        pids.into_iter()
            .filter_map(|pid| {
                sampler
                    .samples
                    .get(&pid)
                    .map(|sample| (pid, sample.metrics))
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn refresh(sampler: &mut Sampler, pids: &[sysinfo::Pid]) -> bool {
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(pids),
        true,
        sysinfo::ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory(),
    );
    let now = Instant::now();
    let elapsed = sampler
        .sampled_at
        .map(|at| now.duration_since(at))
        .unwrap_or_default();
    let mut warming_up = false;
    let mut samples = HashMap::with_capacity(pids.len());
    for &id in pids {
        let Some(process) = system.process(id) else {
            continue;
        };
        let pid = id.as_u32();
        let started_at = process.start_time();
        let cpu_ms = process.accumulated_cpu_time();
        let cpu_percent = match sampler
            .samples
            .get(&pid)
            .filter(|s| s.started_at == started_at)
        {
            Some(previous) => cpu_percent(previous.cpu_ms, cpu_ms, elapsed),
            None => {
                warming_up = true;
                0.0
            }
        };
        samples.insert(
            pid,
            Sample {
                started_at,
                cpu_ms,
                metrics: ProcessMetrics {
                    uptime_ms: process.run_time().saturating_mul(1000),
                    memory_bytes: process.memory(),
                    cpu_percent,
                },
            },
        );
    }
    sampler.sampled_at = Some(now);
    sampler.samples = samples;
    warming_up
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_new_processes_from_zero_cpu_ticks() {
        let elapsed = Duration::from_millis(200);
        assert_eq!(cpu_percent(0, 180, elapsed), 90.0);
        assert_eq!(cpu_percent(0, 0, elapsed), 0.0);
        assert_eq!(cpu_percent(500, 800, elapsed), 150.0);
        assert_eq!(cpu_percent(500, 0, elapsed), 0.0);
    }

    #[tokio::test]
    async fn samples_cpu_activity_on_first_query() {
        let busy = std::thread::spawn(|| {
            let start = Instant::now();
            while start.elapsed() < std::time::Duration::from_secs(2) {
                std::hint::black_box(37_u64.wrapping_mul(71));
            }
        });
        let samples = sample_process_metrics(vec![std::process::id()]).await;
        let sample = samples.get(&std::process::id()).unwrap();
        assert!(sample.memory_bytes > 0);
        assert!(sample.cpu_percent > 0.0, "{sample:?}");
        busy.join().unwrap();
    }
}
