# Widget platform

How widgets with code work, and why. They're written in TypeScript, and get exactly what they say they need.
[Making widgets](widgets.md) is how to make one. This is for 0.7.0 and newer. The other kinds are in
[Native cards](cards.md) and [Writing extensions](extensions.md).

- **Developers** write a widget in a strict form of TypeScript, with a toolkit that's part of Driftglass.
- **A widget lists what it needs.** Driftglass gets those things for it. There's no way to ask for more.
- **The catalog** has the widgets that an admin of Driftglass reviewed. Users get a small package, and nothing
  else.
- **Other widgets** come as source. Users check that with the toolkit, and build it themselves.

## An example

The usage widget for Claude Code and Codex, which runs a Node.js program today:

```ts
import { bar, clock, column, either, files, literal, maybe, object, percent, show, text, time, title, widget } from "driftglass";

const Limit = object({ used_percent: percent, resets_at: maybe(time) });
const ClaudeLimit = object({ used_percentage: percent, resets_at: maybe(time) });
const Codex = maybe(literal("codex"));

const Claude = object({
  rate_limits: object({ five_hour: maybe(ClaudeLimit), seven_day: maybe(ClaudeLimit) }),
});
// Sessions with other providers have empty limits. Those don't match, so they're skipped.
const Session = object({
  timestamp: time,
  payload: object({
    type: literal("token_count"),
    rate_limits: either(
      object({ limit_id: Codex, primary: Limit, secondary: maybe(Limit) }),
      object({ limit_id: Codex, primary: maybe(Limit), secondary: Limit }),
    ),
  }),
});

export default widget({
  id: "usage",
  title: "AI usage limits",
  description: "How much of the limits of Claude Code and Codex is used",
  version: "1.0",
  size: "wide",
  needs: {
    now: clock({ every: 30 }),
    claude: files.json("{home}/.claude/usage-cache.json", Claude, { every: 30 }),
    codex: files.newest("{home}/.codex/sessions/{year}/{month}/{day}/rollout-*.jsonl", Session, {
      by: "timestamp",
      days: 14,
      every: 30,
    }),
  },
  view: ({ now, claude, codex }) => {
    const limit = (name: string, used: number, resets: number | null) =>
      resets !== null && resets <= now
        ? text(`${name}: reset`)
        : column(text(`${name}: ${Math.round(used)}%`), bar(used, { max: 100 }));

    return column(
      title("Claude Code"),
      show(claude, ({ rate_limits: { five_hour, seven_day } }) => [
        five_hour && limit("5-hour limit", five_hour.used_percentage, five_hour.resets_at),
        seven_day && limit("Weekly limit", seven_day.used_percentage, seven_day.resets_at),
      ]),
      title("Codex"),
      show(codex, ({ payload: { rate_limits: { primary, secondary } } }) => [
        primary && limit("5-hour limit", primary.used_percent, primary.resets_at),
        secondary && limit("Weekly limit", secondary.used_percent, secondary.resets_at),
      ]),
    );
  },
});
```

`show` handles data that's still loading or that failed. Reading a value without checking for those is a
type error. The real one also has to say when data is old, and to look at how long each Codex limit lasts.

This replaces the reader, not the status line script that writes `usage-cache.json`. Installing that
changes the settings of Claude Code, so it stays in an extension with full access.

## What a widget can need

This list is the whole platform. Anything that isn't on it can't be done.

| Need | Gives the widget | What the user is told |
|---|---|---|
| `clock` | The time, every so often | Nothing |
| `system.cpu`, `.memory`, `.disks` | Those numbers | Sees how busy your PC is |
| `http.get(address, shape)` | The fields in `shape` | Gets data from api.example.com |
| `http.image(address)` | An image, only to show | Shows an image from cam.example.com |
| `imageAt(site)`, in the shape of an `http.get` | The images that the reply has the addresses of | Shows images from covers.example.com |
| `files.json(path, shape)` | The fields in `shape` | Reads .claude\usage-cache.json in your user folder |
| `files.newest(pattern, shape)` | The newest record that matches, from files with JSON on each line | Reads files in .codex\sessions in your user folder |
| `setting.text`, `.number`, `.choice`, `.toggle` | What the user filled in | Shown as settings |
| `setting.secret` | Nothing itself. An `http.get` can use it | Asks for a key, and sends it to api.example.com |
| `storage(shape)` | Up to 100 KB of its own | Nothing |
| `link(address)` | An action for a button | Opens example.com when you click |
| `links(site)` | The same, for any address on that site | Opens pages on example.com when you click |
| `copy` | An action for a button | Copies text when you click |

