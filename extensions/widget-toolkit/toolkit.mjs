// The commands of the toolkit. The Start menu starts these, and they work in a terminal too:
//   node toolkit.mjs new "My widget" | try <folder> | build <folder> | publish <folder> | setup

import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, statSync, watch, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { createInterface } from 'node:readline/promises';
import { fileURLToPath } from 'node:url';
import { compile } from './compiler.mjs';
import * as typescript from './typescript.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const projects = process.env.DRIFTGLASS_WIDGETS ?? join(homedir(), 'Documents', 'Driftglass widgets');
const exe = process.env.DRIFTGLASS_EXE ?? join(process.env.LOCALAPPDATA ?? '', 'Programs', 'Driftglass', 'driftglass.exe');
const types = 'driftglass.d.ts';

async function setup() {
  if (typescript.isThere()) return;
  const ask = createInterface({ input: process.stdin, output: process.stdout });
  const answer = await ask.question(`The toolkit needs ${typescript.about}. Download it now? [Y/n] `);
  ask.close();
  if (!/^(y|yes|)$/i.test(answer.trim())) throw new Error('The toolkit doesn’t work without it.');
  await typescript.download();
  console.log('Done.');
}

/** Whether it worked. Says what's wrong if it didn't. */
function build(folder) {
  const { errors, files } = compile(folder, typescript.load());
  if (errors.length) {
    console.log(`\n${errors.join('\n')}\n\n${errors.length === 1 ? '1 mistake' : `${errors.length} mistakes`}`);
    return false;
  }
  const into = join(folder, 'build');
  mkdirSync(into, { recursive: true });
  if (!lstatSync(into).isDirectory()) throw new Error(`${into} leads to somewhere else.`);
  for (const [name, text] of Object.entries(files)) {
    // Replaces what's there, also if that's a link.
    rmSync(join(into, `${name}.new`), { force: true });
    writeFileSync(join(into, `${name}.new`), text, { flag: 'wx' });
    renameSync(join(into, `${name}.new`), join(into, name));
  }
  // With a key that Driftglass keeps on this PC, so it runs here and nowhere else.
  const signed = spawnSync(exe, ['--sign-widget', into], { encoding: 'utf8' });
  if (signed.status !== 0) {
    console.log(signed.error ? `Driftglass can’t be started: ${exe}` : `It couldn’t be signed. ${signed.stderr}`);
    return false;
  }
  // An older one doesn't know what was asked, and says that it went well.
  if (!existsSync(join(into, 'widget.sig'))) {
    console.log('Widgets need Driftglass 0.7.0 or newer. Update it in its settings, under General.');
    return false;
  }
  console.log(`${new Date().toLocaleTimeString()} Built ${basename(folder)}`);
  return true;
}

function create(name) {
  const title = name.trim();
  const id = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '').slice(0, 40);
  if (!id) throw new Error('Give it a name with letters or digits.');
  const folder = join(projects, id);
  if (existsSync(folder)) throw new Error(`There’s already something in ${folder}`);
  mkdirSync(folder, { recursive: true });
  const text = readFileSync(join(here, 'template.ts'), 'utf8');
  writeFileSync(join(folder, 'widget.ts'), text.replace("'ID'", () => JSON.stringify(id)).replace("'TITLE'", () => JSON.stringify(title)));
  // Only for the editor. The toolkit has its own.
  writeFileSync(join(folder, 'tsconfig.json'), readFileSync(join(here, 'template.json')));
  writeFileSync(join(folder, '.gitignore'), `build/\n`);
  return folder;
}

/** Builds and shows it again every time that something is saved. */
async function tryOut(folder) {
  if (!existsSync(join(folder, 'widget.ts'))) throw new Error('There is no widget.ts in this folder.');
  // For the editor. Not over something of the user with the same name.
  const isOurs = path => readFileSync(path, 'utf8').startsWith('/** What a widget can import from "driftglass".');
  const editor = join(folder, types);
  // Also not through a link, whether or not that leads to something.
  const there = lstatSync(editor, { throwIfNoEntry: false });
  if (!there || (there.isFile() && isOurs(editor))) copyFileSync(join(here, types), editor);
  let isShown = false;
  const again = () => {
    if (!build(folder) || isShown) return;
    isShown = true;
    // The widget notices new files by itself.
    const widget = spawn(exe, ['--card', `script:${join(folder, 'build')}`], { stdio: 'ignore' });
    widget.on('error', () => {
      console.log(`Driftglass can’t be started: ${exe}`);
      process.exit(1);
    });
    widget.on('exit', () => process.exit());
  };
  again();
  console.log('Save a file to see it change. Close the widget to stop.');
  let waiting;
  watch(folder, { recursive: true }, (_, name) => {
    if (!name || !/\.(ts|png|jpe?g|webp|gif)$/.test(name) || name === types) return;
    clearTimeout(waiting); // editors can save in more than one step
    waiting = setTimeout(again, 100);
  });
  await new Promise(() => {});
}

