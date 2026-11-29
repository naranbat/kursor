# Kursor tutorials

Learn two ways to control the pointer: **Grid** jumps to a spot on the screen; **Free mode** moves the pointer from where it is now. These exercises use the default bindings and work best in order.

1. [Start Kursor and make your first click](#1-start-kursor-and-make-your-first-click)
2. [Aim precisely and drag with the grid](#2-aim-precisely-and-drag-with-the-grid)
3. [Move, click, and scroll in free mode](#3-move-click-and-scroll-in-free-mode)
4. [Change a shortcut](#4-change-a-shortcut)

## 1. Start Kursor and make your first click

1. With stable Rust installed, open a terminal in the Kursor repository. Check the [platform setup](../README.md#run-from-source) before starting, especially if you're on GNOME Wayland or macOS. On GNOME Wayland, the setup ends by starting Kursor; if it's already running, skip this command.

   ```sh
   cargo run --release
   ```

2. Keep Kursor running. From a **second terminal** in the same directory, open the practice page:

   ```sh
   cargo run --release -- --test-target
   ```

   Bring **Kursor Test Target** to the front in your browser. If it doesn't open automatically, try the URL printed in the second terminal while the command is running.
3. Put the pointer on the display showing the practice page. Tap **Left Command** on macOS or **Left Shift** on Windows/Linux: press and release it by itself. On multiple displays, tap **Shift** while the grid is visible to cycle through them.
4. Pick a numbered button on the page. Read the two-letter grid label over the button and press those keys in order. For example, if the label says `HK`, press **H**, then **K**. A smaller grid with single-letter labels appears in that cell.
5. Press and release the single-letter key over the part of the button you want to hit. The grid closes, and the page reports **Button … received click 1.** If the wrong cell is highlighted before you click, press **Backspace** to go back one level. Press **Escape** to start over.

**Try a double-click:** Open the grid and pick a button again, then tap the final letter twice in quick succession. Look for `dblclick` in the **Event log**. The grid closes on the first click.

## 2. Aim precisely and drag with the grid

### Nudge a point or move without clicking

1. Open the grid and enter the two-letter label over a numbered button near its edge.
2. Press and **hold** the sub-grid letter. While holding it, use the **arrow keys** to move the marker into the button. Hold **Ctrl** with an arrow key for the smallest step.
3. Release the letter to click at the adjusted point. To back out before clicking, press **Backspace** while the letter is still held, then release it.

To move the pointer without clicking, open the grid, enter the two-letter label over **Hover here**, and tap **Left Option** on macOS or **Left Alt** on Windows/Linux. This moves the pointer to the **current marker**, so choose a cell whose center is inside the target. You can also use **Space** at any unpinned grid level to click the current marker.

### Drag from one grid point to another

| Action | macOS | Windows / Linux |
| --- | --- | --- |
| Start a drag | Hold **Left Command** | Hold **Left Alt** |
| Right-click instead of left-click | Hold **Right Command** | Hold **Right Shift** |

1. Open the grid and enter the two-letter label over **Drag source**.
2. Hold the drag modifier from the table, then press and release the sub-grid letter inside **Drag source**. The pointer moves to that spot and holds the left mouse button down. The full grid reappears.
3. Release the modifier. Choose the two-letter label and then the sub-grid letter inside **Drop here**. Kursor releases the mouse button and the target reads **Dropped**.

**Escape** releases the mouse button and closes the grid if you need to stop midway. To practice a right-click, hold the right-click modifier before pressing the final sub-grid letter over a numbered button. The practice page logs `contextmenu` while suppressing the browser menu.

## 3. Move, click, and scroll in free mode

1. With the grid closed, tap **Left Option** on macOS or **Left Ctrl** on Windows/Linux. No grid appears. On GNOME Wayland, the top bar shows **Free**.
2. Hold **I** (up), **J** (left), **K** (down), or **L** (right) to steer toward a numbered button. Hold **A** at the same time for slower movement, or any one of **S**, **D**, or **F** for faster movement. Tap **Space** to click once you're over the button.
3. Steer over the scrollable row list. Hold **M** to scroll up or **,** to scroll down. Hold **.** to scroll left or **/** to scroll right. Look for `wheel` entries in the practice page's **Event log**.
4. Steer to **Drag source**, hold **Space** while steering to **Drop here**, then release **Space**. The target reads **Dropped**.
5. Press **Escape** or tap the same free-mode shortcut to return to normal typing. Free mode also exits after 10 seconds of inactivity by default.

In free mode, **R** right-clicks, **E** middle-clicks, and **Q** and **W** send the mouse's Back and Forward buttons.

## 4. Change a shortcut

Change the grid shortcut to **Left Ctrl + F8** as a practice edit:

1. Open the grid and press **Tab**. The grid closes and **Kursor Settings** opens in your browser. You can also choose **Open config** from the Kursor menu, or run `cargo run --release -- --edit-config` from the repository.
2. In **Keybindings**, find **show overlay**, or type `show overlay` in **Find a setting**. Replace the field's value with `CtrlLeft+F8`. Kursor uses physical key positions; on a compact keyboard, you may need **Fn** to send **F8**.
3. Select **Apply changes**. Bring the practice page to the front, hold **Left Ctrl** and press **F8**. The grid opens without restarting Kursor. Press **Escape** to close it.
4. To restore the original shortcut, use **Reset** next to **show overlay**, then **Apply changes**. To keep both shortcuts instead, separate their values with a comma (for example, `ShiftLeft tap, CtrlLeft+F8` on Windows/Linux).

If you edit the YAML directly, use these commands from the repository to find and validate the default configuration:

```sh
cargo run --release -- --config-path
cargo run --release -- --check-config
```

If you started Kursor with `--config PATH`, pass that same option to the settings editor or validation command when launching it from the terminal.

## If a step doesn't work

- **The grid doesn't appear:** Tap the activation key by itself and release it promptly. If the Kursor menu shows **Enable Kursor**, select it. Check the [platform setup](../README.md#run-from-source) for permissions and desktop support.
- **Letters don't match your keyboard:** Use the physical QWERTY positions for the displayed labels, even if your keyboard layout produces different characters.
- **Alt-drag moves a window on X11:** Your window manager may also use that shortcut. In **Keybindings**, change **hold drag** or try the free-mode drag exercise.
- **The new shortcut doesn't work:** Check that the editor saved the change and is using the same config file as the running app. Reopen **Open config** from the Kursor menu to edit that file.

When you're done practicing, close the browser tab and stop the practice command with **Ctrl+C** in its terminal. To close Kursor itself, choose **Quit Kursor** from its menu, or press **Ctrl+C** in the terminal that launched it.
