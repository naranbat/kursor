import Clutter from 'gi://Clutter';
import Cairo from 'cairo';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Meta from 'gi://Meta';
import Pango from 'gi://Pango';
import PangoCairo from 'gi://PangoCairo';
import Shell from 'gi://Shell';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as LoginManager from 'resource:///org/gnome/shell/misc/loginManager.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

const VERSION = 1;
const PRIORITY = GLib.PRIORITY_DEFAULT;
const MAX_FRAME = 2 * 1024 * 1024;
const MODE_LABELS = {idle: 'Idle', grid: 'Grid', free: 'Free'};

export default class KursorExtension extends Extension {
    enable() {
        if (Meta.is_wayland_compositor && !Meta.is_wayland_compositor())
            return;

        this._enabled = true;
        this._buttons = new Set();
        this._keys = new Set();
        this._frame = null;
        this._capture = false;
        this._signals = [];
        this._status = null;
        this._sleeping = false;

        this._overlay = new St.DrawingArea({reactive: false, can_focus: false, visible: false});
        this._overlay.connect('repaint', area => this._draw(area));
        Main.layoutManager.uiGroup.add_child(this._overlay);

        this._indicator = new PanelMenu.Button(0, 'Kursor');
        this._indicatorLabel = new St.Label({text: 'Kursor', y_align: Clutter.ActorAlign.CENTER});
        this._indicator.add_child(this._indicatorLabel);
        this._hint = new PopupMenu.PopupMenuItem('Start Kursor to connect', {reactive: false});
        this._indicator.menu.addMenuItem(this._hint);
        this._toggle = this._indicator.menu.addAction('Disable Kursor', () => this._send({type: 'toggle'}));
        this._settings = this._indicator.menu.addAction('Open config', () => this._send({type: 'settings'}));
        this._indicator.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this._quit = this._indicator.menu.addAction('Quit Kursor', () => this._send({type: 'quit'}));
        Main.panel.addToStatusArea(this.uuid, this._indicator);
        this._updateStatus();

        const login = LoginManager.getLoginManager();
        this._watch(login, 'prepare-for-sleep', (_login, sleeping) => {
            this._sleeping = sleeping;
            this._desktopChanged();
        });
        this._watch(Main.sessionMode, 'updated', () => this._desktopChanged());
        if (Main.screenShield)
            this._watch(Main.screenShield, 'locked-changed', () => this._desktopChanged());
        this._watch(Main.layoutManager, 'monitors-changed', () => this._desktopChanged());

        const lifetime = new Gio.Cancellable();
        this._lifetime = lifetime;
        Promise.resolve(login.getCurrentSessionProxy()).then(session => {
            if (lifetime.is_cancelled() || !session)
                return;
            this._loginSession = session;
            this._watch(session, 'g-properties-changed', () => this._desktopChanged());
            this._desktopChanged();
        }).catch(() => this._updateStatus());

        const address = GLib.build_filenamev([GLib.get_user_runtime_dir(), 'kursor-wayland', 'gnome.sock']);
        this._address = Gio.UnixSocketAddress.new(address);
        this._retry = GLib.timeout_add(PRIORITY, 500, () => {
            this._connect();
            return GLib.SOURCE_CONTINUE;
        });
        this._connect();
    }

    disable() {
        if (!this._enabled)
            return;
        this._enabled = false;
        this._lifetime.cancel();
        if (this._retry) {
            GLib.Source.remove(this._retry);
            this._retry = 0;
        }
        this._disconnect();
        for (const [object, id] of this._signals) {
            if (!(object instanceof GObject.Object) || GObject.signal_handler_is_connected(object, id))
                object.disconnect(id);
        }
        this._signals = [];
        this._loginSession = null;
        this._overlay.destroy();
        this._overlay = null;
        this._indicator.destroy();
        this._indicator = null;
        this._indicatorLabel = null;
    }

    _watch(object, signal, callback) {
        this._signals.push([object, object.connect(signal, callback)]);
    }

    _blocked() {
        return !this._loginSession?.Active || this._sleeping ||
            Main.sessionMode.isLocked || Main.sessionMode.isGreeter || Boolean(Main.screenShield?.locked);
    }

