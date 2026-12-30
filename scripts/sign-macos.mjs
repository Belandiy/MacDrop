import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

const bundle = process.argv[2];
if (!bundle?.endsWith('/MacDrop.app')) throw new Error('Expected a MacDrop.app bundle');
const { identifier } = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url)));
function codesign(...args) {
  const result = spawnSync('/usr/bin/codesign', [...args, bundle], { encoding: 'utf8' });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr || 'codesign failed');
}
codesign('--force', '--sign', '-', '--identifier', identifier);
codesign('--verify', '--strict');
console.log('Local signature verified:', bundle);
