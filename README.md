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

Over fullscreen apps only the middle hint stays. Click it to open the dock, or turn
it off in the right-click menu.

## Run

    cargo build --release
    target/release/taskbar-app.exe

- **Ctrl+Alt+B** switches between the dock and the Windows taskbar.
- **Click** a window to focus or minimize it, **middle-click** to close it.
- **Right-click** for "Full-width bar" (always visible, apps make room for it),
  "Start at login" and "Exit".

If the Windows taskbar is ever left hidden, run `taskbar-app.exe --restore`.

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
- **Export** and **Import** share a widget as a file.
- Everything is stored in `%APPDATA%\TaskbarApp\widgets.json`.
- The panel needs WebView2, which comes with Windows 11.

## Weather and privacy

The weather comes from [Open-Meteo](https://open-meteo.com). Every 30 minutes the app
asks Windows for this PC's location, rounds it to about 10 km and sends it there. To
stop that, turn off location access for desktop apps in Windows' privacy settings.