    _connect() {
        if (!this._enabled || this._connectAttempt || this._io)
            return;
        const cancellable = new Gio.Cancellable();
        this._connectAttempt = cancellable;
        const client = new Gio.SocketClient();
        client.connect_async(this._address, cancellable, (_, result) => {
            let stream;
            try {
                stream = client.connect_finish(result);
                if (stream.get_socket().get_credentials().get_unix_user() !== Shell.util_get_uid())
                    throw new Error('Kursor socket belongs to a different user');
            } catch {
                if (stream)
                    this._close(stream);
                if (this._connectAttempt === cancellable)
                    this._connectAttempt = null;
                return;
            }
            if (this._connectAttempt !== cancellable || !this._enabled) {
                this._close(stream);
                return;
            }
            this._connectAttempt = null;
            const seat = Clutter.get_default_backend().get_default_seat();
            this._pointer = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
            this._keyboard = seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
            this._io = {
                stream,
                input: new Gio.DataInputStream({base_stream: stream.get_input_stream()}),
                output: stream.get_output_stream(),
                cancellable: new Gio.Cancellable(),
                queue: [],
                writing: false,
            };
            this._desktopChanged();
            this._read(this._io);
        });
    }

    _close(stream) {
        stream.close_async(PRIORITY, null, (self, result) => {
            try {
                self.close_finish(result);
            } catch {
                // The socket may already have been closed by the peer.
            }
        });
    }

    _disconnect() {
        this._connectAttempt?.cancel();
        this._connectAttempt = null;
        const io = this._io;
        this._io = null;
        this._status = null;
        this._reset();
        this._pointer = null;
        this._keyboard = null;
        if (io) {
            io.cancellable.cancel();
            this._close(io.stream);
        }
        this._updateStatus();
    }

    _read(io) {
        io.input.read_line_async(PRIORITY, io.cancellable, (input, result) => {
            let received;
            try {
                received = input.read_line_finish_utf8(result);
            } catch {
                if (this._io === io)
                    this._disconnect();
                return;
            }
            if (this._io !== io)
                return;
            const [line, size] = received ?? [];
            if (typeof line !== 'string' || size > MAX_FRAME) {
                this._disconnect();
                return;
            }
            try {
                this._command(JSON.parse(line));
                if (this._io === io)
                    this._read(io);
            } catch (error) {
                if (this._io === io) {
                    console.warn(`Kursor: Shell bridge command failed (${error.name ?? 'GIO error'})`);
                    this._disconnect();
                }
            }
        });
    }

    _send(event) {
        const io = this._io;
        if (!io)
            return;
        if (io.queue.length >= 64) {
            this._disconnect();
            return;
        }
        io.queue.push(new TextEncoder().encode(`${JSON.stringify(event)}\n`));
        this._write(io);
    }

    _write(io) {
        if (io.writing || io.queue.length === 0)
            return;
        io.writing = true;
        io.output.write_all_async(io.queue.shift(), PRIORITY, io.cancellable, (output, result) => {
            try {
                output.write_all_finish(result);
                if (this._io === io) {
                    io.writing = false;
                    this._write(io);
                }
            } catch {
                if (this._io === io)
                    this._disconnect();
            }
        });
    }

    _desktopChanged() {
        const locked = this._blocked();
        if (locked)
            this._reset();
        this._updateStatus();
        if (!this._io)
            return;
        const [x, y] = global.get_pointer();
        this._send({
            type: 'desktop',
            version: VERSION,
            locked,
            pointer: [Math.round(x), Math.round(y)],
            monitors: Main.layoutManager.monitors.map(monitor => ({
                id: `monitor-${monitor.index + 1}`,
                x: monitor.x,
                y: monitor.y,
                width: monitor.width,
                height: monitor.height,
            })),
        });
    }

    _updateStatus() {
        if (!this._indicator)
            return;
        const active = Boolean(this._status);
        const blocked = this._blocked();
        const state = !active ? 'Disconnected' :
            blocked ? 'Paused' :
                !this._status.enabled ? 'Disabled' :
                    this._status.warning ? 'Paused' : MODE_LABELS[this._status.mode];
        const title = state ? `Kursor · ${state}` : 'Kursor';
        this._indicatorLabel.text = title;
        this._indicator.accessible_name = title;
        this._hint.label.text = !active ? 'Start Kursor to connect' :
            blocked ? 'Paused: desktop session unavailable' :
                this._status.warning ?? (this._status.enabled ? 'Keyboard pointer control is on' : 'Kursor is disabled');
        this._toggle.label.text = this._status?.enabled ? 'Disable Kursor' : 'Enable Kursor';
        this._toggle.setSensitive(active && !blocked);
        this._settings.setSensitive(active && !blocked);
        this._quit.setSensitive(active && !blocked);
    }

