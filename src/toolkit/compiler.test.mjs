// Run with `node --test`, after `driftglass --widget setup`. DRIFTGLASS_TYPESCRIPT can be the
// folder of another TypeScript 5.9.

import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { compile } from './compiler.mjs';
import { load } from './typescript.mjs';

const ts = load();
const here = dirname(fileURLToPath(import.meta.url));
const widgets = join(here, '..', '..', 'widgets');

/** Compiles files that are only there for the test. */
function make(files, prepare = () => {}) {
  const folder = mkdtempSync(join(tmpdir(), 'driftglass-compiler-'));
  try {
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(dirname(join(folder, name)), { recursive: true });
      writeFileSync(join(folder, name), text);
    }
    prepare(folder);
    return compile(folder, ts);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

const names = `import { bar, button, clock, copy, files as f, http, image, imageAt, link, links, listOf, number, object, setting, show, storage, string, text, widget } from "driftglass";
export const all = [bar, button, clock, copy, f, http, image, imageAt, link, links, listOf, number, object, setting, show, storage, string, text];
`;
const simple = ({ before = '', needs = 'now: clock()', view = '({ now }) => text(now)', more = '' } = {}) => ({
  'widget.ts': `${names}${before}
export default widget({ id: "a", title: "A", description: "A test", version: "1.0", size: "small", needs: { ${needs} }, view: ${view} ${more}});`,
});
const errors = parts => make(simple(parts)).errors.join('\n');

test('the widgets here are built with this', () => {
  for (const name of readdirSync(widgets)) {
    const { errors, files } = compile(join(widgets, name), ts);
    assert.deepEqual(errors, [], name);
    for (const [file, text] of Object.entries(files)) {
      const built = readFileSync(join(widgets, name, 'build', file), 'utf8').replaceAll('\r\n', '\n');
      assert.equal(built, text, `${name}/build/${file} is old. Build it again.`);
    }
  }
});

test('the examples in the documentation work', () => {
  for (const name of ['widgets.md', 'widget-platform.md']) {
    const text = readFileSync(join(here, '..', '..', 'docs', name), 'utf8').replaceAll('\r\n', '\n');
    const [, example] = /```ts\n(import .*?)```/s.exec(text);
    assert.deepEqual(make({ 'widget.ts': example }).errors, [], name);
  }
});

test('a new widget works', () => {
  const text = readFileSync(join(here, 'template.ts'), 'utf8').replace("'ID'", '"a"').replace("'TITLE'", '"A"');
  assert.deepEqual(make({ 'widget.ts': text }).errors, []);
});

test('needs are found without running anything', () => {
  const before = 'const Site = "https://example.com"; const Shape = object({ a: number }); let ran = 0; ran++; export const count = ran;';
  const needs = 'now: clock({ every: 1 / 60 }), page: link(`${"x"}`.length ? "https://example.com/a" : "https://example.com/b")';
  assert.match(errors({ needs, view: '({ now, page }) => button(String(now), page)' }), /has to be a constant/);
  const { files } = make(simple({
    before,
    needs: 'key: setting.secret("Key"), data: http.get("https://example.com/a?b={key}", Shape, { every: 60 * 2 }), site: links(Site)',
    view: '({ data, site }) => [show(data, ({ a }) => text(a)), button("a", site(Site + "/a"))]',
  }));
  assert.deepEqual(JSON.parse(files['widget.json']).needs, {
    key: { type: 'setting.secret', title: 'Key' },
    data: { type: 'http.get', address: 'https://example.com/a?b={key}', shape: { object: { a: 'number' } }, every: 120 },
    site: { type: 'links', site: 'https://example.com' },
  });
});

test('a widget says exactly what it needs', () => {
  for (const [parts, message] of [
    [{ view: '({ now, more }) => text(now + more)' }, /'more' does not exist/],
    [{ needs: 'now: clock(), city: setting.text("City")' }, /“city” isn’t used/],
    [{ needs: 'key: setting.secret("Key"), now: clock()' }, /“key” isn’t used/],
    [{ needs: 'key: setting.secret("Key"), now: clock()', view: '({ now, key }) => text(now + key)' }, /'key' does not exist/],
    [{ view: '(all) => text(all.now)' }, /Name the needs/],
    [{ view: '({ ...all }) => text(all.now)' }, /Name every need/],
    [{ needs: '...{ now: clock() }' }, /Write this out/],
    [{ before: 'let every = 5;', needs: 'now: clock({ every })' }, /has to be a constant/],
    [{ before: 'const options = { every: 5 };', needs: 'now: clock(options)' }, /has to be a constant/],
    [{ needs: 'data: http.get("https://example.com/{city}", number)', view: '({ data }) => show(data, (n) => text(n))' }, /isn’t one of the settings/],
    [{ before: 'const options = ({ every: 5 }); options.every = 10;', needs: 'now: clock(options)' }, /has to be a constant/],
    [{ needs: 'now: clock(), city: setting.choice("City", ["a"])', view: '({ now, city: _city }) => { interface A { [_city]: 5 } const a: A = { a: 5 }; return text(now + a.a); }' }, /isn’t used|must refer|must have/],
    [{ needs: 'now: clock(), cpu: clock()', view: '({ now, cpu: _other }) => { const a: typeof _other = 5; return text(now + a); }' }, /“cpu” isn’t used/],
    [{ needs: 'now: clock(), cpu: clock()', view: '({ now, cpu: _other }) => text(now)' }, /“cpu” isn’t used/],
    [{ needs: 'data: http.get("http://example.com/", number)', view: '({ data }) => show(data, (n) => text(n))' }, /not assignable/],
    [{ needs: 'data: f.json("{home}/a.json", number)', view: '({ data }) => text(data.value)' }, /'value' does not exist/],
  ]) {
    assert.match(errors(parts), message, JSON.stringify(parts));
  }
});

test('there is no way around the types', () => {
  assert.equal(errors(), '');
  for (const [before, message] of [
    ['export const a: any = 5;', /“any” isn’t allowed/],
    ['export const a = (b: unknown) => b as string;', /Casts/],
    ['export const a = (b: unknown) => <string>b;', /Casts/],
    ['export const a = (b: string | null) => b!.length;', /“!” isn’t allowed/],
    ['export let a!: string;', /“!” isn’t allowed/],
    ['export const a = (b: unknown): b is string => b === 5;', /decide what a type is/],
    ['declare const a: string; export const b = a;', /“declare”/],
    ['// @ts-ignore\nexport const a: string = 5;', /@ts-/],
    ['/* @ts-expect-error */ export const a: string = 5;', /@ts-/],
    ['/// <reference lib="dom" />', /References|dom/],
    ['export const a = eval("5");', /any|isn’t there/],
    ['export const a = new Function("return 5");', /any|isn’t there/],
    ['export const a = globalThis;', /isn’t there for widgets/],
    ['export const a = import("driftglass");', /“import\(\)”/],
    ['export const a = Date.now();', /comes from clock/],
    ['export const a = new Date();', /comes from clock/],
    ['export const a = Date;', /comes from clock/],
    ['export const a = Reflect.get({}, "a");', /any/],
    ['export const a = JSON.parse("5").b;', /unknown/],
    ['try {} catch (a) { a.b(); }', /unknown/],
    ['export const a = document;', /Cannot find name/],
    ['export const a = process;', /Cannot find name/],
    ['import fs from "node:fs"; export const a = fs;', /Cannot find module/],
    ['import { a } from "../a"; export const b = a;', /Cannot find module/],
  ]) {
    // A reference has to be at the start.
    const parts = before.startsWith('///') ? { 'widget.ts': `${before}\n${simple()['widget.ts']}` } : simple({ before });
    assert.match(make(parts).errors.join('\n'), message, before);
  }
  assert.equal(errors({ before: 'export const a = [new Date(5), Date.UTC(2026, 1), ["b"] as const, "@ts-ignore"];' }), '');
});

test('other files are part of it, but not from outside', () => {
  const main = { 'widget.ts': `import { a, Every } from "./parts/a";\n${simple({ before: 'export const b = a;', needs: 'now: clock({ every: Every })' })['widget.ts']}` };
  const part = { 'parts/a.ts': 'import { c } from "./c"; export const a = c + 1; export const Every = 5;', 'parts/c.ts': 'export const c = 5;' };
  const { errors, files } = make({ ...main, ...part });
  assert.deepEqual(errors, []);
  assert.equal(JSON.parse(files['widget.json']).needs.now.every, 5);
  assert.match(files['widget.js'], /"parts\/c"/);

  const outside = mkdtempSync(join(tmpdir(), 'driftglass-outside-'));
  writeFileSync(join(outside, 'a.ts'), 'export const a = "private"; export const Every = 5;');
  try {
    const linked = make(main, folder => symlinkSync(outside, join(folder, 'parts'), 'junction'));
    assert.match(linked.errors.join('\n'), /Cannot find module/);
  } finally {
    rmSync(outside, { recursive: true });
  }
});

const dot = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const withImage = (from = './a.png', more = '') => ({
  'widget.ts': `import { image, scroll, widget } from "driftglass";\nimport dot from "${from}";\n${more}
export default widget({ id: "a", title: "A", description: "A", version: "1.0", size: "small", needs: {}, view: () => scroll("all", { height: 50 }, image(dot, { width: 5 })) });`,
});

test('images become part of it', () => {
  const { errors, files } = make({ ...withImage('./parts/a.png', 'import { again } from "./parts/b"; export const c = again;'), 'parts/a.png': dot, 'parts/b.ts': 'import again from "./a.png"; export { again };' });
  assert.deepEqual(errors, []);
  assert.deepEqual(JSON.parse(files['widget.json']).images, { 'parts/a.png': dot.toString('base64') });
  assert.equal(files['widget.js'].match(/image: "parts\/a.png"/g).length, 1);
  assert.equal(JSON.parse(make(simple()).files['widget.json']).images, undefined);
  const large = Buffer.from(dot);
  large.writeUInt32BE(4000, 16);
  large.writeUInt32BE(4000, 20);
  for (const [from, image, message] of [
    ['./b.png', dot, /no such image/],
    ['../a.png', dot, /no such image/],
    ['a.png', dot, /no such image/],
    ['./a.png', Buffer.from('<svg/>'), /isn’t an image/],
    ['./a.png', Buffer.concat([dot, Buffer.alloc(500 << 10)]), /up to 500 KB/],
    ['./a.png', large, /million pixels/],
    ['./a.svg', dot, /Cannot find module/],
  ]) {
    assert.match(make({ ...withImage(from), 'a.png': image }).errors.join('\n'), message, from);
  }
  const outside = mkdtempSync(join(tmpdir(), 'driftglass-outside-'));
  writeFileSync(join(outside, 'a.png'), dot);
  try {
    const linked = make(withImage('./parts/a.png'), folder => symlinkSync(outside, join(folder, 'parts'), 'junction'));
    assert.match(linked.errors.join('\n'), /no such image/);
  } finally {
    rmSync(outside, { recursive: true });
  }
});

test('images can be in other formats', () => {
  // Each is 16 by 8.
  for (const [name, base64] of Object.entries({
    'jpg': '/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAAIABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwDlaKKK+eP0k//Z',
    'jpeg': '/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wgARCAAIABADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAX/xAAVAQEBAAAAAAAAAAAAAAAAAAAFBv/aAAwDAQACEAMQAAABlA6k/8QAFBABAAAAAAAAAAAAAAAAAAAAEP/aAAgBAQABBQI//8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAgBAwEBPwF//8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAgBAgEBPwF//8QAFBABAAAAAAAAAAAAAAAAAAAAEP/aAAgBAQAGPwI//8QAFBABAAAAAAAAAAAAAAAAAAAAEP/aAAgBAQABPyE//9oADAMBAAIAAwAAABAP/8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAgBAwEBPxB//8QAFBEBAAAAAAAAAAAAAAAAAAAAAP/aAAgBAgEBPxB//8QAFBABAAAAAAAAAAAAAAAAAAAAEP/aAAgBAQABPxA//9k=',
    'gif': 'R0lGODdhEAAIAIEAAMgoFAAAAAAAAAAAACwAAAAAEAAIAAAIFQABCBxIsKDBgwgTKlzIsKHDhwgDAgA7',
    'webp': 'UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoQAAgAAUAmJaACdLoB+AADsAD+8MQL/yC9W+bbt/92T/bJ/tk/+MAAAAA=',
    'lossless.webp': 'UklGRh4AAABXRUJQVlA4TBEAAAAvD8ABAAdQlCKXov+BiOh/AAA=',
    'alpha.webp': 'UklGRkgAAABXRUJQVlA4WAoAAAAQAAAADwAABwAAQUxQSAoAAAABB9CxiAhERP8DVlA4IBgAAAAwAQCdASoQAAgAAUAmJaQAA3AA/v0gUAA=',
  })) {
    const image = Buffer.from(base64, 'base64');
    assert.deepEqual(make({ ...withImage(`./a.${name}`), [`a.${name}`]: image }).errors, [], name);
    assert.match(make({ ...withImage(`./a.${name}`), [`a.${name}`]: image.subarray(0, 5) }).errors.join('\n'), /isn’t an image/, name);
  }
});

test('images from the web', () => {
  const use = (needs, view) => errors({ needs, view });
  assert.equal(use(
    'cam: http.image("https://a.com/cam.jpg?{city}", { every: 60 }), city: setting.text("City"), all: http.get("https://a.com/all", listOf(object({ cover: imageAt("https://b.com") })))',
    '({ cam, all }) => [show(cam, (it) => image(it)), show(all, (list) => list.map(({ cover }) => image(cover, { width: 20 })))]',
  ), '');
  assert.match(use('all: f.json("{home}/a.json", listOf(object({ image: imageAt("https://b.com") })))', '({ all }) => show(all, () => text("a"))'), /only works in an http.get/);
  assert.equal(use('all: f.json("{home}/a.json", object({ image: string }))', '({ all }) => [show(all, (it) => text(it.image)), false && image(imageAt)]').includes('only works'), false);
  assert.match(use('cam: http.image("https://a.com/{city}")', '({ cam }) => show(cam, (it) => image(it))'), /isn’t one of the settings/);
  assert.match(use('cam: http.image("https://a.com/cam")', '({ cam }) => show(cam, (it) => text(it))'), /not assignable/);
});

test('a few constants cannot take forever', () => {
  const chain = Array.from({ length: 60 }, (_, n) => `const s${n + 1} = object({ a: s${n}, b: s${n} });`).join(' ');
  const parts = last => ({ before: `const s0 = string; ${chain}`, needs: `data: f.json("{home}/a.json", ${last})`, view: '({ data }) => show(data, () => text("a"))' });
  const start = Date.now();
  assert.match(errors(parts('s60')), /too much|excessively deep/);
  const texts = Array.from({ length: 40 }, (_, n) => `const t${n + 1} = t${n} + t${n};`).join(' ');
  assert.match(errors({ before: `const t0 = "a"; ${texts}`, needs: 'page: link(`https://a.com`), t: setting.text(t40)', view: '({ page, t }) => button(t, page)' }), /too much/);
  assert.ok(Date.now() - start < 20_000);
});

test('what is written runs like the source', () => {
  const main = before => ({ 'widget.ts': simple({ before })['widget.ts'], 'help.ts': 'export interface Label { a: string } export const b = 5;' });
  for (const [before, message] of [
    ['export const c = b; import { b } from "./help";', /Imports go at the top/],
    ['await Promise.resolve(5);', /only works in a function/],
    ['for await (const c of []) String(c);', /only works in a function/],
    ['const exports = 5; export const c = exports;', /can’t be used as a name|reserves name/],
    ['export { Label } from "./help";', /export type/],
    ['import "./helpp";', /Cannot find module/],
  ]) {
    assert.match(make(main(before)).errors.join('\n'), message, before);
  }
  const named = make({ 'widget.ts': `import * as require from "./help";\nexport const c = require.b;\n${simple()['widget.ts']}`, 'help.ts': 'export const b = 5;' });
  assert.match(named.errors.join('\n'), /can’t be used as a name/);
  const only = make({ 'widget.ts': `import "./only";\n${simple()['widget.ts']}`, 'only.ts': 'import "./help";', 'help.ts': 'export const b = 5;' });
  assert.deepEqual(only.errors, []);
  for (const before of [
    'export type { Label } from "./help";',
    'export const c = async () => { await Promise.resolve(5); };',
    'export const c = (a: number) => `${a} // @ts-ignore ${a} /* @ts-ignore */`;',
    'export const c = /[/]\\/ @ts-/;',
  ]) {
    assert.deepEqual(make(main(before)).errors, [], before);
  }
});

test('what is shown to people is checked', () => {
  const text = simple()['widget.ts'];
  for (const [from, to, message] of [
    ['id: "a"', 'id: "A b"', /small letters/],
    ['title: "A"', 'title: "A\\nB"', /one line/],
    ['title: "A"', 'title: "A\\u202EB"', /one line/],
    ['version: "1.0"', 'version: "new"', /such as 1.0/],
    ['description: "A test"', 'description: ""', /one line/],
    ['export default widget(', 'export const a = widget(', /export default/],
  ]) {
    assert.match(make({ 'widget.ts': text.replace(from, to) }).errors.join('\n'), message, to);
  }
});
