# Writing extensions

An extension adds commands to the Start menu, widgets, or both. It's a folder with an `extension.json`, and
any scripts or programs it needs. There's nothing to compile or install.

**To start one**, open **Driftglass settings**, choose **Extensions**, type a name and press
**Create**. That makes a working example and opens its folder:

```
%APPDATA%\Driftglass\extensions\
  my-extension\
    extension.json
    results.ps1
```

Changes are picked up the next time the Start menu opens. If something is wrong with the
file, the settings say what.

**To share one with everyone**, [add it to the catalog](../extensions/README.md). Or just send its
folder. Whoever gets it puts it next to their own and turns it on
in the settings. Extensions are off until then, because they can run programs with the same
access as you have. Only turn on those you trust.

## extension.json

```json
{
  "name": "GitHub",
  "description": "Search and open projects",
  "version": "1.0",
  "author": "You",
  "icon": "E774",
  "commands": [
    { "title": "Open my projects", "words": "code repositories", "open": "https://github.com/me" },
    { "title": "Search GitHub for {query}", "keyword": "gh", "open": "https://github.com/search?q={query}" },
    { "title": "New note", "run": "notepad.exe", "arguments": ["{folder}\\note.txt"] },
    { "title": "Copy my address", "copy": "me@example.com" },
    { "title": "Find an issue", "keyword": "issue", "run": "issues.ps1", "results": true }
  ]
}
```

Every command needs a `title` and one of these:

| | What it does |
|---|---|
| `open` | Opens a web address, a file, a folder, or something like `ms-settings:display` |
| `run` | Starts a program or a `.ps1` script. `arguments` is a list, and `"console": true` shows its window |
| `copy` | Copies this text |
| `type` | Puts this in the search box |

The rest is optional:

| | |
|---|---|
| `words` | Other words to find it by |
| `detail` | Shown on the right, instead of the name of the extension |
| `keyword` | One word. Typing it and a space passes on what comes after |
| `icon` | The code of a [Segoe Fluent icon](https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font), such as `E774`, or an `.ico` or `.exe` in the folder |
| `results` | With `run` and a `keyword`: the program answers with results. See below |
| `when` | The `id` of a setting. The command is only there while that's on |

These are filled in:

- `{query}`: what was typed after the keyword. In a web address it's escaped.
- `{folder}`: the folder of the extension.
- Variables such as `%USERPROFILE%`, in `open` and `run`.

Files in the extension's folder can be named without their path, and programs start in that
folder. Commands can be pinned with a right-click, like apps.

A command with the keyword `??` comes before the usual web search, which stays below it.
It works without a space too, like `??` itself.

## Settings

Extra features can have a switch, which shows under the extension in the settings:

```json
{
  "settings": [
    { "id": "web", "title": "Summarize the web with ??", "detail": "Sends what you type to example.com" }
  ],
  "commands": [
    { "title": "Summarize the web for {query}", "keyword": "??", "when": "web", "run": "summary.ps1" }
  ]
}
```

They're off until someone turns them on, also after an update, so use one for anything that
isn't expected from the description. In `detail`, say what it sends and where. Programs get
the ids of those that are on in the environment variable `DRIFTGLASS_SETTINGS`, with spaces
between them.

## Widgets

A widget is a [card](cards.md): a file that describes what to show. Those of extensions that are
turned on are in **Add widget**, in the widgets panel, and open in a window of their own.

```json
{
  "widgets": [{ "id": "build", "title": "Last build", "detail": "Of my project", "card": "build.json" }],
  "providers": [{ "id": "status", "run": "status.ps1" }]
}
```

`card` is a file in the extension's folder. `detail` is optional.

A card can get its data from a **provider**: a program that prints JSON as UTF-8 and stops, within
10 seconds. `run` and `arguments` are as for commands. The card asks for it by its `id`:

```json
"driftglass": { "sources": { "build": { "type": "provider", "id": "status", "every": 60 } } }
```

It only runs while the widget is open, and `${build.state}` is then the `state` that it printed. If
it fails, `${build.error}` says why.

## Results from a program

With `"results": true`, the program runs while you type after the keyword, and what it
prints becomes the list. It can be written in anything. What was typed is in the environment
variable `DRIFTGLASS_QUERY`, which is safer in scripts than `{query}` in the arguments, because
it's never mistaken for code or an option.

It prints JSON as UTF-8: a list, or an object with a list called `results`. Each result has a
`title`, maybe a `detail` and an `icon`, and one of `open`, `run`, `copy` or `type`. One that
has none of those copies its title. They're used exactly as they are, so nothing in them is
filled in.

```python
# "run": "python.exe", "arguments": ["dice.py"], "keyword": "roll", "results": true
import json, os, random

sides = int(os.environ["DRIFTGLASS_QUERY"] or 6)
print(json.dumps([{"title": str(random.randint(1, sides)), "detail": f"1 to {sides}"}]))
```

- It's started again when the text changes, and stopped if it isn't done by then or after 10
  seconds.
- Up to 100 results are shown.
- If it fails, its error is shown, and Enter copies it.
