<img src="assets/icon.svg" width="64" height="64" alt="">

# windows task bar

Created in [T3 Code](https://t3.codes).


A lightweight replacement for the Windows 11 taskbar, in Rust and Win32. It hides
the built-in taskbar and shows a floating dock on whichever monitor the mouse is
on. When an app is maximized there, the dock tucks away: move the mouse quickly
towards it, or touch the small hint at the bottom of the screen, to bring it back.

A second dock in the bottom right has quick settings and the clock. A third in the
bottom left has CPU and memory meters and the weather. When an app is
maximized they all tuck away behind small hints, and the middle one shows the time.

Opening the middle one brings out the others too, and so does holding the Windows key.

Over fullscreen apps only the middle hint stays. Click it to open the dock, or turn
it off in the dock settings.

## Run

    cargo build --release
    target/release/taskbar-app.exe

- **Ctrl+Alt+B** (can be changed) switches between the dock and the Windows taskbar.
- Each app has one button. Dots under it mean that it has more than one window.
- **Click** it to focus or minimize the window. With several windows, that goes to the
  last used one, and then to the next with every click.
- **Hover** over it for live previews of its windows, and over a preview to see that window
  at full size. Click a preview to focus or minimize the window.
- **Middle-click** to close a window.
- **^** in the right dock opens the tray icons. They can be clicked and right-clicked as
  usual.
- **Right-click** for "Dock settings" and "Exit".

If the Windows taskbar is ever left hidden, run `taskbar-app.exe --restore`.

## Start menu

Tapping the Windows key, or clicking the first button on the dock, opens our own start
menu. Holding the key still brings out the docks, and shortcuts such as Win+E work as
usual. **Ctrl+Esc** opens the start menu in Windows, and the dock settings can give the
Windows key back to it.

Just start typing to find apps, files (by name, from Windows' search index and the
recently opened ones), pages in Windows' settings, and to shut down, restart, sleep, lock
or sign out. It also does sums (`12*7.5`, `20% of 60`, `sqrt(144)`) and converts units
(`5 miles in km`, `72f to c`); Enter copies the answer. Searching the web is always the last
result, and nothing is sent anywhere before that's chosen.

Start with one of these to look for one kind of thing. They're the same as in PowerToys
Run, and on their own they list everything of that kind:

| | |
|---|---|
| `>` | Run a command: in the Command Prompt, in PowerShell, or like Win+R |
| `.` | Apps |
| `?` | Files and folders |
| `$` | Windows' settings |
| `<` | Open windows |
| `=` | Sums and conversions |
| `??` | The web |

Ctrl+Shift+Enter runs an app or command as administrator.

- Before typing, it shows pinned apps, those that are used most, and recent files.
- **Right-click** an app to pin it or run it as administrator, or a file to show its folder.
- Arrow keys, Tab and Page Up/Down move around. Escape clears the text, then closes.
- Restarting, shutting down and signing out have to be chosen twice.

While an app that runs as administrator has focus, Windows doesn't let us see the keys, so
the Windows key opens the start menu in Windows. Pins are kept in
`%APPDATA%\TaskbarApp\start.txt`.

## Quick settings

The gear in the right dock opens quick settings, laid out like the ones in Windows.
The arrow on a tile or slider opens more:

- **Wi-Fi**: connect with a password, disconnect and forget networks. Work and school
  networks that need more than a password still go through Windows' settings.
- **Bluetooth**: pair and remove devices, and connect or disconnect audio ones.
- **Sound**: the output, and a volume mixer for each app.
- **Brightness** of each screen, if it can be controlled.

There are also tiles for aeroplane mode, night light, dark mode, the microphone, the mobile
hotspot, projecting, casting and live captions.

Some things rely on parts of Windows that Microsoft doesn't document, and could stop
working after an update: switching night light and do not disturb, choosing the sound
output, showing a window at full size from its preview, and the pictures and links of
notifications.

**Dock settings** at the bottom has the app's own: the full-width bar, the start menu,
starting at login, the shortcut, how easily the dock opens and how dark the glass is.

## Notifications and calendar

The clock opens your notifications, grouped by app, with a calendar under them that can be
folded away. Clicking a notification goes to what it's about, if it says where that is,
and otherwise just opens its app. Many programs made with Electron, such as Vesktop, don't
say. For those, only a click on the pop-up itself goes to the right place. The buttons in
notifications can't be pressed from here either.

The clock on a notification snoozes it. Windows then shows it again at that time, even
when this app isn't running. The bell switches Windows' do not disturb. Pictures are only
shown when they're stored on this PC, never fetched from the internet.

## Widgets panel

The grid button in the left dock opens the widgets panel, and the weather opens the
forecast. **Add widget** has ready-made ones, and lets you make your own with a form or
in HTML, CSS and JavaScript.

**Arrange** lets you drag widgets around, pull a corner to resize them, or remove them.
With the keyboard, use the arrow keys, Enter and Delete.

- The timer opens a small round window that stays on top and can be dragged anywhere. It
  counts a Pomodoro cycle (focus, breaks, and a longer break every fourth round) or a
  plain time, and carries on when the panel is closed.
- Widgets written in code run in a sandbox. They can use the internet, but can't reach
  files, programs or other widgets. `widget.save(value)` and `widget.load()` remember
  one value per widget.
  The CSS variables `--accent` and `--on-accent` follow the accent colour in Windows.
- **Export** and **Import** share a widget as a file.
- Everything is stored in `%APPDATA%\TaskbarApp\widgets.json`.
- The panel needs WebView2, which comes with Windows 11.

## Weather and privacy

The weather comes from [Open-Meteo](https://open-meteo.com). Every 30 minutes the app
asks Windows for this PC's location, rounds it to about 10 km and sends it there. To
stop that, turn off location access for desktop apps in Windows' privacy settings.
