import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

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
  const result = command && spawnSync(command[0], command.slice(1), {
    cwd: root,
    stdio: filtered ? ['inherit', 'pipe', 'inherit'] : 'inherit',
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });
  if (filtered && result?.stdout) process.stdout.write(result.stdout);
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
