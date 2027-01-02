// What compiler.mjs uses of Node.js, for running it in Driftglass. `host` has the rest.

const failed = (path) => { throw new Error(`${path} can’t be read.`); };

/** With only what's used, which throws like the real one if there are too few bytes. */
class Buffer extends Uint8Array {
  static byteLength(text) { return host.size_of(text); }
  #number(at, count, isLittle) {
    if (!(at >= 0 && at + count <= this.length)) throw new RangeError('That’s outside of it.');
    let number = 0;
    for (let index = 0; index < count; index++) number = number * 256 + this[isLittle ? at + count - 1 - index : at + index];
    return number;
  }
  readUInt16BE(at) { return this.#number(at, 2, false); }
  readUInt16LE(at) { return this.#number(at, 2, true); }
  readUInt32BE(at) { return this.#number(at, 4, false); }
  readUInt32LE(at) { return this.#number(at, 4, true); }
  readUIntLE(at, count) { return this.#number(at, count, true); }
  toString(kind, from = 0, to = this.length) {
    if (kind === 'latin1') return String.fromCharCode(...this.subarray(from, to));
    if (kind !== 'base64') throw new Error(`There’s no ${kind} here.`);
    return host.base64(this);
  }
}

const tidy = (path) => {
  const parts = [];
  const [start, rest] = /^(\/\/|[a-z]:\/|\/)?(.*)$/is.exec(path.replaceAll('\\', '/')).slice(1);
  for (const part of rest.split('/')) {
    if (part === '..') parts.pop();
    else if (part && part !== '.') parts.push(part);
  }
  return (start ?? '') + parts.join('/');
};
const isWhole = (path) => /^([a-z]:)?[\\/]/i.test(path);

globalThis.Buffer = Buffer;
globalThis.process = { platform: 'win32', env: {} };
globalThis.module = { exports: {} };
globalThis.exports = module.exports;
globalThis.node = {
  createHash: () => ({ update(text) { this.text = text; return this; }, digest() { return host.sha256(this.text); } }),
  existsSync: (path) => host.kind(path) !== '',
  readFileSync: (path, kind) => (kind ? host.text(path) ?? failed(path) : new Buffer(host.bytes(path) ?? failed(path))),
  realpathSync: (path) => host.real(path) ?? failed(path),
  statSync: (path) => ({ isFile: () => host.kind(path) === 'file', size: host.length(path) }),
  sep: '/',
  dirname: (path) => tidy(`${path}/..`),
  join: (...parts) => tidy(parts.join('/')),
  resolve: (...parts) => tidy(parts.reduce((all, part) => (isWhole(part) ? part : `${all}/${part}`))),
  // It only asks where it is itself, for the types next to it.
  fileURLToPath: () => `${host.own}/compiler.mjs`,
};
/** What TypeScript wants to know. compiler.mjs decides which files it gets. */
globalThis.system = {
  args: [],
  newLine: '\n',
  useCaseSensitiveFileNames: false,
  write() {},
  readFile: (path) => host.text(path) ?? undefined,
  fileExists: (path) => host.kind(path) === 'file',
  directoryExists: (path) => host.kind(path) === 'folder',
  getExecutingFilePath: () => `${host.library}/typescript.js`,
  getCurrentDirectory: () => host.library,
  getDirectories: () => [],
  readDirectory: () => [],
  resolvePath: (path) => path,
  exit() {},
};