Details that matter:

- **Everything is fixed when it's built.** Addresses, paths and shapes are constants. `http.get` can have
  holes for settings, such as `?city={city}` or a header with a secret, and Driftglass fills and escapes
  those. The site can't have holes. The script never makes a request itself, so **it can't put what it read
  from a file into one**.
- **Only the fields in the shape arrive.** Codex sessions have whole conversations in them. This widget
  gets percentages and times. A shape can't say "anything", and people see the fields too.
- **Secrets** are only sent to the address that was approved for them, and are left out of errors and logs.
  That site decides what it answers, so it could still give the key back.
- **Actions belong to a button.** The script says what a button does, and Driftglass does it after a real
  click. It checks then that the address is one from `needs`. Where the site leads after that is up to the
  browser. A widget never reads the clipboard.
- **Web:** `https://` only, at most every 5 seconds and 1 MB. No cookies or Windows sign-in. Redirects aren't
  followed. The address that it really connects to can't be this PC or on the local network, whether
  `needs` has a name or a number.
- **With a proxy** in Windows' settings, that one connects, so we can't see where to. Then what we find for the
  name can't be on the local network. A proxy could still find something else, and connect to that. But without a
  certificate for the same name, nothing is sent to it or comes back. Proxies that want a sign-in don't work.
- **Settings** are ours: right-click a widget to fill them in. A widget can read them, but not change them.
  Secrets are encrypted by Windows for this user.
- **Files:** only JSON, only reading, and only below `{home}`, `{appdata}` or `{localappdata}`, on a drive of
  this PC. The part before the first `*` or date is the folder that was approved, and needs at least one
  name. Links and junctions below it aren't followed, and the opened file has to be in it before it's read.
  That folder can be a link itself, for people who moved it to another drive. Widgets can't make links.
- **Driftglass has limits too:** on the bytes, records and time that a file need takes, and on how much waits
  to be done, for each widget and for all of them together.

Not at first: sending data, programs on this PC (`127.0.0.1`), sound, writing files,
and password boxes. Starting programs will never be on the list.

## The language

TypeScript with everything strict, and without the ways around it:

- No `any`, casts (other than `as const`), `!`, `@ts-` comments of any kind, `eval`, `new Function` or `import()`.
  What gives `any` in plain TypeScript, such as `JSON.parse`, gives `unknown`.
- `Date` can calculate and format, but doesn't know what time it is. That's what `clock` is for.
- Imports are only from `driftglass` and the widget's own files. There are no npm packages at first.
- `needs` is read from the source without running it, so it has to be written out with constants.
- Using something that isn't in `needs` is an error. So is needing something that isn't used.

**These rules help developers. Users don't depend on them**, because a compiler has mistakes that someone
could use. What protects users is the next part.

The view has the elements that cards have, plus buttons, inputs, images, scrolling, and `canvas` for drawing
freely. An HTML-like way of writing can be added later.

Images are in `widget.json`, so they're approved or signed with the rest. The script only has their names. Driftglass reads them with
decoders in safe Rust, and with limits on their size, because they come from others too.

Those from the web follow the same rule as everything else: **a script can't put what it read in a request.** An
address is a constant, or comes from a reply of the web, and never from the script or a file. Driftglass gets every image
in a reply, also those that aren't shown, because otherwise a script could tell the site something by what it shows.

## Running it

```
driftglass.exe, one for each widget        the same exe, locked down
┌──────────────────────────────┐  needs   ┌────────────────────────┐
│ checks the package           │ ───────▶ │ QuickJS                │
│ gets what's in `needs`       │          │ no files, web, windows │
│ draws, and handles clicks    │ ◀─────── │ or other programs      │
└──────────────────────────────┘   view   └────────────────────────┘
```

