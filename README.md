<img src="assets/icon.svg" width="64" height="64" alt="">

# Driftglass

**A lighter desktop for Windows 11.** It replaces the taskbar, Start menu, quick settings,
notification pane and widgets, and is written in Rust and plain Win32.

![Three floating docks, with the widgets panel and the notifications open](docs/overview.png)

<sub>The screenshots use demo data.</sub>

- **Floating docks** of frosted glass on whichever monitor the mouse is on. They tuck away
  when an app is maximized.
- **A Start menu** that finds apps, files, settings and windows, runs commands and does sums.
- **Window previews**, with a look at the full-size window when you hover over one.
- **Quick settings** for Wi-Fi, Bluetooth, sound for each app, brightness and more.
- **Notifications** that can be snoozed, with a calendar.
- **Widgets**, including your own, and a floating Pomodoro timer.
- **Light**: one `.exe` of about 4 MB. The docks and the Start menu are drawn natively and use
  roughly 20 to 40 MB of memory. The panels are too, and only run while one is open. There's no web
  engine in it.
- It follows your accent colour, and gives the Windows taskbar back whenever you want it.

> [!NOTE]
> This is a personal project, developed and tested on one PC with Windows 11. It hides the
> Windows taskbar while it runs, and restores its auto-hide setting afterwards. Nothing in
> Windows is replaced or removed.

## Contents

