# Ember

[![build](https://github.com/Niels27/ember/actions/workflows/build.yml/badge.svg)](https://github.com/Niels27/ember/actions/workflows/build.yml)
[![codeql](https://github.com/Niels27/ember/actions/workflows/codeql.yml/badge.svg)](https://github.com/Niels27/ember/actions/workflows/codeql.yml)

Dim and warm every monitor in the evening on a schedule you draw yourself, then switch the whole setup with one hotkey.

Ember is a Windows tray app for people who want their screens to fade at fixed times of their own choosing instead of following the sun. You drag the fade times and levels on two graphs, one for brightness and one for color temperature, and save each schedule as a profile. It does not change the hardware brightness of a monitor and does not work while Windows HDR is on.

![Main window with three profiles, the live sliders and the brightness and temperature graphs](docs/main.png)

![Tray menu with quick brightness and temperature sliders](docs/tray.png)

![Options drawer with the shortcuts and system settings](docs/options.png)

## Features

- Profiles as tiles. "New from this one" copies the current profile, and hovering a tile shows a delete button.
- Two graphs per profile. Drag the dots to change when a fade starts and ends and how far it goes, or drag a flat part of the curve up and down. Click a value above a graph to type it instead, and click a profile's name to rename it. The first profile is the default: it can't be renamed or deleted.
- Link brightness and temperature so both fade at the same times, or unlink them and set each on its own.
- Three fade speeds for changes you make: Gentle, Standard and Instant. A switch between profiles fades at the slower of their two speeds, in both directions.
- Undo and redo (Ctrl+Z, Ctrl+Y). Hold the undo button to go back to where you started.
- Suggest fills in two-hour fades around your local sunset and sunrise, down to 60% and 3000 K. It uses Windows location services if they are allowed, otherwise it estimates from your time zone.
- Per-program profiles: give a profile a list of programs and choose for each one whether it counts while it is in focus or for as long as it runs. When programs of several profiles count, the one in front decides. When none does any more, Ember goes back to the profile you last picked. A profile you pick yourself wins until the programs ask for a different one. The Apps button shows how many of them count right now (1/2), and the tray menu says Auto switched while one of them has taken over; that profile's tile is selected and tagged Auto. The Auto button next to the on/off switch turns this off for a while (Manual) without emptying the lists.
- Exclude programs: Ember pauses and shows a neutral screen while any of them runs, which is useful for games and color work. The tray menu says Paused meanwhile.
- Global hotkeys, all rebindable. The defaults use Ctrl+Alt: arrows for brighter, dimmer, warmer and cooler, Page Up and Page Down for the next and previous profile, End to turn Ember on or off and Home to go back to the profile after adjusting by hand. Insert opens the window and Enter opens the tray menu; the layers button next to those two makes them open on top of other windows.
- Shortcut pop-ups (an option; on by default): a small notice in the bottom right corner shows what a shortcut did, such as the new brightness, and fades away. Clicks go through it. It cannot appear over games in exclusive full screen.
- Right-click the tray icon for two quick sliders, left-click it to open the window.
- Starts with Windows, hidden in the tray (an option; Ember turns it on the first time it runs).
- A reset button next to the Shortcuts title appears when a shortcut or option differs from its default. It leaves your profiles and excluded programs alone.
- 24-hour or 12-hour clock (an option; 24-hour by default). In 12-hour mode you can type times like 7:30 PM, 7:30-9:30 PM or plain 24-hour times.
- Updates itself. Once a day Ember checks GitHub for a new release and shows a dot on the gear button and an "Update to version X" item; it only asks with a prompt for releases marked important. Nothing is installed until you click, and the download is checked against the release's `SHA256SUMS.txt` first.

## Download

Get `Ember.exe` from the [Releases](../../releases) page. It is a single exe of about 1 MB with no installer, for 64-bit Windows 10 and 11. It needs the Microsoft Edge WebView2 Runtime, which Windows 11 includes and most Windows 10 PCs already have.

The exe is not code-signed, so Windows SmartScreen may show a warning on first run. See [Security and privacy](#security-and-privacy) for how to verify a download.

## Getting started

1. Run `Ember.exe`. It opens with one profile that fades to 65% and 3400 K from 20:00.
2. Drag the dots on the graphs until the fades start and end when you want, or press Suggest.
3. Close the window. Ember keeps running in the tray and follows the schedule day and night.

The gear button lists the shortcuts and the system options: start with Windows, whether the close button quits, and the programs to exclude.

## How it works

Ember works out the brightness and color temperature for the current time from the active profile and applies them to every attached display through the Windows gamma ramp. Fades follow a smooth curve, and changes you make by hand ease in at the chosen fade speed. A change by hand sits on top of the profile, so fades keep running. It lasts until the next fade starts, until you go back to the profile or until you pick another one. When a program switches the profile, the change stays with the profile you made it in and is back when you return to it; set Adjust in the options to All profiles to take it along instead. Brightness scales the ramp; color temperature is converted to red, green and blue factors with Tanner Helland's approximation.

Because it uses the gamma ramp, Ember works on any monitor, including laptop panels and TVs, but it is a software filter: the backlight stays as bright as it is. Gamma ramps do not work reliably while Windows HDR is on. Some graphics drivers limit how far a gamma ramp can go, so very low brightness or very warm settings may stop at the driver's limit. In both cases Ember names the monitor in a notice in its window and tray menu.

The window and the tray menu are web pages in WebView2, which takes over 100 MB while one of them is open. Ember unloads it when you close the window and 20 seconds after the tray menu closes; in the tray it is a single process of about 5 MB. The first time you open the tray menu after that takes about a second.

On a calibrated monitor Ember works on top of the calibration in its color profile (the `vcgt` tag, or the result of the Windows calibration wizard), and goes back to that calibration at neutral and when it quits. Colors are only accurate at 100% and 6500 K; use the exclude list for programs that need them.

## Security and privacy

- Network: no telemetry. Once a day, and when you click Check for updates, Ember asks `api.github.com` for the latest release of this repository; when you install an update it downloads `Ember.exe` and `SHA256SUMS.txt` from this repository's release. Turn off Check for updates daily in the options to stop the daily request. Suggest asks Windows location services for your position; if you turn those off it uses your time zone. The WebView2 runtime that draws the window is Microsoft's and follows its own settings.
- Permissions: runs without admin rights. Windows blocks shortcuts and windows of normal programs over a program that runs as administrator, which some full-screen games do; for those, Ember can restart itself as administrator when you ask for it. That lasts until it quits. Games in exclusive full screen cannot be drawn over at all.
- Files: settings in `%APPDATA%\Ember\settings.json` and the update check's state in `%APPDATA%\Ember\update.json`, the window's WebView2 data in `%LOCALAPPDATA%\Ember`. Start with Windows adds a per-user startup entry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
- Processes: to find the program in front and any excluded programs that are running, Ember reads the names of running processes. It does not read their windows or contents.

Releases are built by GitHub Actions from this repository. To verify a download, compare its hash with `SHA256SUMS.txt`, or check the build attestation with the [GitHub CLI](https://cli.github.com):

```
gh attestation verify Ember.exe --repo Niels27/ember
```

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Uninstall

Turn off Start with Windows in the options, quit Ember from the tray menu and delete the exe. Delete `%APPDATA%\Ember` and `%LOCALAPPDATA%\Ember` to remove the settings too. The screen returns to normal as soon as Ember quits.

## Building

Requires Rust 1.85 or later.

```powershell
cargo test
cargo build --release
```

If linking fails with a path error, set `CARGO_TARGET_DIR` to a short folder such as `C:\ember-target`. The Windows linker fails on paths longer than 260 characters.

To release, tag the commit `vX.Y.Z` and push the tag; GitHub Actions builds and publishes it. Tag with `git tag -a vX.Y.Z -m important` for security or data-loss fixes: users then get a prompt instead of only the menu item.

`ui/index.html` is the whole interface. Opened in a normal browser it runs against a built-in mock engine, which is handy for design work (`?view=popup` shows the tray menu).

The icon is drawn in code in `src/icon.rs` for the exe, window and tray. `assets/ember.svg` has the same shapes.

## License

[MIT](LICENSE)
