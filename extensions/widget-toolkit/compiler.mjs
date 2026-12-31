// Turns the TypeScript of a widget into a package: `widget.js`, and a `widget.json` that says
// what it needs. It never runs the code of the widget.

import { createHash } from 'node:crypto';
import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

export const version = '1.0';
const format = 1;
const longestScript = 1 << 20;
const types = join(dirname(fileURLToPath(import.meta.url)), 'driftglass.d.ts');
const slashes = path => path.replaceAll('\\', '/');

/** Of the need, by the name of the function. The same as in library.js, which a test checks. */
const needs = {
  clock: options => ({ type: 'clock', ...options }),
  'system.cpu': options => ({ type: 'system.cpu', ...options }),
  'system.memory': options => ({ type: 'system.memory', ...options }),
  'system.disks': options => ({ type: 'system.disks', ...options }),
  'files.json': (path, shape, options) => ({ type: 'files.json', path, shape, ...options }),
  'files.newest': (path, shape, options) => ({ type: 'files.newest', path, shape, ...options }),
  'http.get': (address, shape, options) => ({ type: 'http.get', address, shape, ...options }),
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
    lib: ['lib.es2023.d.ts'],
    module: ts.ModuleKind.ESNext, // for checking, because it's written as something else
    moduleDetection: ts.ModuleDetectionKind.Force,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    noFallthroughCasesInSwitch: true,
    noImplicitReturns: true,
    noUncheckedIndexedAccess: true,
    noUnusedLocals: true,
    noUnusedParameters: true,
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
    const script = bundle(ts, checker, own, entry, root);
    if (script.length > longestScript) return { errors: ['The widget is larger than 1 MB.'] };
    const hash = createHash('sha256').update(script).digest('hex');
    const all = { format, ...manifest, ...about, compiler: version, files: { 'widget.js': hash } };
    return { errors, files: { 'widget.json': `${JSON.stringify(all, null, 2)}\n`, 'widget.js': script } };
  } catch (error) {
    if (!(error instanceof Mistake)) throw error;
    say(error.node, error.message);
    return { errors };
  }
}

const isIn = (root, path) => slashes(resolve(path)).toLowerCase().startsWith(`${slashes(root)}/`.toLowerCase());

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
  const scan = ts.createScanner(ts.ScriptTarget.ES2023, false, ts.LanguageVariant.Standard, text);
  for (let token = scan.scan(); token !== ts.SyntaxKind.EndOfFileToken; token = scan.scan()) {
    // Scanning on its own can't always tell a regular expression or template, but those can't hide one.
    if (token === ts.SyntaxKind.SingleLineCommentTrivia || token === ts.SyntaxKind.MultiLineCommentTrivia) {
      if (/@ts-/.test(scan.getTokenText())) {
        const { line } = file.getLineAndCharacterOfPosition(scan.getTokenStart());
        say({ getSourceFile: () => file, getStart: () => scan.getTokenStart() }, `Comments with @ts- aren’t allowed (line ${line + 1}).`);
      }
    }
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
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) return; // only names
    if (node.kind === ts.SyntaxKind.AnyKeyword) say(node, '“any” isn’t allowed. Use “unknown”, or say what it is.');
    else if (ts.isNonNullExpression(node)) say(node, '“!” isn’t allowed. Check for null first.');
    else if ((ts.isAsExpression(node) && !ts.isConstTypeReference(node.type)) || ts.isTypeAssertionExpression(node)) {
      say(node, 'Casts aren’t allowed, other than “as const”.');
    } else if (ts.isTypePredicateNode(node)) say(node, 'Functions that decide what a type is aren’t allowed.');
    else if (node.kind === ts.SyntaxKind.DeclareKeyword || ts.isModuleDeclaration(node)) say(node, '“declare” and “namespace” aren’t allowed.');
    else if ((ts.isPropertyDeclaration(node) || ts.isVariableDeclaration(node)) && node.exclamationToken) say(node, '“!” isn’t allowed.');
    else if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) say(node, '“import()” isn’t allowed.');
    else if (ts.isImportTypeNode(node) || ts.isImportEqualsDeclaration(node) || ts.isMetaProperty(node)) say(node, 'Use an ordinary import.');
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
  checkUse(ts, wanted, all, parts.get('view'));
  return { id, title, description: about, version: release, size, needs: all };
}

/** Every need has to be used, by the view or by a web request. */
function checkUse(ts, wanted, all, view) {
  const parameter = view.parameters?.[0];
  const names = parameter && ts.isObjectBindingPattern(parameter.name) ? parameter.name.elements : [];
  if (Object.keys(all).length && !names.length && !Object.values(all).every(need => need.type === 'setting.secret')) {
    throw new Mistake(view, 'Name the needs in the view, such as “view: ({ now }) => …”.');
  }
  const used = new Set();
  for (const name of names) {
    if (name.dotDotDotToken) throw new Mistake(name, 'Name every need here.');
    used.add((name.propertyName ?? name.name).text);
  }
  for (const need of Object.values(all).filter(need => need.type === 'http.get')) {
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

/** The value of a constant, without running anything. */
function evaluate(ts, checker, node) {
  const value = node => evaluate(ts, checker, node);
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
    const changes = isConstant && [ts.isObjectLiteralExpression, ts.isArrayLiteralExpression].some(is => is(declaration.initializer));
    if (!isConstant || changes) throw new Mistake(at, 'This has to be a constant, so that it’s known when the widget is built.');
    return evaluate(ts, checker, declaration.initializer);
  }
}

/** All files of the widget as one, with their types left out. */
function bundle(ts, checker, own, entry, root) {
  const name = file => file.fileName.slice(root.length + 1).replace(/\.ts$/, '');
  const modules = own.map(file => {
    // Imports are written as they were, so this knows which file each of them is.
    const found = {};
    for (const statement of file.statements) {
      const from = statement.moduleSpecifier;
      if (!from) continue;
      const [declaration] = checker.getSymbolAtLocation(from)?.declarations ?? [];
      if (from.text !== 'driftglass' && declaration && ts.isSourceFile(declaration)) found[from.text] = name(declaration);
    }
    const { outputText } = ts.transpileModule(file.text, {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2023, moduleDetection: ts.ModuleDetectionKind.Force },
      fileName: file.fileName,
    });
    return `  ${JSON.stringify(name(file))}: [${JSON.stringify(found)}, (exports, require) => {\n${outputText}\n}],\n`;
  });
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
