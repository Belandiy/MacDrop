const fs = require('node:fs');
const path = require('node:path');
const { version } = require('../package.json');

const target = process.argv.find(arg => arg.startsWith('--target='))?.slice(9) || '';
if (target && !/^[a-z0-9_]+-pc-windows-(msvc|gnu)$/.test(target)) throw new Error('Invalid Windows target');
const release = path.resolve(__dirname, '../release');
const build = path.resolve(__dirname, '../src-tauri/target', target, 'release');
const source = path.join(build, 'macdrop.exe');
const nsis = path.join(build, 'bundle/nsis');
const outputs = ['MacDrop-portable.exe', 'MacDrop-' + version + '-portable.exe'];
if (!fs.statSync(source).isFile()) throw new Error('Missing Windows executable');
fs.mkdirSync(release, { recursive: true });
for (const name of outputs) fs.copyFileSync(source, path.join(release, name));
if (!process.argv.includes('--portable-only')) {
  const installers = fs.readdirSync(nsis).filter(name => name.endsWith('.exe') && name.includes(version));
  if (!installers.length) throw new Error('No NSIS installer for ' + version);
  for (const name of installers) fs.copyFileSync(path.join(nsis, name), path.join(release, name));
}
console.log('Windows output:', release);
