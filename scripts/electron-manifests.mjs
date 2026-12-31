// Electron 2.3.x uses YAML and selects Apple Silicon by "arm64" in the ZIP name.
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.argv[2];
const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url)));
const latest = JSON.parse(readFileSync(join(dir, 'latest.json')));
if (latest.version !== version || !/^\d+\.\d+\.\d+$/.test(version)) {
  throw new Error('Expected matching stable Tauri and Electron release versions');
}
const date = new Date(latest.pub_date).toISOString();
const windows = new URL(latest.platforms['windows-x86_64'].url);
const installer = windows.pathname.split('/').pop();
if (!/^[\w.-]+-setup\.exe$/i.test(installer) ||
    !windows.pathname.endsWith('/download/v' + version + '/' + installer)) {
  throw new Error('Expected the Windows NSIS installer for this tag');
}

function manifest(names) {
  const files = names.map(name => {
    const data = readFileSync(join(dir, name));
    if (!data.length) throw new Error('Empty release file: ' + name);
    const sha512 = createHash('sha512').update(data).digest('base64');
    return { name, sha512, size: data.length };
  });
  return [
    'version: ' + version,
    'files:',
    ...files.flatMap(f => ['  - url: ' + f.name, '    sha512: ' + f.sha512, '    size: ' + f.size]),
    'path: ' + files[0].name,
    'sha512: ' + files[0].sha512,
    "releaseDate: '" + date + "'",
    ''
  ].join('\n');
}

const win = manifest([installer]);
const mac = manifest(['MacDrop-' + version + '-arm64-mac.zip', 'MacDrop-' + version + '-macOS-Intel.zip']);
writeFileSync(join(dir, 'latest.yml'), win);
writeFileSync(join(dir, 'latest-mac.yml'), mac);
