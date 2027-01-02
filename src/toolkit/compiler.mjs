// Turns the TypeScript of a widget into a package: `widget.js`, and a `widget.json` that says
// what it needs. It never runs the code of the widget.

import { createHash } from 'node:crypto';
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const version = '1.0';
const format = 1;
// What Driftglass reads at most, in bytes.
const largest = { 'widget.js': 1 << 20, 'widget.json': 1 << 20 };
// Of all images together, as files and once they're drawn. Driftglass has the same limits.
const mostImages = { bytes: 500 << 10, pixels: 4_000_000, side: 4096 };
// Of everything in a constant, so that a few of them can't become a lot.
const mostParts = 200_000;
const types = join(dirname(fileURLToPath(import.meta.url)), 'driftglass.d.ts');
// Elsewhere it can be part of a name.
const slashes = path => (process.platform === 'win32' ? path.replaceAll('\\', '/') : path);

/** Of the need, by the name of the function. The same as in library.js, which a test checks. */
const needs = {
  clock: options => ({ type: 'clock', ...options }),
  'system.cpu': options => ({ type: 'system.cpu', ...options }),
  'system.memory': options => ({ type: 'system.memory', ...options }),
  'system.disks': options => ({ type: 'system.disks', ...options }),
  'files.json': (path, shape, options) => ({ type: 'files.json', path, shape, ...options }),
  'files.newest': (path, shape, options) => ({ type: 'files.newest', path, shape, ...options }),
  'http.get': (address, shape, options) => ({ type: 'http.get', address, shape, ...options }),
  'http.image': (address, options) => ({ type: 'http.image', address, ...options }),
  'setting.text': (title, options) => ({ type: 'setting.text', title, ...options }),
  'setting.number': (title, options) => ({ type: 'setting.number', title, ...options }),
  'setting.toggle': (title, options) => ({ type: 'setting.toggle', title, ...options }),
  'setting.choice': (title, options) => ({ type: 'setting.choice', title, options }),
  'setting.secret': title => ({ type: 'setting.secret', title }),
  storage: (shape, initial) => ({ type: 'storage', shape, default: initial }),
  link: address => ({ type: 'link', address }),
  links: site => ({ type: 'links', site }),
  copy: () => ({ type: 'copy' }),
};
const shapes = {
  literal: value => ({ literal: value }),
  maybe: shape => ({ maybe: shape }),
  listOf: shape => ({ list: shape }),
  object: fields => ({ object: fields }),
  imageAt: address => ({ image: address }),
  either: (one, other) => ({ either: [one, other] }),
};
const constants = { number: 'number', percent: 'percent', string: 'text', boolean: 'boolean', time: 'time' };

class Mistake extends Error {
  constructor(node, message) {
    super(message);
    this.node = node;
  }
}

/**
 * `folder` has a `widget.ts`. `ts` is the TypeScript package.
 * Gives a list of `errors`, or the text of the `files` of the package.
 */