- The script runs in a process of its own, in an AppContainer without any capabilities. If someone breaks
  out of QuickJS, they're still in there.
- Each widget has its own AppContainer, so they can't reach each other. The process can't start others, gets
  no environment variables from the user, and inherits only its pipes to Driftglass, which others can't
  open. It can still read what Windows lets every app read, such as system files.
- All it can do is send a view, and get data and clicks. Driftglass treats what it sends as hostile:
  checked, and limited in size.
- The list of needs comes from the checked package. The script can't send or change one.
- To start with: 64 MB of memory, 1 second for each event, 500 elements, and 5000 shapes on a canvas. One
  that goes over is stopped, and its window says so. Nothing runs while it's hidden, other than fetching.

## The package

It's a folder in `%APPDATA%\Driftglass\widgets\`, **not** the one for extensions. Whatever is changed in it,
it's never read as an extension, which could run programs. In the settings they're in one list.

| File | |
|---|---|
| `widget.json` | Made by the compiler: `id`, name, description, version, compiler version, `needs`, and the SHA-256 of the code. The workflow adds the publisher, repository and commit |
| `widget.js` | The code, as text. Not bytecode, which QuickJS doesn't check |
| `widget.sig` | Only for what was built on this PC: the signature of the exact bytes of `widget.json` |

- `widget.json` has the SHA-256 of the code, so knowing that one is right is enough for both.
- The signature is ECDSA P-256 with SHA-256, which Windows can check without another library.
- Driftglass reads the files once, checks those bytes, and runs those same bytes. It does so every time a
  widget starts. Files that aren't in the list are never used.
- A widget **is** its publisher and `id`, not its folder. The publisher is the number of a GitHub account,
  because names can be given up and taken by someone else. Approval, settings and storage belong to that.
  Your own builds are kept apart: they belong to the key of that PC, whatever publisher they name.

## Who is trusted

| | On the PC that built it | Everywhere else |
|---|---|---|
| In the catalog | Runs after showing its needs | The same |
| Built from source | Runs after showing its needs, marked **Development** | Blocked |
| Anything else, or changed | Blocked | Blocked |

**Neither gives more access.** The needs are enforced the same way for both.

- **In the catalog** means that an admin of Driftglass read the source, and merged the pull request with the SHA-256 of
  exactly this `widget.json`. Another build of the same widget, also a newer one, isn't in it until that's merged too.
- **Built from source** means that it was made on this PC. The toolkit signs it with a key in Windows' own key store, from
  which it can't be exported. People don't see that. It's there so that a package that someone else made can't skip the
  check, and so that there's no developer mode, which a scam could tell people to turn on.
- The code can be someone else's, so what's built here asks too. If it needs nothing outside its window, it just starts.

For a widget that isn't in the catalog, people decide themselves. The toolkit helps with that: `check` compiles the
source, and says whether it follows the standard and what it can do. **That's no proof that it's safe.** It says so,
and that someone still has to read the code. A package can't be checked like that, because the compiler only knows source.

What a widget can do is always said in the same words, which come from `needs`. The publisher can't change them. For
widgets with `links` that also read files or use a key, it adds that they could put what they read in a link. Links are
the one way left for a widget to send out what it knows.

**Updates:** if a new version needs something that wasn't approved, that's shown before it's installed.
All of `needs` is compared, so also a wider pattern, another field, or a key for another address. Saying no
keeps the version that's there. If the files were replaced by hand, the widget is off until someone
agrees. Needing less never asks.

**What was approved, and what came from the catalog, is remembered outside the widget's folder**, with the
SHA-256 of `widget.json`, and compared at every start. For extensions, the `.catalog` file is inside the
folder, so one from someone else could bring its own.

**Blocking:** a list next to the catalog can block a package, a widget or a publisher. Like the catalog, it comes over HTTPS
from the `main` branch. It's fetched once a day while there are widgets from the catalog, and the last one is kept if that
fails. It's checked before a widget starts, and a new one also stops those that are running. Until there has been one,
no widgets from the catalog start. It isn't used for what was built on this PC.