    _command(message) {
        if (message.type === 'status') {
            this._status = message;
            this._updateStatus();
            return;
        }
        if (message.type === 'reset') {
            this._reset();
            this._updateStatus();
            return;
        }
        if (message.type === 'query_pointer') {
            const [x, y] = global.get_pointer();
            this._send({type: 'pointer', x: Math.round(x), y: Math.round(y)});
            return;
        }
        if (message.type === 'capture') {
            this._capture = message.active && !this._blocked();
            return;
        }
        if (!this._capture || this._blocked())
            return;

        const time = GLib.get_monotonic_time();
        switch (message.type) {
        case 'overlay':
            this._show(message.frame);
            break;
        case 'key':
            this._key(message.code, message.down, time);
            break;
        case 'move':
            if (message.relative)
                this._pointer.notify_relative_motion(time, message.x, message.y);
            else
                this._pointer.notify_absolute_motion(time, message.x, message.y);
            break;
        case 'button':
            this._button(message.button, message.down, time);
            break;
        case 'click':
            for (let i = 0; i < Math.min(message.count, 3); i++) {
                this._button(message.button, true, time);
                this._button(message.button, false, time);
            }
            break;
        case 'scroll':
            this._scroll(message.x, Clutter.ScrollDirection.LEFT, Clutter.ScrollDirection.RIGHT, time);
            this._scroll(message.y, Clutter.ScrollDirection.UP, Clutter.ScrollDirection.DOWN, time);
            break;
        }
    }

    _key(code, down, time) {
        if (!Number.isInteger(code) || code < 1 || code > 0x2ff || this._keys.has(code) === down)
            return;
        this._keyboard.notify_key(time, code, down ? Clutter.KeyState.PRESSED : Clutter.KeyState.RELEASED);
        if (down)
            this._keys.add(code);
        else
            this._keys.delete(code);
    }

    _button(button, down, time) {
        if (![1, 2, 3, 8, 9].includes(button) || this._buttons.has(button) === down)
            return;
        this._pointer.notify_button(time, button, down ? Clutter.ButtonState.PRESSED : Clutter.ButtonState.RELEASED);
        if (down)
            this._buttons.add(button);
        else
            this._buttons.delete(button);
    }

    _scroll(amount, negative, positive, time) {
        const direction = amount < 0 ? negative : positive;
        for (let i = 0; i < Math.min(Math.abs(amount), 512); i++)
            this._pointer.notify_discrete_scroll(time, direction, Clutter.ScrollSource.WHEEL);
    }

    _reset() {
        this._capture = false;
        if (this._status?.mode)
            this._status.mode = 'idle';
        this._show(null);
        const time = GLib.get_monotonic_time();
        for (const button of this._buttons)
            this._button(button, false, time);
        for (const key of this._keys)
            this._key(key, false, time);
    }

    _show(frame) {
        this._frame = frame;
        if (!frame) {
            this._overlay?.hide();
            return;
        }
        const [x, y, width, height] = frame.bounds;
        this._overlay.set_position(x, y);
        this._overlay.set_size(width, height);
        Main.layoutManager.uiGroup.set_child_above_sibling(this._overlay, null);
        this._overlay.show();
        this._overlay.queue_repaint();
    }

    _draw(area) {
        if (!this._frame)
            return;
        const frame = this._frame;
        const cr = area.get_context();
        const color = (rgb, alpha = 1) =>
            cr.setSourceRGBA((rgb >> 16 & 255) / 255, (rgb >> 8 & 255) / 255, (rgb & 255) / 255, alpha);

        try {
            color(frame.background, frame.opacity);
            cr.paint();
            const rectangle = bounds => cr.rectangle(...bounds);
            for (const [bounds, rgb] of frame.highlights) {
                cr.save();
                // Replace the background in the selected area, so highlight
                // opacity stays the same even when rectangles overlap.
                cr.setOperator(Cairo.Operator.SOURCE);
                color(rgb, frame.opacity);
                rectangle(bounds);
                cr.fill();
                cr.restore();
            }
            color(frame.accent);
            if (frame.lines === 'lines') {
                cr.setLineWidth(1);
                for (const [[x, y, w, h]] of frame.labels)
                    cr.rectangle(x + 0.5, y + 0.5, Math.max(0, w - 1), Math.max(0, h - 1));
                cr.stroke();
            } else if (frame.lines === 'dots') {
                for (const [[x, y]] of frame.labels)
                    cr.rectangle(x, y, 1, 1);
                cr.fill();
            }
            color(frame.foreground);
            const layout = PangoCairo.create_layout(cr);
            const font = Pango.FontDescription.from_string(frame.font);
            font.set_absolute_size(frame.font_size * Pango.SCALE);
            layout.set_font_description(font);
            for (const [[x, y, width, height], label] of frame.labels) {
                layout.set_text(label, -1);
                const [w, h] = layout.get_pixel_size();
                cr.moveTo(x + (width - w) / 2, y + (height - h) / 2);
                PangoCairo.show_layout(cr, layout);
            }
            const [x, y] = frame.cursor;
            color(frame.background);
            cr.arc(x, y, 7, 0, 2 * Math.PI);
            cr.fill();
            color(frame.cursor_color);
            cr.arc(x, y, 4.5, 0, 2 * Math.PI);
            cr.fill();
        } finally {
            cr.$dispose();
        }
    }
}
