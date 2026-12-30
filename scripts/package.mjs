import { spawnSync } from 'node:child_process';

const command = { darwin: 'package:tauri:mac', win32: 'package:tauri:win' }[process.platform];
const result = spawnSync(process.execPath, [process.env.npm_execpath, 'run', command ?? 'tauri', ...(!command ? ['--', 'build'] : [])], { stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