export function compile(folder, ts, about = {}) {
  const root = realpathSync(resolve(folder));
  const entry = slashes(join(root, 'widget.ts'));
  if (!existsSync(entry)) return { errors: ['There is no widget.ts in this folder.'] };
  const options = {
    allowUnreachableCode: false,
    allowUnusedLabels: false,
    exactOptionalPropertyTypes: true,
    isolatedModules: true, // every file is written without looking at the others
    lib: ['lib.es2023.d.ts'],
    module: ts.ModuleKind.ESNext, // for checking, because it's written as something else
    moduleDetection: ts.ModuleDetectionKind.Force,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    noFallthroughCasesInSwitch: true,
    noImplicitReturns: true,
    noUncheckedSideEffectImports: true,
    noUncheckedIndexedAccess: true,
    noUnusedLocals: true,
    noUnusedParameters: true,
    skipDefaultLibCheck: true, // only what's in the language itself
    strict: true,
    target: ts.ScriptTarget.ES2023,
    types: [],
  };
  const program = ts.createProgram([types, entry], options, host(ts, options, root));
  const checker = program.getTypeChecker();
  const own = program.getSourceFiles().filter(file => isIn(root, file.fileName) && file.fileName !== slashes(types));
  const errors = [];
  const place = (file, start) => {
    const { line, character } = file.getLineAndCharacterOfPosition(start);
    return `${file.fileName.slice(root.length + 1)}:${line + 1}:${character + 1}`;
  };
  for (const { file, start, messageText } of ts.getPreEmitDiagnostics(program)) {
    const text = ts.flattenDiagnosticMessageText(messageText, '\n');
    errors.push(file && isIn(root, file.fileName) ? `${place(file, start)} ${text}` : text);
  }
  const say = (node, message) => errors.push(`${place(node.getSourceFile(), node.getStart())} ${message}`);
  // What the types say is only right if there's no way around them.
  if (!errors.length) for (const file of own) checkStrict(ts, checker, file, say);
  if (errors.length) return { errors };
  try {
    const manifest = describe(ts, checker, program.getSourceFile(entry));
    const images = readImages(ts, checker, own, root);
    const script = bundle(ts, checker, own, entry, root, images);
    const hash = createHash('sha256').update(script).digest('hex');
    const all = { format, ...manifest, ...about, compiler: version, files: { 'widget.js': hash } };
    if (images.size) all.images = Object.fromEntries([...images].map(([name, data]) => [name, data.toString('base64')]));
    const files = { 'widget.json': `${JSON.stringify(all, null, 2)}\n`, 'widget.js': script };
    for (const [name, text] of Object.entries(files)) {
      if (Buffer.byteLength(text) > largest[name]) return { errors: [`${name} would be larger than ${largest[name] >> 10} KB.`] };
    }
    return { errors, files };
  } catch (error) {
    if (!(error instanceof Mistake)) throw error;
    say(error.node, error.message);
    return { errors };
  }
}

// Only Windows doesn't care about capitals.
const same = path => (process.platform === 'win32' ? slashes(path).toLowerCase() : slashes(path));
const isIn = (root, path) => same(resolve(path)).startsWith(`${same(root)}/`);

/** Only gives files of the widget itself, and those of TypeScript. */
function host(ts, options, root) {
  const lib = dirname(ts.getDefaultLibFilePath(options));
  const isFine = path => {
    if (slashes(path) === slashes(types)) return true;
    if (!existsSync(path)) return false;
    if (isIn(lib, path)) return true;
    // Not through a link either, and `build` is what we make ourselves.
    return isIn(root, path) && isIn(root, realpathSync(path)) && /\.ts$/.test(path) && !/\.d\.ts$/.test(path);
  };
  const base = ts.createCompilerHost(options);
  const readFile = path => (isFine(path) ? readFileSync(path, 'utf8') : undefined);
  return {
    ...base,
    fileExists: isFine,
    readFile,
    getSourceFile: (path, target) => {
      const text = readFile(path);
      return text === undefined ? undefined : ts.createSourceFile(path, text, target, true);
    },
    directoryExists: path => existsSync(path) && (isIn(root, `${path}${sep}x`) || isIn(lib, `${path}${sep}x`)),
    getDirectories: () => [],
    getCurrentDirectory: () => root,
  };
}

