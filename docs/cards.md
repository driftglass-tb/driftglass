# Native cards

An early version of widgets without a web page. A card is a file that describes what to show,
as an [Adaptive Card](https://learn.microsoft.com/adaptive-cards/), the format that Windows'
own widgets use. Driftglass gets the data and draws it natively. There's no code in a card.

<img src="card.png" width="352" alt="A card with the usage limits of Claude Code and Codex">

**This is early**, and the format can still change. Each card opens in a window of its own, which
doesn't come back by itself after a restart. [Extensions](extensions.md#widgets) can add cards to
**Add widget** in the widgets panel. To try one out:

```powershell
driftglass.exe --card system
driftglass.exe --card C:\cards\my.json # one of your own
```

Drag it anywhere. Right-click it, or press Esc, to close it. When you save the file, the card
changes with it. If there's a mistake in it, the card says so, under the last version that worked.

## An example

```json
{
  "type": "AdaptiveCard",
  "version": "1.6",
  "driftglass": {
    "size": "small",
    "sources": { "pc": { "type": "system", "every": 2 } }
  },
  "body": [
    { "type": "TextBlock", "text": "${round(pc.memory * 100)}%", "size": "extraLarge" },
    { "type": "ProgressBar", "value": "${pc.memory}", "max": 1, "color": "accent" },
    {
      "$data": "${pc.disks}",
      "$when": "${free < 50000000000}",
      "type": "TextBlock",
      "text": "${name} is almost full",
      "color": "attention"
    }
  ]
}
```

There's a longer one in [`src/cards/system.json`](../src/cards/system.json).

## Data

`driftglass` is our addition to the format. `size` is `small`, `wide` or `large`. A card gets
taller if it needs to. Each of the `sources` has a `type`, and `every`: how many seconds until it's
fetched again, 60 if you leave it out.

| Type | Gives |
|---|---|
| `system` | `cpu` and `memory` from 0 to 1, `cpuHistory` and `memoryHistory` with the last 60 of those, `memoryText`, and `disks` with a `name`, and `used`, `free` and `total` bytes |
| `provider` | What a program of the extension prints. `id` says which one, at most every 5 seconds. If it fails, there's only an `error` |
| `http` | The JSON at `url`, at most every 5 seconds. That's an `https://` address, or `http://127.0.0.1` for a program on this PC. If it fails, there's only an `error` |

## Filling it in

`${...}` works in any text, as in
[Adaptive Cards templates](https://learn.microsoft.com/adaptive-cards/templating/language):

- Names, such as `pc.disks[0].name`. Anything that's missing is empty, not a mistake.
- `+ - * /`, `== != < <= > >=`, `&& || !`, brackets, and text in `'single quotes'`.
- `if(condition, yes, no)` and `round(number, digits)`.
- `$data` on an item gives it other data, and repeats it if that's a list. Names then refer to that
  data. `$root` is everything, and `$index` counts from 0.
- `$when` leaves an item out unless it's true. Only `false` and nothing aren't true.

`{{DATE(...)}}` and `{{TIME(...)}}` show a time such as `2026-12-31T10:00:00Z` in your own time zone
and format. `DATE` can end with `, SHORT` or `, LONG`.

## What it can show

| Type | With |
|---|---|
| `TextBlock` | `text`, `size`, `weight`, `color`, `isSubtle`, `wrap`, `horizontalAlignment` |
| `Container` | `items`, and `style`: `emphasis` for a lighter background |
| `ColumnSet` | `columns` with `items` and a `width`: `auto`, `stretch`, a share such as `2`, or `80px` |
| `ProgressBar` | `value`, `max` (100 if you leave it out), `color` |
| `Driftglass.Graph` | `values` from 0 to 1, `color` |

They all take a `spacing`. Images, buttons and input aren't supported yet. A type that's missing
here is a mistake, but other properties that aren't supported are ignored.

Widgets with code are [planned](widget-platform.md).
