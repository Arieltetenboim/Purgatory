import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { selectProfiles } from './ci-gates.mjs';
import { runCommand } from './quality-gates.mjs';

assert.deepEqual(selectProfiles(['tools/Character part lab/runtime.js']), ['character-lab']);
assert.deepEqual(selectProfiles(['apps/client/src/character_presentation/compose.rs']), ['character']);
assert.deepEqual(selectProfiles(['tools/authoring_chart.js']), ['items', 'mobs']);
assert.deepEqual(selectProfiles(['tools/item_lab/a.py', 'tools/item_lab/b.py']), ['items']);
assert.deepEqual(selectProfiles(['tools/item_lab/a.py', 'crates/protocol/src/lib.rs']), ['full']);
assert.deepEqual(selectProfiles([]), ['full']);

const captured = await runCommand(
  [process.execPath, '-e', 'process.stdout.write("test result: ok. 3 passed;\\n")'],
  { capture: true },
);
assert.equal(captured.status, 0);
assert.match(captured.stdout, /test result: ok\. 3 passed;/);

// A grandchild that inherits the pipes and outlives Cargo must not keep the
// runner waiting. This is the PostgreSQL restart hang.
const dir = mkdtempSync(join(tmpdir(), 'purgatory-gate-'));
const pidFile = join(dir, 'grandchild.pid');
const parent = `
const { spawn } = require('child_process');
const fs = require('fs');
const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {
  stdio: 'inherit',
  detached: true,
});
child.unref();
fs.writeFileSync(${JSON.stringify(pidFile)}, String(child.pid));
process.exit(0);
`;
const started = Date.now();
const hung = await runCommand([process.execPath, '-e', parent], { capture: true });
assert.equal(hung.status, 0);
assert.ok(Date.now() - started < 5000, 'runner waited for a grandchild to close the pipe');
try {
  process.kill(Number(readFileSync(pidFile, 'utf8')));
} catch (err) {
  if (err.code !== 'ESRCH') throw err;
}
rmSync(dir, { recursive: true, force: true });