/** Finds the ways around the types. */
function checkStrict(ts, checker, file, say) {
  const text = file.getFullText();
  // Between the parts of the language, so not in a text that looks like a comment.
  const comments = node => {
    const children = node.getChildren(file);
    if (children.length) return children.forEach(comments);
    const from = node.getFullStart();
    const all = [...(ts.getLeadingCommentRanges(text, from) ?? []), ...(ts.getTrailingCommentRanges(text, from) ?? [])];
    for (const { pos, end } of all) {
      if (/@ts-/.test(text.slice(pos, end))) say({ getSourceFile: () => file, getStart: () => pos }, 'Comments with @ts- aren’t allowed.');
    }
    return undefined;
  };
  comments(file);
  // What's written runs from top to bottom, so everything has to be there by then.
  const first = file.statements.findIndex(statement => !ts.isImportDeclaration(statement));
  for (const late of first < 0 ? [] : file.statements.slice(first)) {
    if (ts.isImportDeclaration(late)) say(late, 'Imports go at the top of a file.');
  }
  if (file.referencedFiles.length || file.typeReferenceDirectives.length || file.libReferenceDirectives.length) {
    say(file, 'References to other types aren’t allowed.');
  }
  const isGlobal = (node, name) => {
    if (!ts.isIdentifier(node) || node.text !== name) return false;
    const declarations = checker.getSymbolAtLocation(node)?.declarations ?? [];
    return declarations.every(declaration => declaration.getSourceFile().hasNoDefaultLib || program(declaration) === 'lib');
  };
  const program = declaration => (/[\\/]lib\.[\w.]+\.d\.ts$/.test(declaration.getSourceFile().fileName) ? 'lib' : 'own');
  const visit = node => {
    const parent = node.parent;
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      const names = [node.importClause?.name, node.importClause?.namedBindings?.name, ...(node.importClause?.namedBindings?.elements ?? []).map(one => one.name)];
      for (const name of names) if (['exports', 'require'].includes(name?.text)) say(name, `“${name.text}” can’t be used as a name.`);
      return;
    }
    if (node.kind === ts.SyntaxKind.AnyKeyword) say(node, '“any” isn’t allowed. Use “unknown”, or say what it is.');
    else if (ts.isNonNullExpression(node)) say(node, '“!” isn’t allowed. Check for null first.');
    else if ((ts.isAsExpression(node) && !ts.isConstTypeReference(node.type)) || ts.isTypeAssertionExpression(node)) {
      say(node, 'Casts aren’t allowed, other than “as const”.');
    } else if (ts.isTypePredicateNode(node)) say(node, 'Functions that decide what a type is aren’t allowed.');
    else if (node.kind === ts.SyntaxKind.DeclareKeyword || ts.isModuleDeclaration(node)) say(node, '“declare” and “namespace” aren’t allowed.');
    else if ((ts.isPropertyDeclaration(node) || ts.isVariableDeclaration(node)) && node.exclamationToken) say(node, '“!” isn’t allowed.');
    else if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) say(node, '“import()” isn’t allowed.');
    else if ((ts.isAwaitExpression(node) || (ts.isForOfStatement(node) && node.awaitModifier)) && !inFunction(node)) say(node, '“await” only works in a function.');
    else if (ts.isIdentifier(node) && ['exports', 'require'].includes(node.text) && ts.isDeclaration(parent) && parent.name === node && !ts.isPropertyAssignment(parent)) {
      say(node, `“${node.text}” can’t be used as a name.`);
    } else if (ts.isImportTypeNode(node) || ts.isImportEqualsDeclaration(node) || ts.isMetaProperty(node)) say(node, 'Use an ordinary import.');
    else if (['eval', 'Function', 'Intl', 'globalThis', 'WebAssembly'].some(name => isGlobal(node, name))) {
      say(node, `“${node.text}” isn’t there for widgets.`);
    } else if (isGlobal(node, 'Date') && !ts.isTypeNode(parent)) {
      const isTold = ts.isNewExpression(parent) && parent.expression === node && parent.arguments?.length;
      const isFine = ts.isPropertyAccessExpression(parent) && ['UTC', 'parse'].includes(parent.name.text);
      if (!isTold && !isFine) say(node, 'The time comes from clock() in needs. `new Date(ms)` can be used with that.');
    } else if (ts.isExpressionNode(node) && isAny(node)) {
      say(node, 'This could be anything (“any”). Say what it is.');
      return; // everything in it would be the same
    }
    ts.forEachChild(node, visit);
  };
  const inFunction = node => Boolean(ts.findAncestor(node, ts.isFunctionLike));
  const isAny = node => (checker.getTypeAtLocation(node).flags & ts.TypeFlags.Any) !== 0;
  visit(file);
}

