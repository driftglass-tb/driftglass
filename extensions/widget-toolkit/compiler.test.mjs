// Run with `node --test`, after `node toolkit.mjs setup`. DRIFTGLASS_TYPESCRIPT can be the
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

const names = `import { bar, button, clock, copy, files as f, http, link, links, number, object, setting, show, storage, string, text, widget } from "driftglass";
export const all = [bar, button, clock, copy, f, http, link, links, number, object, setting, show, storage, string, text];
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
  const main = { 'widget.ts': simple({ before: 'import { a, Every } from "./parts/a"; export const b = a;', needs: 'now: clock({ every: Every })' })['widget.ts'] };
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
