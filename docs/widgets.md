# Making widgets

A widget is written in TypeScript. It says what it needs, gets exactly that, and says what to show.
Driftglass does the rest: getting the data, drawing, and the window.

This needs Driftglass 0.7.0 or newer, and 0.8.0 for images from the web and those that aren't `.png`. Why it works this way is in [the design](widget-platform.md).

## Start

You need [Node.js](https://nodejs.org) 22 or newer, and the **Widget toolkit** extension: open **Driftglass
settings**, choose **Extensions**, then **Browse catalog**. Type `widget` in the Start menu, a space and a name,
and choose **New widget called …**. The first time, it asks to download TypeScript.

That makes a folder in `Documents\Driftglass widgets`, opens it, and shows the widget. Change `widget.ts` in
any editor, and the widget changes when you save. If there's a mistake, the window of the toolkit says where. To
go on with one later, type `widget` and its name.

It works in a terminal too:

```powershell
node toolkit.mjs new "My widget"
node toolkit.mjs try "C:\path\to\my-widget"
node toolkit.mjs build "C:\path\to\my-widget"
node toolkit.mjs publish "C:\path\to\my-widget"
```

`build` makes the package, in a folder called `build`. Set `DRIFTGLASS_EXE` to use another copy of Driftglass.

## Sharing it

What you build is signed for your own PC, and doesn't run anywhere else. For others:

1. Put it in a public repository of yours on GitHub, and push it.
2. Type `widget` and its name in the Start menu, and choose **Publish**. That opens a form that's already filled in.
3. Press **Create**. [Our workflow](https://github.com/driftglass-tb/widget-builds) builds and signs it, and answers with a
   link. That takes a few minutes, and nobody has to approve it.

People put the folder in the `.zip` in `%APPDATA%\Driftglass\widgets`. Then it's in **Add widget**, in the widgets panel.
Everyone who gets it sees what it needs before it runs, and that nobody reviewed it. For a new version, raise the
`version`. People are only asked again if it needs more than before.

**To get it in the catalog,** where people can install it with a click and don't get that warning, open a pull request here.
[The catalog](../extensions/README.md#widgets) says how.

For a repository of a team, it has to have a `driftglass.json` that says who can publish. The answer to your first try
says exactly what to put in it.

## An example

```ts
import { bar, button, column, http, links, number, object, setting, show, string, text, title, widget } from "driftglass";

const Repo = object({ full_name: string, html_url: string, stargazers_count: number });

export default widget({
  id: "stars",
  title: "Stars",
  description: "How many stars a repository on GitHub has",
  version: "1.0",
  size: "small",
  needs: {
    owner: setting.text("Owner", { default: "microsoft" }),
    name: setting.text("Repository", { default: "typescript" }),
    goal: setting.number("Goal", { default: 100_000, min: 1 }),
    repo: http.get("https://api.github.com/repos/{owner}/{name}", Repo, {
      every: 600,
      headers: { "User-Agent": "driftglass-widget" },
    }),
    page: links("https://github.com"),
  },
  view: ({ goal, repo, page }) =>
    show(repo, ({ full_name, html_url, stargazers_count }) =>
      column(
        title(full_name),
        text(stargazers_count, { size: "extraLarge" }),
        bar(stargazers_count, { max: goal }),
        button("Open", page(html_url)),
      ),
    ),
});
```

There are more in [`widgets`](../widgets), and everything has a description in
[`driftglass.d.ts`](../extensions/widget-toolkit/driftglass.d.ts), which editors show.

`size` is `small`, `wide` or `large`. A widget gets taller if it needs to. The `id` has small letters, digits and
hyphens, and can't change later, because settings and what's stored belong to it.

## Needs

| | Gives the view |
|---|---|
| `clock({ every })` | The time in milliseconds, every so many seconds. `1 / 60` for something that moves |
| `system.cpu()`, `system.memory()` | `now` and `history`, from 0 to 1. Memory also has a `text` |
| `system.disks()` | A list with `name`, and `used`, `free` and `total` bytes |
| `http.get(address, shape)` | Data from the web |
| `http.image(address)` | An image that's always at the same address, such as that of a webcam |
| `files.json(path, shape)` | Data from a file with JSON |
| `files.newest(path, shape, { by, days })` | The newest record from files with JSON on each line |
| `setting.text(title, { default })`, `.number`, `.toggle` | What someone filled in. They right-click the widget for that |
| `setting.choice(title, ["EUR", "GBP"])` | The one that was chosen, which is the first until then |
| `setting.secret(title)` | Nothing. It can only be used in an `http.get` |
| `storage(shape, initial)` | `value`, and `set(value)` to remember another one. Up to 100 KB |
| `link(address)` | Something for a button |
| `links(site)` | A function that makes something for a button, from an address on that site |
| `copy()` | The same, from the text to copy |

- **All of it has to be a constant**, because people see it before they turn the widget on. A `const` with a text
  or number is fine too.
- **Everything has to be used.** Asking for more than that is a mistake.
- **Addresses** start with `https://`. After the site, `{name}` is filled in with the setting that's called that.
  It works in `headers` too. Web data and files are fetched every 60 seconds, or `every`, but never faster than 5.
- **Paths** start with `{home}`, `{appdata}` or `{localappdata}`, and have `/` between folders. For `files.newest`
  they can have `{year}`, `{month}` and `{day}`, and a `*` in the name of the file, after at least one folder.
- **Not possible:** sending data, `http://`, this PC or the local network, starting programs, writing files.

## Shapes

A shape says which fields you want. You only get those, with the right types. If something doesn't fit, all of it fails.

`string`, `number`, `boolean`, `percent` (from 0 to 100), `time` (you get milliseconds), `literal("a")`,
`maybe(shape)` (`null` if it's missing), `listOf(shape)`, `object({ name: shape })`, `either(shape, shape)`. For more
than two, put one `either` in another.

`imageAt(site)` is for an image that a reply from the web has the address of. It only works in an `http.get`:

```ts
const Album = object({ title: string, cover: imageAt("https://covers.example.com") });
const Weather = object({ icon: imageAt("https://openweathermap.org/img/wn/{}@2x.png") });
```

The first is for whole addresses, which have to be on that site. In the second, what's in the reply goes in the `{}`.
You get something for `image(…)`. All of them are fetched, up to 20 for each reply, and those that can't be shown are
left out. One is fetched once, and kept while replies have the same address: for an image that changes, use
`http.image`. At most 4 needs can have images. They can be 1 MB each, and are made smaller if they're more than 1024
pixels wide or high, or less than that if there are more than 3.

Data from the web and files can be on its way, or have failed. `show(data, view)` shows that, and calls `view`
once it's there. After a change of the settings in an address, it's loading again. Or look at `data.state` yourself: `"loading"`, `"failed"` with an `error`, or `"ready"` with a `value`.

## What it can show

| | |
|---|---|
| `text(content, { size, bold, subtle, color, align, wrap })` | `title(content)` is a bold one |
| `column(…)`, `box(…)` | Under each other. A box has a lighter background |
| `row(…)` | Next to each other. `fill(…)` in it takes the rest of the width |
| `bar(value, { max, color })`, `graph(values, { color })` | |
| `button(label, does, { primary, wide })` | `does` is a function, or comes from `link`, `links` or `copy` |
| `input(name, { value, hint, onChange, onEnter })` | One line of text |
| `image(source, { width, align })` | A file of yours, or one from the web. As large as it is, without a `width` |
| `scroll(name, { height }, …)` | Under each other, and it scrolls if that's higher than `height` |
| `canvas({ width, height, onPress, onMove, onKey }, draw)` | For drawing anything |

All of them can have a `gap` above. `null` and `false` are left out, so `isLate && text("Late")` works. `timeOf(ms)`
and `dateOf(ms)` are texts in the user's own format.

Images of your own are next to `widget.ts`, and become part of the widget. They look best at twice the size that they're shown
at. They can be `.png`, `.jpg`, `.webp` or `.gif`, which doesn't move. All of them together can be 500 KB, and 4 million
pixels. A photo that's only turned by what its camera wrote in it, is shown without that.

```ts
import sun from "./images/sun.png";
// …
view: () => image(sun, { width: 48 }),
```

The view is made again when there's new data, and after every click or key. To remember something until the widget
closes, use a variable outside the view. After that, use `storage`. Its `set` can be called in the view too, and doesn't
make the view again by itself.

```ts
let clicks = 0;
// …
view: () => button(`Clicked ${clicks}`, () => { clicks++; }),
```

A finger scrolls a `scroll`, except on a canvas in it with `onMove`: that gets the finger.

A canvas is as wide as there's room for, and has its own lengths: 324 wide if you leave it out, and 140 fits a small
widget.

```ts
canvas({ width: 140, height: 140 }, (g) => {
  g.circle(70, 70, 60, { fill: "#ffffff12", stroke: "accent", width: 3 });
  g.text("12", 70, 24, { align: "center", bold: true });
});
```

```ts
g.rect(x, y, width, height, { fill, stroke, width, radius });
g.circle(x, y, radius, { fill, stroke, width });
g.arc(x, y, radius, from, to, { stroke }); // in degrees, clockwise from the top
g.line(x1, y1, x2, y2, { stroke, width });
g.path([[x, y], [x, y]], { stroke, fill, closed });
g.text(content, x, y, { size, bold, align, fill }); // y is the middle of its height
g.image(source, x, y, width, height);
```

Colors are `accent`, `text`, `subtle`, `good`, `warning`, `attention`, or such as `#ff8800`. Outside a canvas it's `accent`,
`good`, `warning` or `attention`.

## The language

It's TypeScript with everything strict, and without the ways around it: no `any`, casts, `!` or `@ts-ignore`. Check what
something is instead. There's no `fetch`, `setTimeout`, `console` or anything else of browsers and Node.js, and
no packages. `new Date(ms)` works, but the time itself comes from `clock`.

You can use more files: `import { a } from "./other"`.

A view gets a second, and a widget 64 MB. If it needs more, it's stopped until you change or reopen it.