/** Opens the form that asks for a build that others can run, filled in. */
function publish(folder) {
  const { errors } = compile(folder, typescript.load());
  if (errors.length) throw new Error(`${errors.join('\n')}\n\nFix this first.`);
  const git = (...rest) => {
    const { status, stdout } = spawnSync('git', ['-C', folder, ...rest], { encoding: 'utf8' });
    return status === 0 ? stdout.trim() : undefined;
  };
  const repository = /github\.com[/:]([\w-]+\/[\w.-]+?)(\.git)?$/.exec(git('remote', 'get-url', 'origin') ?? '')?.[1];
  if (!repository) throw new Error('Put it in a public repository on GitHub first, with that as “origin”.');
  if (git('status', '--porcelain', '--', '.')) throw new Error('There are changes that aren’t committed yet.');
  const commit = git('rev-parse', 'HEAD');
  if (!git('branch', '--remotes', '--contains', commit)) throw new Error('Push it to GitHub first.');
  const address = new URL('https://github.com/driftglass-tb/widget-builds/issues/new');
  const answers = { template: 'build.yml', title: `Build: ${basename(folder)}`, repository, commit, folder: git('rev-parse', '--show-prefix').replace(/\/$/, '') };
  for (const [name, answer] of Object.entries(answers)) address.searchParams.set(name, answer);
  console.log(`Press Create in your browser, and the answer comes there in a few minutes.\n${address}`);
  spawn('explorer.exe', [address.href], { stdio: 'ignore' }).on('error', () => {}).unref();
}

/** What the Start menu shows for what's typed. */
function list(query) {
  const wanted = query.trim().toLowerCase();
  const run = (title, detail, ...rest) => ({ title, detail, run: 'node.exe', arguments: ['toolkit.mjs', ...rest], console: true });
  const names = existsSync(projects) ? readdirSync(projects) : [];
  const found = names
    .filter(name => existsSync(join(projects, name, 'widget.ts')) && name.includes(wanted.replaceAll(' ', '-')))
    .sort((a, b) => statSync(join(projects, b)).mtimeMs - statSync(join(projects, a)).mtimeMs);
  const results = found.flatMap(name => [
    run(`Try ${name}`, 'Shows it, and again when you save', 'try', join(projects, name)),
    { title: `Open the folder of ${name}`, detail: 'widget.ts is the widget', open: join(projects, name) },
    run(`Build ${name}`, 'Makes the package', 'build', join(projects, name)),
    run(`Publish ${name}`, 'Asks for one that others can run', 'publish', join(projects, name)),
  ]);
  if (wanted) results.push(run(`New widget called ${query.trim()}`, 'Makes one that works', 'new', query.trim()));
  if (!results.length) results.push({ title: 'Type a name for your first widget', type: 'widget ' });
  return results;
}

const [command, given = ''] = process.argv.slice(2);
const folder = resolve(given);
try {
  if (command === 'list') {
    console.log(JSON.stringify(list(process.env.DRIFTGLASS_QUERY ?? '')));
  } else if (command === 'setup') {
    await setup();
  } else if (command === 'new') {
    await setup();
    const made = create(given);
    console.log(`Made ${made}`);
    spawn('explorer.exe', [made], { stdio: 'ignore' }).on('error', () => {}).unref();
    await tryOut(made);
  } else if (command === 'try') {
    await setup();
    await tryOut(folder);
  } else if (command === 'build') {
    await setup();
    const worked = build(folder);
    if (worked) console.log(join(folder, 'build'));
    process.exitCode = worked ? 0 : 1;
  } else if (command === 'publish') {
    await setup();
    publish(folder);
  } else {
    console.log('Use this with: new <name>, try <folder>, build <folder>, publish <folder> or setup');
    process.exitCode = 1;
  }
} catch (error) {
  console.log(error.message);
  process.exitCode = 1;
}
// The window would be gone before anyone could read it.
if (['build', 'publish'].includes(command) && process.stdin.isTTY && process.env.DRIFTGLASS_SETTINGS !== undefined) {
  await createInterface({ input: process.stdin, output: process.stdout }).question('\nPress Enter to close.');
  process.exit();
}
