# Kursor

Kursor is a background desktop app for keyboard-driven pointer control. Use a geometric grid to land on a target in three keys, or toggle free mode to move, click, drag and scroll without an overlay.

New to Kursor? Follow the [step-by-step tutorials](docs/tutorials.md) for your first click, precise targeting, dragging, scrolling, and changing a shortcut.

## Install

Download the archive for your platform from the [latest release](https://github.com/naranbat/kursor/releases/latest):

| Platform | Asset |
| --- | --- |
| Linux (x86_64) | `kursor-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| macOS (Apple silicon) | `kursor-<version>-aarch64-apple-darwin.tar.gz` |
| macOS (Intel) | `kursor-<version>-x86_64-apple-darwin.tar.gz` |
| Windows (x86_64) | `kursor-<version>-x86_64-pc-windows-msvc.zip` |

**Linux and macOS:** Extract the archive and put the binary in a directory on your `PATH`:

```sh
tar -xzf kursor-<version>-<target>.tar.gz
install -m 755 kursor ~/.local/bin/kursor
kursor
```

Release binaries are not signed or notarized. On macOS, clear the download quarantine flag before the first run:

```sh
xattr -d com.apple.quarantine ~/.local/bin/kursor
```

**Windows:** Extract `kursor.exe` to a permanent folder, such as `%LOCALAPPDATA%\Programs\Kursor`, and run it. If SmartScreen warns about an unrecognized app, choose **More info → Run anyway**.

Install the binary in its permanent location before you run `kursor --start-at-login on`, because the login entry records the current executable path. To update, replace the binary with the new release. To uninstall, run `kursor --start-at-login off`, then delete the binary.

## Run from source

With the current stable Rust toolchain:

```sh
cargo run --release
```

In the commands below, use `cargo run --release --` in place of `kursor` when you run from a checkout.

## Platform notes

- **Linux:** Kursor supports X11 and GNOME Wayland. X11 needs XInput 2.1, XTest and Shape; a compositor enables translucency, and an XEmbed-compatible tray can show the Kursor menu. On GNOME Wayland, complete the setup below.
- **Windows:** Run in your normal desktop session. Windows can block input into elevated apps unless Kursor has the same elevation.
- **macOS:** Open **System Settings → Privacy & Security** and allow Kursor in **Accessibility** and **Input Monitoring**, then relaunch. If you run an unbundled binary from a terminal, macOS may attribute permissions to that terminal. The menu-bar icon shows a lock while macOS Secure Input is active.

### GNOME Wayland setup

Install the per-user Shell extension and the udev rule. The rule file `70-kursor-keyboard.rules` is in the Linux release archive, or at `wayland/70-kursor-keyboard.rules` in a checkout:

```sh
kursor --install-wayland-extension
sudo install -m 644 70-kursor-keyboard.rules /etc/udev/rules.d/70-kursor-keyboard.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=input --sysname-match='event*' --action=change
```

Log out and back in so GNOME discovers the extension, then run:

```sh
gnome-extensions enable kursor@kursor.local
kursor
```

If the Kursor item doesn't appear in the top bar, check that user extensions are enabled in GNOME Extensions. `gnome-extensions info kursor@kursor.local` shows its state.

The rule grants the active local seat user raw access to physical keyboard devices. Kursor temporarily grabs those devices while enabled and forwards unused keys through GNOME's virtual keyboard, without storing them. The extension handles pointer injection and the click-through overlay in GNOME's logical monitor coordinates. Kursor releases its grabs when disabled or when the desktop locks, suspends, or disconnects. `/dev/uinput`, membership in the `input` group, and running Kursor as root are unnecessary. A device-level remapper that already grabs a physical keyboard can conflict; Kursor excludes virtual keyboards to avoid capturing its own forwarded input. Keyboards that share a device node with a mouse or touchpad, as many wireless receivers do, are skipped; Kursor lists them at startup.

#### Security trade-offs on GNOME Wayland

Wayland normally stops apps from reading other apps' keystrokes or sending input to them. This setup relaxes both protections for your user account. Install it only on a machine where you trust every program you run.

- **Any program you run can read every key you type.** The udev rule gives all of your processes raw read access to physical keyboards, not just Kursor. That includes passwords typed into `sudo`, polkit prompts and the lock screen. The access stays in place while Kursor is stopped and after you uninstall it, until you remove the rule.
- **Any program you run can type and click in other apps.** While Kursor is not running, a program running as your user can listen on Kursor's socket in `$XDG_RUNTIME_DIR/kursor-wayland/`. The extension then connects to that program and carries out the key presses, pointer moves and clicks it sends. The extension checks only that the socket belongs to your user. It ignores these commands while the screen is locked. Disable the extension when you are not using Kursor.

Flatpak apps can't reach either one with their default permissions. Neither restriction applies on X11, where any app can already read and send input.

To remove both, disable and delete the extension, then delete the rule:

```sh
gnome-extensions disable kursor@kursor.local
rm -r ~/.local/share/gnome-shell/extensions/kursor@kursor.local
sudo rm /etc/udev/rules.d/70-kursor-keyboard.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=input --sysname-match='event*' --action=change
```

Log out and back in to finish removing the extension.

Wayland support is GNOME-specific; KDE Plasma and wlroots compositors are not supported. The extension declares GNOME Shell 46–50 compatibility and was exercised on GNOME Shell 50. Custom grid mappings on GNOME use `monitor-1`, `monitor-2`, and so on, in Shell monitor order.

## Controls

On GNOME Wayland, the top-bar label shows Kursor's current mode: **Idle**, **Grid**, or **Free**.

| | macOS | Windows / Linux |
| --- | --- | --- |
| Show grid | Tap Left Command | Tap Left Shift |
| Toggle free mode | Tap Left Option | Tap Left Ctrl |
| Right click in grid | Hold Right Command | Hold Right Shift |
| Start a grid drag | Hold Left Command | Hold Left Alt |
| Move to the current grid marker | Tap Left Option | Tap Left Alt |

- **Grid:** Type the two letters shown in a cell, then its sub-grid letter, or press **Space** for the current marker. Hold a sub-grid letter and use the **arrow keys** to adjust the point before releasing it. Hold **Ctrl** for one-coordinate-unit nudges. **Backspace** goes back one level, **Shift** tap cycles monitors, and **Escape** closes the grid or releases a drag.
- **Clicks and dragging:** Quickly repeat the final key for a double or triple click. To drop an item, choose another point with the drag modifier released. Rebind the middle, back and forward hold commands to use those buttons from the grid. On X11 the window manager can still interpret the physical state of an action modifier, such as an Alt+drag shortcut; rebind it if the two conflict.
- **Free mode:** Use **I J K L** to move and **Space R E Q W** for left, right, middle, back and forward buttons. Hold a button key while moving to drag. **M , . /** scroll up, down, left and right. **S D F** increase speed and **A** slows it. Escape or the toggle exits.

## Settings

Press **Tab** in the grid, use **Open config** from the tray, or run `kursor --edit-config`. The settings editor uses the default browser and serves its files on a private loopback address. It works offline. Search across settings, reset individual fields, export or import a section preset, or edit and import the entire file from the **YAML** tab. Applying field edits preserves existing YAML comments and field order. Kursor reloads saved changes automatically.

`kursor --config-path` prints the active file location. Pass `--config PATH` to use another file and `--check-config` to validate it. An invalid configuration uses defaults and reports the invalid field. Key names describe physical QWERTY positions: use e.g. `CtrlLeft+F8`, `ShiftLeft double tap`, or `F8, F9`; use `Comma` for the comma key and `""` to unbind a command. Global button bindings are disabled until configured.

If a remapper such as Karabiner, AutoHotkey, BetterTouchTool, or QMK changes an activation key, bind Kursor to the key event the remapper emits. Assign different shortcuts if both apps grab the same key, or lower `behavior.tap_threshold_ms` if fast typing triggers the overlay.

Use `kursor --start-at-login on` to register your current executable and config file for login. Install the executable in a permanent location first. Use `kursor --start-at-login off` to remove the entry. Neither release binaries nor source builds come with a signed installer or notarized bundle.

## Verification

```sh
cargo test
cargo test --test x11_desktop -- --ignored  # requires Xvfb
```

`kursor --test-target` opens a numbered button grid, drag source and drop target, two-axis scrolling area, hover target, and text/password fields. The browser shows pointer events and the command prints a session URL; `GET <session-url>log` returns the recent records as JSON. The target logs no typed text and keeps pointer events in memory only.

The Xvfb test exercises native X11 input and verifies focus, pixel coordinates, click sequences, modifier pass-through, drag recovery after process death, free mode, and global button chords. Run manual acceptance on native Windows and macOS, including mixed-DPI displays and secure/elevated windows, before releasing. Latency, memory targets and visual golden comparisons still need release qualification.
