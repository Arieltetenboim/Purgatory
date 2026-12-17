import { readFileSync } from 'node:fs';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const { profiles, steps } = JSON.parse(readFileSync(new URL('quality-gates.json', import.meta.url)));
const args = process.argv.slice(2);
if (args.length === 1 && args[0] === '--list') {
  for (const { name, description } of profiles) console.log(name.padEnd(16), description);
  process.exit(0);
}

const planOnly = args.includes('--plan');
const topics = args.filter(arg => arg !== '--plan');
if (!topics.length) topics.push('full');
const selected = new Set();
for (const topic of topics) {
  const profile = profiles.find(p => p.name === topic);
  if (!profile) {
    console.error('Unknown gate profile: ' + topic + '. Use --list.');
    process.exit(2);
  }
  for (const id of profile.steps) selected.add(id);
}

function python() {
  const candidates = process.platform === 'win32'
    ? [['py', '-3'], ['python'], ['python3']] : [['python3'], ['python']];
  return candidates.find(([bin, ...prefix]) =>
    spawnSync(bin, [...prefix, '-c', 'import sys; sys.exit(sys.version_info.major != 3)']).status === 0);
}

// Cargo's filtered tests are captured so a filter that matches nothing is a
// failure. The capture must not wait for the pipes to close: a test can start
// PostgreSQL, and that server inherits the pipe. Waiting for EOF then hangs
// after Cargo has already exited.
export function runCommand(command, { capture = false, cwd = root } = {}) {
  return new Promise((resolve) => {
    const child = spawn(command[0], command.slice(1), {
      cwd,
      stdio: capture ? ['inherit', 'pipe', 'pipe'] : 'inherit',
      windowsHide: true,
    });
    let stdout = '';
    let settled = false;
    const finish = (status, error) => {
      if (settled) return;
      settled = true;
      resolve({ status: status ?? 1, error, stdout });
    };
    if (capture) {
      child.stdout.setEncoding('utf8');
      child.stderr.setEncoding('utf8');
      child.stdout.on('data', (chunk) => {
        process.stdout.write(chunk);
        stdout = (stdout + chunk).slice(-65536);
      });
      child.stderr.on('data', (chunk) => {
        process.stderr.write(chunk);
      });
    }
    child.on('error', (error) => finish(1, error));
    child.on('exit', (status) => {
      if (!capture) {
        finish(status);
        return;
      }
      const stopWaiting = setTimeout(() => {
        child.stdout.destroy();
        child.stderr.destroy();
        finish(status);
      }, 500);
      let pending = 2;
      const closed = () => {
        pending -= 1;
        if (pending > 0) return;
        clearTimeout(stopWaiting);
        finish(status);
      };
      child.stdout.on('close', closed);
      child.stderr.on('close', closed);
    });
  });
}

const invokedDirectly = process.argv[1]
  && import.meta.url === pathToFileURL(process.argv[1]).href;

if (invokedDirectly) {
for (const id of selected) console.log('HUB_GATE|PLAN|' + id + '|' + steps[id][0]);
for (const id of selected) {
  const [label, tool, ...params] = steps[id];
  if (tool === 'cargo-filter') params.unshift('--locked');
  if (tool === 'cargo' && params[0] !== 'fmt') params.splice(1, 0, '--locked');
  if (planOnly) {
    const prefix = tool === 'cargo-filter' ? ['cargo', 'test']
      : tool === 'unittest' ? ['python', 'scripts/run_unittest.py'] : [tool];
    console.log([...prefix, ...params].map(arg => /\s/.test(arg) ? JSON.stringify(arg) : arg).join(' '));
    continue;
  }
  console.log('HUB_GATE|START|' + id + '|' + label);
  let command = [tool === 'node' ? process.execPath : tool, ...params];
  if (tool === 'python') {
    const interpreter = python();
    command = interpreter && [...interpreter, ...params];
  }
  if (tool === 'unittest') {
    const interpreter = python();
    command = interpreter && [...interpreter, 'scripts/run_unittest.py', ...params];
  }
  if (tool === 'cargo-filter') command = ['cargo', 'test', ...params];
  if (id.startsWith('db-') && !process.env.PURGATORY_TEST_DATABASE_URL) {
    console.error('Set PURGATORY_TEST_DATABASE_URL to a disposable test database.');
    command = null;
  }
  const filtered = tool === 'cargo-filter';
  const result = command && await runCommand(command, { capture: filtered });
  const empty = filtered && result?.status === 0 &&
    !/^test result: ok\. [1-9]\d* passed;/m.test(result.stdout);
  if (empty) console.error('No passing Rust tests matched this gate.');
  if (empty || result?.status !== 0) {
    if (tool === 'unittest' && !command) console.error('Python 3 is required.');
    if (result?.error) console.error(result.error.message);
    console.log('HUB_GATE|FAIL|' + id + '|' + label);
    process.exit(result?.status || 1);
  }
  console.log('HUB_GATE|PASS|' + id + '|' + label);
}
if (!planOnly) console.log('HUB_GATE|DONE|quality|Quality Gate');
}
