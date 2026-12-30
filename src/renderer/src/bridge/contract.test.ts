import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';

it('registers every renderer command with Tauri', () => {
  const bridge = readFileSync('src/renderer/src/bridge/index.ts', 'utf8');
  const rust = readFileSync('src-tauri/src/lib.rs', 'utf8');
  const commands = Array.from(bridge.matchAll(/(?:invokeTauri|tauriCore\.invoke(?:<[^\n]+?>)?)\('([a-z_]+)'/g), m => m[1]);
  const handlers = rust.split('tauri::generate_handler![')[1].split(']')[0];
  expect(commands).toContain('pair_device');
  expect(commands).toContain('send_dropped_files');
  expect(commands).toContain('check_for_updates');
  for (const name of commands) expect(handlers).toContain('::' + name + ',');
});

it('keeps the frontend, bundle and Rust versions in sync', () => {
  const pkg = JSON.parse(readFileSync('package.json', 'utf8'));
  const bundle = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
  expect(bundle.version).toBe(pkg.version);
  expect(readFileSync('src-tauri/Cargo.toml', 'utf8').match(/^version = "([^"]+)"/m)?.[1]).toBe(pkg.version);
  expect(bundle.plugins.updater.pubkey).toBeTypeOf('string');
});
