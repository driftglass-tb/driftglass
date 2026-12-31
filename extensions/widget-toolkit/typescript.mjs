// Gets the TypeScript compiler, which is too large to be in the catalog.

import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { gunzipSync } from 'node:zlib';

const version = '5.9.3';
const address = `https://registry.npmjs.org/typescript/-/typescript-${version}.tgz`;
const checksum = 'jl1vZzPDinLr9eUt3J/t7V6FgNEw9QjvBPdysz9KfQDD41fQrC2Y4vKQdiaUpFT4bXlb1RHhLpp8wtm6M5TgSw==';

const home = join(process.env.LOCALAPPDATA ?? '.', 'Driftglass', 'toolkit');
const folder = resolve(process.env.DRIFTGLASS_TYPESCRIPT ?? join(home, `typescript-${version}`));

export const about = `TypeScript ${version}, about 4 MB, from npmjs.org`;
export const isThere = () => existsSync(join(folder, 'lib', 'typescript.js'));
export const load = () => createRequire(import.meta.url)(join(folder, 'lib', 'typescript.js'));

export async function download() {
  const reply = await fetch(address);
  if (!reply.ok) throw new Error(`The download failed: HTTP ${reply.status}`);
  const packed = Buffer.from(await reply.arrayBuffer());
  if (createHash('sha512').update(packed).digest('base64') !== checksum) {
    throw new Error('The download isn’t what it should be, so it wasn’t used.');
  }
  // Under another name until all of it is there.
  const unfinished = `${folder}.new`;
  rmSync(unfinished, { recursive: true, force: true });
  for (const [name, content] of unpack(gunzipSync(packed))) {
    // Only what's needed: the compiler, and the types of the language itself.
    if (!/^package\/(lib\/(typescript\.js|lib\.[\w.]+\.d\.ts)|LICENSE\.txt|package\.json)$/.test(name)) continue;
    const path = join(unfinished, name.slice('package/'.length));
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content);
  }
  renameSync(unfinished, folder);
}

/** The files in a tar archive. */
function* unpack(archive) {
  for (let at = 0; at + 512 <= archive.length && archive[at]; ) {
    const text = (from, to) => archive.toString('utf8', at + from, at + to).split('\0')[0];
    const size = Number.parseInt(text(124, 136), 8);
    yield [text(0, 100), archive.subarray(at + 512, at + 512 + size)];
    at += 512 + Math.ceil(size / 512) * 512;
  }
}