/** What's in `widget({...})`, other than the view. */
function describe(ts, checker, file) {
  const exported = file.statements.find(statement => ts.isExportAssignment(statement) && !statement.isExportEquals);
  const call = exported?.expression;
  if (!call || !ts.isCallExpression(call) || nameOf(ts, checker, call.expression) !== 'widget') {
    throw new Mistake(exported ?? file, 'widget.ts has to end with “export default widget({ … })”.');
  }
  const [description] = call.arguments;
  if (!description || !ts.isObjectLiteralExpression(description)) throw new Mistake(call, 'Write out what’s in widget({ … }).');
  const parts = new Map();
  for (const part of description.properties) {
    const isPlain = ts.isPropertyAssignment(part) && (ts.isIdentifier(part.name) || ts.isStringLiteral(part.name));
    if (ts.isMethodDeclaration(part) && ts.isIdentifier(part.name) && part.name.text === 'view') parts.set('view', part);
    else if (isPlain) parts.set(part.name.text, part.initializer);
    else throw new Mistake(part, 'Write this out as “name: value”.');
  }
  const value = name => evaluate(ts, checker, parts.get(name));
  const [id, title, about, release, size] = ['id', 'title', 'description', 'version', 'size'].map(value);
  if (!/^[a-z0-9-]{1,40}$/.test(id)) throw new Mistake(parts.get('id'), 'An id has 1 to 40 small letters, digits and hyphens.');
  if (!/^\d+(\.\d+){0,2}$/.test(release)) throw new Mistake(parts.get('version'), 'A version is such as 1.0 or 1.2.3.');
  for (const [name, text, most] of [['title', title, 60], ['description', about, 200]]) {
    if (!text.trim() || text.length > most || /\p{C}/u.test(text)) throw new Mistake(parts.get(name), `A ${name} is one line of 1 to ${most} characters.`);
  }
  const wanted = parts.get('needs');
  if (!ts.isObjectLiteralExpression(wanted)) throw new Mistake(wanted, 'Write out the needs here.');
  const all = value('needs');
  checkUse(ts, checker, wanted, all, parts.get('view'));
  for (const need of wanted.properties) {
    const { type, shape } = all[need.name.text];
    if (type !== 'http.get' && hasImages(shape)) throw new Mistake(need, 'imageAt() only works in an http.get.');
  }
  return { id, title, description: about, version: release, size, needs: all };
}

function hasImages(shape) {
  if (shape === null || typeof shape !== 'object') return false;
  const [[kind, inside]] = Object.entries(shape);
  if (kind === 'image') return true;
  if (kind === 'literal') return false;
  return kind === 'object' ? Object.values(inside).some(hasImages) : [inside].flat().some(hasImages);
}

/** Every need has to be used, by the view or by a web request. */
function checkUse(ts, checker, wanted, all, view) {
  const parameter = view.parameters?.[0];
  const names = parameter && ts.isObjectBindingPattern(parameter.name) ? parameter.name.elements : [];
  if (Object.keys(all).length && !names.length && !Object.values(all).every(need => need.type === 'setting.secret')) {
    throw new Mistake(view, 'Name the needs in the view, such as “view: ({ now }) => …”.');
  }
  const used = new Set();
  for (const name of names) {
    if (name.dotDotDotToken) throw new Mistake(name, 'Name every need here.');
    if (isUsed(ts, checker, name.name, view.body)) used.add((name.propertyName ?? name.name).text);
  }
  for (const need of Object.values(all).filter(need => need.type.startsWith('http.'))) {
    for (const text of [need.address, ...Object.values(need.headers ?? {})]) {
      for (const [, hole] of text.matchAll(/\{([^}]*)\}/g)) {
        if (!all[hole]?.type.startsWith('setting.')) throw new Mistake(wanted, `“{${hole}}” isn’t one of the settings in needs.`);
        used.add(hole);
      }
    }
  }
  const unused = wanted.properties.find(need => !used.has(need.name.text));
  if (unused) throw new Mistake(unused, `“${unused.name.text}” isn’t used, so it can’t be asked for.`);
}

