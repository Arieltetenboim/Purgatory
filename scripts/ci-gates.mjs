import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const { profiles } = JSON.parse(readFileSync(new URL('quality-gates.json', import.meta.url)));

// Only opt in when the path has a known owner. Deletions and both sides of
// renames participate, so moving a file across boundaries cannot hide changes.
export function selectProfiles(paths) {
  const selected = new Set();
  for (const path of paths) {
    const owners = profiles.filter(profile => profile.paths?.some(rule =>
      rule.endsWith('/') ? path.startsWith(rule) : path === rule));
    if (!owners.length) return ['full'];
    for (const owner of owners) selected.add(owner.name);
  }
  return selected.size ? [...selected].sort() : ['full'];
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const base = process.argv[2];
  if (!/^[a-f0-9]{40}$/i.test(base ?? '')) throw new Error('Expected a base commit SHA.');
  const names = execFileSync('git', ['diff', '--no-renames', '--name-only', '-z', base, 'HEAD']);
  console.log(selectProfiles(names.toString().split('\0').filter(Boolean)).join(' '));
}