[Install](#install) · [Docks](#docks) · [Start menu](#start-menu) ·
[Quick settings](#quick-settings) · [Settings](#settings) · [Notifications](#notifications-and-calendar) ·
[Widgets](#widgets-panel) · [Privacy](#privacy) · [Known limits](#known-limits) ·
[How it works](#how-it-works) · [Development](#development)

## Install

Download `Driftglass-Setup.exe` from the
[latest release](https://github.com/driftglass-tb/driftglass/releases/latest) and run it.
It installs Driftglass for your Windows account, adds Start Menu shortcuts and registers an
uninstaller. It doesn't need administrator access. Driftglass needs Windows 11 on an ordinary
(x64) PC. The release also includes `driftglass.exe` for portable use without installation.

To update, right-click a dock, choose **Driftglass settings**, then **Check for updates** under
**General**. **Update and restart** downloads the new version, checks it and restarts the docks.
It works for installed and portable copies, and keeps your settings and files. Version 0.2.0 and
older don't have this yet: download and run the latest `Driftglass-Setup.exe` once instead.

The files aren't signed, so Windows may warn about them the first time: choose **More info**,
then **Run anyway**. If you'd rather not, build them yourself.

### Build it yourself

You need [Rust](https://rustup.rs) 1.88 or newer, and the "Desktop development with C++" part
of the [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/),
which Rust needs on Windows.

```powershell
git clone https://github.com/driftglass-tb/driftglass
cd driftglass
cargo build --release
.\target\release\driftglass.exe
```

To build the Windows installer as well, run:

```powershell
.\build-installer.ps1
```

It builds the release app and creates `dist\Driftglass-Setup.exe` with Windows' built-in
IExpress tool.

To publish a release, update the version in `Cargo.toml`, merge that change, then push a
matching `v` tag to the merged commit (for example, `v0.1.0`). GitHub Actions builds the
installer and portable executable and attaches both to a GitHub Release for that tag.

It also makes a `.vly` for VlyGet from [`vlyget.json`](vlyget.json), once
[that's turned on](https://github.com/vlyget/vlyget/blob/master/docs/publishing.md#an-app).
Don't pack 0.6.0 or older. They don't know `--before-uninstall`, and would open the docks instead of
cleaning up.

### Start, stop and remove

To start it with Windows, right-click a dock, choose **Driftglass settings** and turn on
**Start at login**.

**To go back**, press **Ctrl+Alt+B** for the Windows taskbar, or right-click a dock and choose
**Exit**. If the app ever crashes, a second small process brings the taskbar back. If it's
still hidden after that, run `driftglass.exe --restore`.

**To remove an installed copy**, use **Settings → Apps → Installed apps → Driftglass → Uninstall**.
The uninstaller restores the Windows taskbar and removes the app and its Start Menu shortcuts.
It keeps your settings and files in `%APPDATA%\Driftglass` and `%LOCALAPPDATA%\Driftglass`.
For a portable copy, turn off **Start at login**, exit, and delete `driftglass.exe`.

**If you used it as windows-task-bar**, exit that version, start `driftglass.exe`, and delete
`taskbar-app.exe`. Your settings, pins and widgets come along.

## Docks

The middle dock has your apps, the right one has the tray, quick settings and the clock, and
the left one has widgets, the weather and meters for CPU and memory.

When an app is maximized, they tuck away behind small hints at the bottom of the screen, and
the middle hint shows the time. To bring them back, do one of these:

- Move the mouse quickly towards the middle dock.
- Touch a hint, or swipe up from it.
- Hold the Windows key.

Over fullscreen apps only the middle hint stays. Click it to open the docks, or turn it off
in the settings. There's also a full-width bar that's always visible, for those who
prefer it.

![A preview of the Calculator above its button on the dock](docs/preview.png)

| Do this | To |
|---|---|
| **Click** an app | Focus or minimize its window, or go through its windows if there are more |
| **Drag** an app | Move it, pinned or not. Its place is remembered, also when it isn't open |
| **Hover** over an app | See live previews of its windows |
| **Hover** over a preview | See that window at full size |
| **Middle-click** an app | Open a new window of it |
| **Middle-click** a preview | Close that window |
| **Right-click** an app | Pin it to the taskbar, or unpin it later |
| **Right-click** a dock | Open the settings or exit |
| Click **^** | Open the tray icons, which work as usual |
| Tap **Win** | Open the Start menu |

Apps pinned to the Windows taskbar are also shown as pinned here when their shortcuts point
to a local app. Right-clicking one here can hide it from Driftglass without changing the
Windows taskbar.
| Hold **Win** | Bring out the docks |
| **Ctrl+Alt+B** (can be changed) | Switch between the docks and the Windows taskbar |

On a touchscreen, tap a hint or swipe up from it to bring out the docks. They tuck away again
when you swipe down on one, tap an app on them, tap elsewhere, or after a few seconds. Tapping
an app with more than one window shows previews to choose from. A long press is a right-click. In the Start menu, swipe
to scroll, and tap the search box for the on-screen keyboard, if Windows is set to show it.
Widgets on the desktop scroll and bring up the keyboard in the same way, and move above it.
For bigger buttons and hints, turn on **Touch mode** in the settings.

Each app has one button, and dots under it mean that it has more than one window.

Buttons also show what they do in Windows: small icons and numbers from apps, such as unread
messages, and a red background when a window wants attention. When the docks are tucked away,
the middle hint gets a red edge instead. To turn these off, use **Taskbar behaviours** in
Windows' settings.

## Start menu

![The start menu with pinned apps and a recent file](docs/start-menu.png)

Tapping the Windows key, or clicking the first button on the dock, opens our own start
menu. Holding the key still brings out the docks, and shortcuts such as Win+E work as
usual. **Ctrl+Esc** opens the start menu in Windows, and the settings can give the
Windows key back to it.

Just start typing to find apps, files (by name, from Windows' search index and the
recently opened ones), pages in Windows' settings, and to shut down, restart, sleep, lock
or sign out. It also does sums (`12*7.5`, `20% of 60`, `sqrt(144)`) and converts units
(`5 miles in km`, `72f to c`); Enter copies the answer. Searching the web is always the last
result, and nothing is sent anywhere before that's chosen.

Start with one of these to look for one kind of thing. They're the same as in PowerToys
Run, and on their own they list everything of that kind:

| Prefix | Finds |
|---|---|
| `>` | Run a command: in the Command Prompt, in PowerShell, or like Win+R |
| `.` | Apps |
| `?` | Files and folders |
| `$` | Windows' settings |
| `<` | Open windows |
| `=` | Sums and conversions |
| `??` | The web. Extensions can add to this, such as a summary |

![Running a command, and converting miles to kilometres](docs/search.png)

Ctrl+Shift+Enter runs an app or command as administrator.

- Before typing, it shows pinned apps, those that are used most, and recent files.
- **Right-click** an app to pin it or run it as administrator, or a file to show its folder.
- Arrow keys, Tab and Page Up/Down move around. Escape clears the text, then closes.
- Restarting, shutting down and signing out have to be chosen twice.

Pins are kept in `%APPDATA%\Driftglass\start.txt`.

### Extensions

Extensions add your own commands: open things, run scripts, search a site with a keyword, or
list live results from a program in any language. Each is a folder with a small JSON file.

**To add one**, choose **Extensions** in the settings, then **Browse catalog**. It has
the [approved extensions](extensions), and installs, updates and removes them with a click.
Each comes from its own repository, in the version that was approved.

**To make one**, type a name there and press **Create**. [Writing extensions](docs/extensions.md)
explains the rest, and how to get it into the catalog.

Extensions can run programs with the same access as you have. Those that didn't come from
the catalog are off until you turn them on, so only do that for those you trust.

**Widgets** can be made in TypeScript too, and only get what they ask for. [Making widgets](docs/widgets.md) explains how.
They stay where you put them, also after a restart, until you close them.

## Quick settings

<img src="docs/quick-settings.png" width="315" alt="Quick settings with tiles and sliders">

The gear in the right dock opens quick settings, laid out like the ones in Windows.
The arrow on a tile or slider opens more:

- **Wi-Fi**: connect with a password, disconnect and forget networks. Work and school
  networks that need more than a password still go through Windows' settings.
- **Bluetooth**: pair and remove devices, and connect or disconnect audio ones.
- **Sound**: the output, and a volume mixer for each app.
- **Brightness** of each screen, if it can be controlled.

There are also tiles for aeroplane mode, night light, dark mode, the microphone, the mobile
hotspot, projecting, casting and live captions.

**Driftglass settings** at the bottom opens the app's own.

## Settings

Right-click a dock and choose **Driftglass settings**. They open in a window of their own,
with a search, and everything you change is saved and applied at once:

- **General**: starting at login, Touch mode, updates, and the shortcut for the Windows taskbar.
- **Docks**: floating or full-width, how big they are, how dark the glass is and how easily they open.
  They're already smaller on small screens, such as a laptop at 150% scaling.
- **Start menu** and **Extensions**.
- **Notifications & timers**: the calendar and the alarm sound.
- **Profiles & backup**: save setups under a name, or export them to a file.

## Notifications and calendar

<img src="docs/notifications.png" width="315" alt="Notifications above a calendar">

The clock opens your notifications, grouped by app, with a calendar under them that can be
folded away. Clicking a notification goes to what it's about, if it says where that is,
and otherwise just opens its app. Many programs made with Electron, such as Vesktop, don't
say. For those, only a click on the pop-up itself goes to the right place. The buttons in
notifications can't be pressed from here either.

The clock on a notification snoozes it. Windows then shows it again at that time, even
when this app isn't running. On a touchscreen, swipe a notification to the side to dismiss it.
The bell switches Windows' do not disturb. Pictures are only
shown when they're stored on this PC, never fetched from the internet.

## Widgets panel

![The widgets panel](docs/widgets.png)

The grid button in the left dock opens the widgets panel, and the weather opens the
forecast. **Add widget** has ready-made ones, and lets you make your own with a form or
[in TypeScript](docs/widgets.md).

**Arrange** lets you drag widgets around, pull a corner to resize them, or remove them.
With the keyboard, use the arrow keys, Enter and Delete.

- The timer opens a small round window that stays on top and can be dragged anywhere. It
  counts a Pomodoro cycle (focus, breaks, and a longer break every fourth round) or a
  plain time, and carries on when the panel is closed.

  <img src="docs/timer.png" width="130" alt="The round floating timer">
- **Export** and **Import** share one that's made with the form as a file.
- Up to version 0.8.1, widgets could also be written in HTML, or show a web page. Those aren't
  shown anymore, but nothing of them is lost: **Save its code** puts one in a file, and the address
  of a page still opens in your browser.
- Everything is stored in `%APPDATA%\Driftglass\widgets.json`.

## Privacy

There are no accounts, and nothing is collected. The app itself only goes online for:

- **The weather**, from [Open-Meteo](https://open-meteo.com). Every 30 minutes the app asks
  Windows for this PC's location, rounds it to about 10 km and sends it there. To stop that,
  turn off location access for desktop apps in Windows' privacy settings.
- **The extensions catalog**, from GitHub, when you open it or install something from it.
- **Updates**, from GitHub, when you check for them or install one.
- **Your own widgets and extensions**, if they fetch something.

Searching the web from the Start menu opens your browser, and only when you choose it.

## Known limits

- Windows hides the keys from us while an app that runs as administrator has focus. So pressing
  the Windows key takes the focus from it until the key is let go or another one is pressed. A
  fullscreen game that runs as administrator may minimize because of that.
- Some things rely on parts of Windows that Microsoft doesn't document, and could stop working
  after an update: switching night light and do not disturb, choosing the sound output,
  showing a window at full size from its preview, the badges on apps, and the pictures and links
  of notifications.
- Many programs made with Electron don't say what a notification is about, so clicking one
  here only opens the app.
- The docks and the Start menu can't be read by screen readers yet. The panels and the settings can.
- The text is only in English.

## How it works

One `.exe` runs as a few processes, so that nothing heavy stays in memory:

| Process | What it does |
|---|---|
| Main | The docks, previews, tray and Start menu |
| `--watchdog` | Brings the Windows taskbar back if the main one stops unexpectedly |
| `--panel` | Quick settings, notifications, widgets or the settings window, drawn natively. Ends when that closes |
| `--timer` | A floating timer |
| `--card` | A widget in a window of its own |
| `--widget` | [Making and checking widgets](docs/widgets.md) |

| Code | What's in it |
|---|---|
| `src/bar.rs`, `dock.rs`, `layout.rs`, `order.rs`, `render.rs` | The docks: input, animation, layout and drawing |
| `src/glass.rs`, `surface.rs`, `canvas.rs` | Frosted glass, windows with transparency, and Direct2D |
| `src/start/` | The Start menu: search, calculator, extensions, and the hook for the Windows key |
| `src/quick/` | What's behind quick settings and notifications |
| `src/cards/` | Native widgets, as [Adaptive Cards](docs/cards.md) or [with a script](docs/widget-platform.md) |
| `src/toolkit/` | Making and checking widgets: the compiler, and getting the source of one |
| `src/ui/` | The toolkit for the panels: layout, drawing, input, text fields and screen readers |
| `src/panel/` | Quick settings, notifications, the widgets panel and the settings window |
| `src/preview.rs`, `peek.rs` | Live window previews |
| `src/status.rs` | Badges on apps, and windows that want attention |
| `src/update.rs` | Updating from the settings |
| `src/tray.rs`, `taskbar.rs`, `watchdog.rs` | Taking over from the Windows taskbar, and giving it back |

## Development

```powershell
cargo test      # some tests need a real desktop, and only run with -- --ignored
cargo clippy
```

Exit the running app before a release build, because Windows doesn't let its `.exe` be
replaced while it runs.

Built with [T3 Code](https://t3.codes) and Claude.

## Licence

[MIT](LICENSE)