/** Whether a name is used for something, and not only there. */
function isUsed(ts, checker, name, body) {
  if (!ts.isIdentifier(name)) return name.elements.some(part => part.name && isUsed(ts, checker, part.name, body));
  const symbol = checker.getSymbolAtLocation(name);
  const uses = node => {
    // There's nothing left of those when it runs.
    if (ts.isTypeNode(node) || ts.isInterfaceDeclaration(node) || ts.isTypeAliasDeclaration(node)) return false;
    if (ts.isShorthandPropertyAssignment(node) && checker.getShorthandAssignmentValueSymbol(node) === symbol) return true;
    if (ts.isIdentifier(node) && checker.getSymbolAtLocation(node) === symbol) return true;
    return ts.forEachChild(node, uses) ?? false;
  };
  return uses(body);
}

/** The name in "driftglass", such as `files.json`. Nothing for anything else. */
function nameOf(ts, checker, node) {
  if (ts.isPropertyAccessExpression(node)) {
    const of = nameOf(ts, checker, node.expression);
    return of === undefined ? undefined : of === '*' ? node.name.text : `${of}.${node.name.text}`;
  }
  if (!ts.isIdentifier(node)) return undefined;
  let symbol = checker.getSymbolAtLocation(node);
  if (symbol && symbol.flags & ts.SymbolFlags.Alias) symbol = checker.getAliasedSymbol(symbol);
  const [declaration] = symbol?.declarations ?? [];
  if (!declaration || slashes(declaration.getSourceFile().fileName) !== slashes(types)) return undefined;
  return ts.isModuleDeclaration(declaration) ? '*' : symbol.name;
}

/** The value of a constant, without running anything. `known` has those that were already found. */
function evaluate(ts, checker, node, known = new Map()) {
  const found = find(ts, checker, node, known);
  // The same constant can be in many places, and is written out in all of them.
  const sizes = new Map();
  const size = value => {
    if (typeof value === 'string') return value.length + 1;
    if (value === null || typeof value !== 'object') return 1;
    if (!sizes.has(value)) sizes.set(value, Object.entries(value).reduce((sum, [name, part]) => sum + name.length + size(part), 1));
    return sizes.get(value);
  };
  if (size(found) > mostParts) throw new Mistake(node, 'This is too much.');
  return found;
}

