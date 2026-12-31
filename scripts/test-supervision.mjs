import assert from 'node:assert/strict';
import { spawn, spawnSync, execFile } from 'node:child_process';
import { appendFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';

const binary = path.resolve(process.argv[2]);
const root = mkdtempSync(path.join(process.env.PROCWATCH_TEST_TMPDIR ?? (process.platform === 'win32' ? tmpdir() : '/tmp'), 'pw-owner-'));
const env = { ...process.env, PROCWATCH_HOME: root };
for (const key of ['PROCWATCH_ENV', 'PROMON_ENV', 'NODE_ENV']) delete env[key];
const options = { cwd: root, env, encoding: 'utf8', timeout: 30000 };
const children = new Set();
const parse = result => {
  const json = JSON.parse(result.stdout);
  return json.payload ?? json;
};
const run = (...args) => {
  const result = spawnSync(binary, ['--json', ...args], options);
  assert.equal(result.status, 0, `${args.join(' ')}\n${result.stderr}\n${result.stdout}`);
  return parse(result);
};
const list = () => run('list').processes;
const config = (name, extra = {}) => {
  const file = path.join(root, `ecosystem.config.${name}.json`);
  writeFileSync(file, JSON.stringify({ apps: [{ name, script: 'server.cjs', ...extra }] }));
  return file;
};
const wait = async (description, predicate) => {
  for (let i = 0; i < 120; i++) { if (predicate()) return; await delay(100); }
  throw new Error(`timed out: ${description}`);
};
const background = (...args) => {
  const child = spawn(binary, args, { ...options, stdio: 'pipe', timeout: undefined });
  children.add(child);
  let output = '';
  child.stdout.on('data', data => { output += data; });
  child.stderr.on('data', data => { output += data; });
  child.output = () => output;
  return child;
};
const stopChild = async child => {
  if (child.exitCode === null && child.signalCode === null) {
    if (process.platform === 'win32') spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F']);
    else child.kill('SIGTERM');
  }
  await wait('supervisor exit', () => child.exitCode !== null || child.signalCode !== null);
  children.delete(child);
};
const log = name => { try { return readFileSync(path.join(root, 'logs', name, 'out.log'), 'utf8'); } catch { return ''; } };

try {
  writeFileSync(path.join(root, 'server.cjs'), "process.title = 'renamed server'; console.log('ready', process.pid); setInterval(() => {}, 1000);\n");
  const independent = config('independent');
  const replies = await Promise.all(Array.from({ length: 4 }, () => promisify(execFile)(binary, ['--json', 'start', independent], options)));
  const pids = replies.map(reply => parse(reply).started[0].pid);
  assert.equal(new Set(pids).size, 1, 'independent CLI starts must share one PID');
  await wait('standalone ready', () => log('independent').includes('ready'));
  assert.equal(list()[0].status, 'running', 'a changed process.title must not lose ownership');
  assert.equal(run('start', independent).started[0].pid, pids[0]);
  assert.equal(log('independent').trim().split('\n').length, 1, 'only one child was spawned');
  await Promise.all([0, 1].map(() => promisify(execFile)(binary, ['--json', 'restart', independent], options)));
  assert.equal(list().length, 1);
  const runningPid = list()[0].pid;
  const rejected = spawnSync(binary, ['start', '--wait', independent], options);
  assert.notEqual(rejected.status, 0);
  assert.equal(list()[0].pid, runningPid, 'failed foreground start must preserve existing record');
  run('stop', 'all');

  if (process.platform !== 'win32') {
    // The parent quits on SIGTERM. Its child requires escalation to the same
    // process group even after the group leader no longer exists.
    writeFileSync(path.join(root, 'tree.cjs'), `
      require('node:child_process').spawn(process.execPath, ['-e',
        'process.on("SIGTERM", () => {}); console.log(process.pid); setTimeout(() => process.exit(), 30000);'
      ], { stdio: 'inherit' });
    `);
    run('start', config('tree', { script: 'tree.cjs' }));
    await wait('child process ready', () => Number(log('tree')) > 1);
    const descendant = Number(log('tree'));
    run('stop', 'tree');
    await wait('SIGTERM-resistant child stopped', () => {
      const ps = spawnSync('ps', ['-p', String(descendant), '-o', 'stat='], { encoding: 'utf8' });
      return ps.status === 1 || ps.stdout.trim().startsWith('Z');
    });
  }

  // Natural exit tests lock release on Windows too, without requiring a console signal.
  writeFileSync(path.join(root, 'finite.cjs'), "console.log('ready'); setInterval(() => { if (require('node:fs').existsSync('exit-foreground')) process.exit(0); }, 100);\n");
  const finite = config('foreground', { script: 'finite.cjs', restart: { autorestart: false } });
  const foreground = background('start', '--wait', finite);
  await wait('foreground ready', () => list().some(p => p.name === 'foreground'));
  const foregroundPid = list()[0].pid;
  for (const args of [['start', '--wait', finite], ['restart', finite], ['stop', 'foreground']]) {
    const rejected = spawnSync(binary, args, options);
    assert.notEqual(rejected.status, 0, `must reject competing owner: ${args}`);
    assert.match(rejected.stderr, /owned by another supervisor/);
    assert.equal(list()[0].pid, foregroundPid);
  }
  writeFileSync(path.join(root, 'exit-foreground'), 'exit');
  await wait('natural foreground cleanup', () => foreground.exitCode !== null);
  children.delete(foreground);
  assert.equal(list().length, 0);
  rmSync(path.join(root, 'exit-foreground'));
  run('start', finite);
  run('stop', 'all');

  const watched = config('watched', { watch: { paths: ['server.cjs'], debounce_ms: 200 } });
  const watcher = background('watch', watched, '--interval-ms', '100');
  await wait('watch ready', () => list().some(p => p.name === 'watched'));
  const watchPid = list()[0].pid;
  appendFileSync(path.join(root, 'server.cjs'), '// watch edit\n');
  await wait('standalone watch restart', () => list().some(p => p.name === 'watched' && p.pid !== watchPid));
  assert.notEqual(spawnSync(binary, ['watch', watched], options).status, 0);
  await stopChild(watcher);
  if (process.platform !== 'win32') assert.equal(list().length, 0, 'watch shutdown cleans its children');
  run('stop', 'all');

  const foregroundWatchConfig = config('foreground-watch', {
    script: 'finite.cjs', watch: { paths: ['finite.cjs'], debounce_ms: 100 },
    restart: { autorestart: false, restart_delay_ms: 100 },
  });
  const foregroundWatch = background('start', '--wait', foregroundWatchConfig);
  await wait('foreground watch ready', () => list().some(p => p.name === 'foreground-watch'));
  const foregroundWatchPid = list()[0].pid;
  appendFileSync(path.join(root, 'finite.cjs'), '// foreground watch edit\n');
  await wait('foreground watch restart', () => list().some(p => p.name === 'foreground-watch' && p.pid !== foregroundWatchPid));
  writeFileSync(path.join(root, 'exit-foreground'), 'exit');
  await wait('foreground watch cleanup', () => foregroundWatch.exitCode !== null);
  assert.equal(foregroundWatch.exitCode, 0, foregroundWatch.output());
  children.delete(foregroundWatch);
  assert.equal(list().length, 0);

  // Configured daemon watch requires no second supervisor.
  run('daemon', 'start', watched);
  const limited = config('limited', { restart: { autorestart: false, max_restarts: 0 } });
  const limitedPid = run('start', limited).started[0].pid;
  const overLimit = spawnSync(binary, ['restart', 'limited'], options);
  assert.notEqual(overLimit.status, 0);
  assert.match(overLimit.stderr, /max_restarts=0/);
  assert.equal(list().find(p => p.name === 'limited' && p.status === 'running')?.pid, limitedPid,
    'rejecting restart must not kill a healthy app');
  run('stop', 'limited');
  let before = list().find(p => p.name === 'watched').pid;
  writeFileSync(path.join(root, 'ignored.txt'), 'ignored');
  await delay(1300);
  assert.equal(list().find(p => p.name === 'watched').pid, before);
  appendFileSync(path.join(root, 'server.cjs'), '// daemon edit\n');
  await wait('daemon watch restart', () => list().some(p => p.name === 'watched' && p.pid !== before));
  before = list().find(p => p.name === 'watched').pid;
  run('watch', watched); // Routes to daemon and returns; never creates another watcher.
  assert.equal(list().find(p => p.name === 'watched').pid, before);
  run('stop', 'watched');
  appendFileSync(path.join(root, 'server.cjs'), '// stopped edit\n');
  await delay(2300);
  assert.equal(list().length, 0, 'file edits must not resurrect stopped desired apps');
  const enabledLater = config('enabled-later', { watch: false });
  run('start', enabledLater);
  run('watch', enabledLater);
  const enabledPid = list().find(p => p.name === 'enabled-later').pid;
  appendFileSync(path.join(root, 'server.cjs'), '// immediate edit after watch activation\n');
  await wait('watch activation baseline', () => list().some(p => p.name === 'enabled-later' && p.pid !== enabledPid));
  run('stop', 'enabled-later');

  const cluster = config('watch-cluster', { exec_mode: 'cluster', instances: 2,
    watch: { paths: ['server.cjs'], debounce_ms: 200, reload: true } });
  run('start', cluster);
  await wait('cluster workers ready', () => (log('watch-cluster').match(/ready/g) ?? []).length >= 2);
  const master = list().find(p => p.name === 'watch-cluster').pid;
  appendFileSync(path.join(root, 'server.cjs'), '// cluster reload edit\n');
  await wait('cluster watch reload', () => (log('watch-cluster').match(/ready/g) ?? []).length >= 4);
  assert.equal(list().find(p => p.name === 'watch-cluster').pid, master);
  run('stop', 'watch-cluster');
  run('daemon', 'stop');

  // Restore lookup and state before JS config loading, even with an empty SCM-like environment.
  const runtimeEnv = path.join(root, 'service-env.json');
  const serviceConfig = path.join(root, 'ecosystem.config.service.cjs');
  writeFileSync(serviceConfig, "module.exports = { apps: [{ name: 'service', script: 'server.cjs', env_production: { FROM_OVERLAY: 'yes' } }] };\n");
  writeFileSync(runtimeEnv, JSON.stringify({
    PATH: path.dirname(process.execPath), PROCWATCH_HOME: root,
    PROCWATCH_NODE_PATH: process.execPath, PROCWATCH_ENV: 'production',
    ...Object.fromEntries(['PROCWATCH_NODE_SUPPORT_LOADER', 'PROCWATCH_CLUSTER_SHIM'].filter(key => env[key]).map(key => [key, env[key]])),
  }));
  const restored = spawnSync(binary, ['--json', '--service-env', runtimeEnv, 'validate', serviceConfig], {
    ...options, env: { PATH: '', SYSTEMROOT: process.env.SYSTEMROOT, TEMP: tmpdir() },
  });
  assert.equal(restored.status, 0, restored.stderr);
  assert.equal(parse(restored).apps[0].env.FROM_OVERLAY, 'yes');
  console.log(`Supervision regression checks passed on ${process.platform}/${process.arch}`);
} catch (error) {
  for (const child of children) console.error(child.output());
  try { console.error(readFileSync(path.join(root, 'daemon/daemon.log'), 'utf8')); } catch {}
  throw error;
} finally {
  for (const child of children) await stopChild(child);
  spawnSync(binary, ['daemon', 'stop'], options);
  spawnSync(binary, ['stop', 'all'], options);
  rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
