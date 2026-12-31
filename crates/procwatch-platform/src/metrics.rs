use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub struct ProcessMetrics {
    pub uptime_ms: u64,
    pub memory_bytes: u64,
    pub cpu_percent: f32,
}

#[derive(Default)]
struct Sampler {
    system: sysinfo::System,
    sampled_at: Option<Instant>,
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
        let needs_baseline = ids.iter().any(|pid| sampler.system.process(*pid).is_none());
        if needs_baseline {
            refresh(&mut sampler, &ids);
            std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        }
        if sampler
            .sampled_at
            .is_none_or(|at| at.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL)
        {
            refresh(&mut sampler, &ids);
        }
        pids.into_iter()
            .filter_map(|pid| {
                sampler
                    .system
                    .process(sysinfo::Pid::from_u32(pid))
                    .map(|process| {
                        (
                            pid,
                            ProcessMetrics {
                                uptime_ms: process.run_time().saturating_mul(1000),
                                memory_bytes: process.memory(),
                                cpu_percent: process.cpu_usage(),
                            },
                        )
                    })
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

fn refresh(sampler: &mut Sampler, pids: &[sysinfo::Pid]) {
    sampler.system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(pids),
        true,
        sysinfo::ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory(),
    );
    sampler.sampled_at = Some(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;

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