function find(ts, checker, node, known) {
  const value = node => find(ts, checker, node, known);
  const wrong = () => new Mistake(node, 'This has to be a constant, so that it’s known when the widget is built.');
  if (ts.isStringLiteralLike(node)) return node.text;
  if (ts.isNumericLiteral(node)) return Number(node.text);
  if (node.kind === ts.SyntaxKind.TrueKeyword) return true;
  if (node.kind === ts.SyntaxKind.FalseKeyword) return false;
  if (node.kind === ts.SyntaxKind.NullKeyword) return null;
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isSatisfiesExpression(node)) return value(node.expression);
  if (ts.isPrefixUnaryExpression(node) && node.operator === ts.SyntaxKind.MinusToken) return -value(node.operand);
  if (ts.isBinaryExpression(node)) {
    const [left, right] = [value(node.left), value(node.right)];
    if (typeof left === typeof right && ['number', 'string'].includes(typeof left)) {
      if (node.operatorToken.kind === ts.SyntaxKind.PlusToken) return left + right;
      if (typeof left === 'number' && node.operatorToken.kind === ts.SyntaxKind.SlashToken) return left / right;
      if (typeof left === 'number' && node.operatorToken.kind === ts.SyntaxKind.AsteriskToken) return left * right;
    }
    throw wrong();
  }
  if (ts.isArrayLiteralExpression(node)) {
    if (node.elements.some(element => ts.isSpreadElement(element) || ts.isOmittedExpression(element))) throw wrong();
    return node.elements.map(value);
  }
  if (ts.isObjectLiteralExpression(node)) {
    const fields = [];
    for (const part of node.properties) {
      const isNamed = part.name && (ts.isIdentifier(part.name) || ts.isStringLiteral(part.name));
      if (isNamed && ts.isPropertyAssignment(part)) fields.push([part.name.text, value(part.initializer)]);
      else if (ts.isShorthandPropertyAssignment(part)) fields.push([part.name.text, constant(part, checker.getShorthandAssignmentValueSymbol(part))]);
      else throw new Mistake(part, 'Write this out as “name: value”.');
    }
    if (fields.some(([name]) => name === '__proto__' || /^\d+$/.test(name))) throw wrong();
    return Object.fromEntries(fields);
  }
  const name = nameOf(ts, checker, ts.isCallExpression(node) ? node.expression : node);
  if (name !== undefined && !ts.isCallExpression(node) && Object.hasOwn(constants, name)) return constants[name];
  if (name !== undefined && ts.isCallExpression(node)) {
    const make = Object.hasOwn(needs, name) ? needs[name] : Object.hasOwn(shapes, name) ? shapes[name] : undefined;
    if (make && !node.arguments.some(ts.isSpreadElement)) return make(...node.arguments.map(value));
  }
  if (ts.isIdentifier(node)) return constant(node, checker.getSymbolAtLocation(node));
  throw wrong();

  function constant(at, found) {
    let symbol = found;
    if (symbol && symbol.flags & ts.SymbolFlags.Alias) symbol = checker.getAliasedSymbol(symbol);
    const declaration = symbol?.valueDeclaration;
    if (nameOf(ts, checker, at.name ?? at) in constants) return constants[symbol.name];
    const isConstant = declaration && ts.isVariableDeclaration(declaration) && ts.isIdentifier(declaration.name)
      && declaration.initializer && declaration.parent.flags & ts.NodeFlags.Const;
    // Objects can be changed after they're made. Shapes and needs can't be.
    let inside = isConstant && declaration.initializer;
    while (inside && (ts.isParenthesizedExpression(inside) || ts.isAsExpression(inside) || ts.isSatisfiesExpression(inside))) inside = inside.expression;
    const changes = inside && (ts.isObjectLiteralExpression(inside) || ts.isArrayLiteralExpression(inside));
    if (!isConstant || changes) throw new Mistake(at, 'This has to be a constant, so that it’s known when the widget is built.');
    if (!known.has(symbol)) {
      known.set(symbol, undefined); // which is also what's found if it needs itself
      const own = find(ts, checker, declaration.initializer, known);
      if (typeof own === 'string' && own.length > mostParts) throw new Mistake(at, 'This is too much.');
      known.set(symbol, own);
    }
    const own = known.get(symbol);
    if (own === undefined) throw new Mistake(at, 'This constant needs itself.');
    return own;
  }
}

const imagePath = (root, file, text) => slashes(resolve(dirname(file.fileName), text)).slice(slashes(root).length + 1);
/** Whether that's one of our images, and not a file of TypeScript with such a name. */
function isImage(ts, checker, from) {
  const [declaration] = checker.getSymbolAtLocation(from)?.declarations ?? [];
  return Boolean(declaration) && ts.isModuleDeclaration(declaration) && /\.(png|jpe?g|webp|gif)$/.test(from.text);
}