This protects against widgets. It can't protect against other programs that already run as the user.

## Packages for the catalog

They're built in public by a workflow on GitHub, [in a repository of its own](https://github.com/driftglass-tb/widget-builds),
so that what's installed is what the reviewer read:

1. A developer opens an issue there, with their public repository and a commit. That starts the workflow.
2. It checks that it's theirs: whoever opened the issue owns the repository, or is in the list of publishers in a file in
   it, by the number of their account. An `id` belongs to the first repository of that owner that used it.
3. It compiles exactly that commit, with a fixed version of the compiler, and never runs the widget's code.
4. It adds the publisher, repository and commit, and publishes the package. Anyone can build it again and compare.

Nothing can be installed from there until its SHA-256 is merged into the catalog.

**Versions up to 0.10.0** also want a signature of that workflow in `widget.sig`, and a list of `keys` in `blocked.json`.
Newer ones use neither. As long as the older ones should be able to install from the catalog, the workflow has to keep signing.

## The toolkit

Part of Driftglass, in `src/toolkit/`, as `driftglass --widget` and in the Start menu. [Making widgets](widgets.md#start)
says how to use it.

- **New widget** makes one that works.
- **Try it** opens it in a real window, and again on every save. Mistakes point to the line.
- **Build** makes the package, for this PC only.
- **Check** says whether the source of any widget follows the standard, and what it can do. It takes a folder or the
  address of a repository on GitHub, and never runs the code.

`compiler.mjs` has the rules. It needs the type checker of TypeScript, and there's only one of those, in JavaScript. So
both run in QuickJS, which is there for widgets already. That takes about a second and a half, and nobody
needs Node.js. The workflow for the catalog and the tests of the compiler do run it in Node.js, and a test checks that both make exactly the same.

TypeScript is larger than Driftglass itself. So a fixed version is downloaded with a checksum when it's first used,
after asking.

## Extensions that exist today

They keep working, with cards and programs, and can stay in the catalog. They're all labelled
**Full access to your PC**.
An extension is either that or a strict widget, never both.

Strict widgets go in a list of their own in `catalog.json`, called `widgets`, with the SHA-256 of their
`widget.json`. Versions that don't know it only read `extensions`, so they don't offer something they
can't run.

## What about DLLs?

They'd be faster and wouldn't need QuickJS, but they need a compiler to native code, builds for both x64 and
ARM64, and memory management of their own. Drawing is native already, and most widgets mostly wait. So
scripts come first.

It stays possible: the same source could become a DLL that runs in the same locked-down process, with the
same needs and signature. The reason to do it would be a real widget that can't keep up. The test is a
canvas with 1000 moving shapes: if a script can't do 60 frames a second on an ordinary laptop, look at
WebAssembly first, and then at DLLs. The first measurement, in step 2, was 60 frames a second, with half of
one processor core. DLLs made by other compilers are never loaded.

## Order

Each step works by itself, and ends with something to try.

1. ✅ **Running a script.** QuickJS in the locked-down process, `needs` with `clock`, `system` and `files`, and
   the view. *Done when* the usage widget works without Node.js, and a hostile script
   can't open a file that isn't open to every app, reach the web, start a program or hang Driftglass.
2. ✅ **The rest of `needs`,** buttons, inputs and `canvas`. *Done when* a clock, a weather widget with a key and
   a small game work, and the canvas has been measured.
3. ✅ **The toolkit,** with the strict language and builds for your own PC. *Done when* someone else can make
   a widget with only the documentation.
4. ✅ **Trust.** *Done when* every row of the table above has a test, with changed files and a wrong key.
5. ✅ **The catalog,** blocking and the label for full access.

What step 1 showed: Windows starts our exe in an AppContainer from a folder of the user, without changing
its permissions. The process of a script takes 2 to 3 MB, next to 8 MB for the window. The engine makes the
exe 1 MB larger.

To try one of [ours](../widgets) from its source, sign it for this PC first:

```powershell
cargo run -- --sign-widget "$PWD\widgets\usage\build" # or clock, weather or snake
cargo run -- --card "script:$PWD\widgets\usage\build"
```
