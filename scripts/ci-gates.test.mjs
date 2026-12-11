import assert from 'node:assert/strict';
import { selectProfiles } from './ci-gates.mjs';

assert.deepEqual(selectProfiles(['tools/Character part lab/runtime.js']), ['character-lab']);
assert.deepEqual(selectProfiles(['apps/client/src/character_presentation/compose.rs']), ['character']);
assert.deepEqual(selectProfiles(['tools/test_authoring_chart.mjs']), ['items', 'mobs']);
assert.deepEqual(selectProfiles(['tools/item_lab/a.py', 'tools/item_lab/b.py']), ['items']);
assert.deepEqual(selectProfiles(['tools/item_lab/a.py', 'crates/protocol/src/lib.rs']), ['full']);
assert.deepEqual(selectProfiles([]), ['full']);