/** The width and height of an image. Nothing if it isn't one. */
function sizeOf(data) {
  const text = (from, to) => data.toString('latin1', from, to);
  try {
    if (text(0, 8) === '\x89PNG\r\n\x1a\n') return [data.readUInt32BE(16), data.readUInt32BE(20)];
    if (/^GIF8[79]a$/.test(text(0, 6))) return [data.readUInt16LE(6), data.readUInt16LE(8)];
    if (text(0, 4) === 'RIFF' && text(8, 12) === 'WEBP') {
      const kind = text(12, 16);
      if (kind === 'VP8X') return [data.readUIntLE(24, 3) + 1, data.readUIntLE(27, 3) + 1];
      if (kind === 'VP8 ') return [data.readUInt16LE(26) & 0x3fff, data.readUInt16LE(28) & 0x3fff];
      if (kind === 'VP8L') return [(data.readUInt32LE(21) & 0x3fff) + 1, ((data.readUInt32LE(21) >>> 14) & 0x3fff) + 1];
    }
    if (data.readUInt16BE(0) !== 0xffd8) return undefined;
    // The size is in the first part that starts an image.
    for (let at = 2; data[at] === 0xff; at += 2 + data.readUInt16BE(at + 2)) {
      while (data[at + 1] === 0xff) at += 1;
      const kind = data[at + 1];
      if (kind >= 0xc0 && kind <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(kind)) return [data.readUInt16BE(at + 7), data.readUInt16BE(at + 5)];
    }
  } catch { /* It ends too early. */ }
  return undefined;
}

/** Every image that's imported, by its name. */
function readImages(ts, checker, own, root) {
  const images = new Map();
  let [bytes, pixels] = [0, 0];
  for (const file of own) for (const { moduleSpecifier: from } of file.statements) {
    if (!from || !isImage(ts, checker, from)) continue;
    const path = resolve(dirname(file.fileName), from.text);
    const isThere = /^\.\.?\//.test(from.text) && isIn(root, path) && existsSync(path) && isIn(root, realpathSync(path)) && statSync(path).isFile();
    if (!isThere) throw new Mistake(from, 'There is no such image in the folder of this widget.');
    const name = imagePath(root, file, from.text);
    if (images.has(name)) continue;
    bytes += statSync(path).size;
    if (bytes > mostImages.bytes) throw new Mistake(from, `All images together can be up to ${mostImages.bytes >> 10} KB.`);
    const data = readFileSync(path);
    const [width, height] = sizeOf(data) ?? [];
    if (!width || !height) throw new Mistake(from, 'This isn’t an image that can be used.');
    pixels += width * height;
    if (Math.max(width, height) > mostImages.side || pixels > mostImages.pixels) {
      throw new Mistake(from, `Images can be up to ${mostImages.side} pixels wide and high, and ${mostImages.pixels / 1e6} million pixels together.`);
    }
    images.set(name, data);
  }
  return images;
}

/** All files of the widget as one, with their types left out. */
function bundle(ts, checker, own, entry, root, images) {
  const name = file => file.fileName.slice(root.length + 1).replace(/\.ts$/, '');
  const modules = own.map(file => {
    // Imports are written as they were, so this knows which file each of them is.
    const found = {};
    for (const statement of file.statements) {
      const from = statement.moduleSpecifier;
      if (!from) continue;
      if (isImage(ts, checker, from)) found[from.text] = imagePath(root, file, from.text);
      const [declaration] = checker.getSymbolAtLocation(from)?.declarations ?? [];
      if (from.text !== 'driftglass' && declaration && ts.isSourceFile(declaration)) found[from.text] = name(declaration);
    }
    const { outputText } = ts.transpileModule(file.text, {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2023, moduleDetection: ts.ModuleDetectionKind.Force },
      fileName: file.fileName,
    });
    return `  ${JSON.stringify(name(file))}: [${JSON.stringify(found)}, (exports, require) => {\n${outputText}\n}],\n`;
  });
  for (const name of images.keys()) {
    modules.push(`  ${JSON.stringify(name)}: [{}, (exports) => { exports.default = { image: ${JSON.stringify(name)} }; }],\n`);
  }
  return `import * as driftglass from "driftglass";
const files = {
${modules.join('')}};
const loaded = {};
const load = (name) => {
  if (loaded[name]) return loaded[name];
  const exports = (loaded[name] = {});
  const [found, run] = files[name];
  run(exports, (from) => (from === "driftglass" ? driftglass : load(found[from])));
  return exports;
};
export default load(${JSON.stringify(entry.slice(root.length + 1).replace(/\.ts$/, ''))}).default;
`;
}
