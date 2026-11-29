use crate::{Result, reload::Reload, scene::Scene};
use kursor::{
    config::{Config, GridLines, Style},
    engine::{Button, Effect, Engine, KeyEvent, Mode, Outcome},
    geometry::{Monitor, Point, Rect},
    key::Key,
};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        randr::{self, ConnectionExt as _},
        render::{self, ConnectionExt as _},
        shape::{self, ConnectionExt as _},
        xinput, xkb,
        xproto::{self as x, ConnectionExt as _},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

type Conn = RustConnection;
const RELOAD_MS: u64 = 500;

pub fn run(path: &Path, config: Config) -> Result<()> {
    let mut desktop = Desktop::new(path, config)?;
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    let result = desktop.event_loop(&stop);
    let effects = desktop.engine.stop();
    let _ = desktop.effects(effects);
    result
}

struct Desktop {
    conn: Conn,
    root: x::Window,
    root_size: Rect,
    engine: Engine,
    overlay: Overlay,
    tray: Tray,
    release_guard: ReleaseGuard,
    watcher: Reload,
    clock: Instant,
    refresh_at: u64,
    keyboard_grabbed: bool,
    passive_keys: BTreeSet<Key>,
    unavailable_keys: BTreeSet<Key>,
    passive_trigger: Option<Key>,
    replayed: BTreeSet<Key>,
    quit: bool,
}

impl Desktop {
    fn new(path: &Path, config: Config) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)
            .map_err(|error| format!("could not connect to the X11 display: {error}"))?;
        let setup = &conn.setup().roots[screen];
        let root = setup.root;
        let version = xinput::xi_query_version(&conn, 2, 1)?.reply()?;
        if version.major_version < 2 || (version.major_version == 2 && version.minor_version < 1) {
            return Err("Kursor requires XInput 2.1 or later".into());
        }
        conn.xtest_get_version(2, 2)?.reply()?;
        conn.shape_query_version()?.reply()?;
        conn.randr_query_version(1, 5)?.reply()?;
        xkb::use_extension(&conn, 1, 0)?.reply()?;
        let repeat = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
        xkb::per_client_flags(
            &conn,
            u16::from(xkb::ID::USE_CORE_KBD),
            repeat,
            repeat,
            xkb::BoolCtrl::default(),
            xkb::BoolCtrl::default(),
            xkb::BoolCtrl::default(),
        )?
        .reply()?;
        let mask = xinput::XIEventMask::RAW_KEY_PRESS | xinput::XIEventMask::RAW_KEY_RELEASE;
        xinput::xi_select_events(
            &conn,
            root,
            &[xinput::EventMask {
                deviceid: u16::from(xinput::Device::ALL_MASTER),
                mask: vec![mask],
            }],
        )?
        .check()?;
        conn.randr_select_input(
            root,
            randr::NotifyMask::SCREEN_CHANGE
                | randr::NotifyMask::OUTPUT_CHANGE
                | randr::NotifyMask::CRTC_CHANGE,
        )?
        .check()?;
        let bounds = Rect {
            x: 0,
            y: 0,
            width: setup.width_in_pixels.into(),
            height: setup.height_in_pixels.into(),
        };
        let engine = Engine::new(
            config,
            monitors(&conn, root, bounds)?,
            pointer(&conn, root)?,
        );
        let overlay = Overlay::new(&conn, screen, &engine.config().style)?;
        let tray = Tray::new(&conn, screen)?;
        let mut desktop = Self {
            conn,
            root,
            root_size: bounds,
            engine,
            overlay,
            tray,
            release_guard: ReleaseGuard::new()?,
            watcher: Reload::new(path),
            clock: Instant::now(),
            refresh_at: 0,
            keyboard_grabbed: false,
            passive_keys: BTreeSet::new(),
            unavailable_keys: BTreeSet::new(),
            passive_trigger: None,
            replayed: BTreeSet::new(),
            quit: false,
        };
        desktop.update_passives()?;
        Ok(desktop)
    }

    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn event_loop(&mut self, stop: &AtomicBool) -> Result<()> {
        while !self.quit && !stop.load(Ordering::Relaxed) {
            while let Some(event) = self.conn.poll_for_event()? {
                self.event(event)?;
                if self.quit || stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
            }
            let now = self.now();
            if now >= self.refresh_at {
                self.refresh_at = now + RELOAD_MS;
                if let Some(config) = self.watcher.check() {
                    let effects = self.engine.reload(config);
                    self.unavailable_keys.clear();
                    self.effects(effects)?;
                    self.overlay
                        .load_font(&self.conn, &self.engine.config().style)?;
                }
                self.tray.dock(&self.conn)?;
            }
            if self.engine.next_deadline().is_some_and(|at| now >= at) {
                let effects = self.engine.tick(now);
                self.effects(effects)?;
            }
            self.sync_capture()?;
            self.conn.flush()?;
            // Replies checked above can have queued events on the connection.
            if let Some(event) = self.conn.poll_for_event()? {
                self.event(event)?;
                continue;
            }
            let deadline = self
                .engine
                .next_deadline()
                .unwrap_or(self.refresh_at)
                .min(self.refresh_at);
            let mut descriptor = libc::pollfd {
                fd: self.conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // The descriptor is borrowed from the live X connection.
            let status = unsafe {
                libc::poll(
                    &mut descriptor,
                    1,
                    deadline.saturating_sub(self.now()) as i32,
                )
            };
            if status < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error.into());
                }
            }
        }
        Ok(())
    }

    fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::XinputRawKeyPress(event) => self.raw(event.detail, true)?,
            Event::XinputRawKeyRelease(event) => self.raw(event.detail, false)?,
            Event::KeyPress(event) => self.grabbed(event, true)?,
            Event::KeyRelease(event) => self.grabbed(event, false)?,
            Event::Expose(event) if event.window == self.overlay.window => {
                self.overlay.present(&self.conn)?
            }
            Event::Expose(event) if event.window == self.tray.window => {
                self.tray.paint_icon(&self.conn, self.engine.enabled())?
            }
            Event::Expose(event) if event.window == self.tray.menu => {
                self.tray.paint_menu(&self.conn, self.engine.enabled())?
            }
            Event::ButtonPress(event) if self.tray.open || event.event == self.tray.window => {
                if let Some(action) = self.tray.click(&self.conn, event)? {
                    match action {
                        0 => {
                            let effects = self.engine.set_enabled(!self.engine.enabled());
                            self.effects(effects)?;
                            self.tray.paint_icon(&self.conn, self.engine.enabled())?;
                        }
                        1 => self.open_config()?,
                        2 => self.quit = true,
                        _ => {}
                    }
                }
            }
            Event::ReparentNotify(event)
                if event.window == self.tray.window && event.parent == self.root =>
            {
                self.tray.owner = NONE;
            }
            Event::RandrScreenChangeNotify(event) => {
                self.root_size.width = event.width.into();
                self.root_size.height = event.height.into();
                self.refresh_monitors()?;
            }
            Event::RandrNotify(_) => self.refresh_monitors()?,
            Event::SelectionClear(event) if event.selection == self.tray.instance => {
                self.quit = true
            }
            _ => {}
        }
        Ok(())
    }

    fn raw(&mut self, code: u32, down: bool) -> Result<()> {
        let Some(key) = u16::try_from(code).ok().and_then(to_key) else {
            return Ok(());
        };
        if self.keyboard_grabbed || self.passive_trigger.is_some() {
            return Ok(());
        }
        let replayed = !down && self.replayed.remove(&key);
        if (!replayed && self.passive_keys.contains(&key)) || self.unavailable_keys.contains(&key) {
            return Ok(());
        }
        let out = self.input(key, down)?;
        self.effects(out.effects)?;
        self.sync_capture()
    }

    fn grabbed(&mut self, event: x::KeyPressEvent, down: bool) -> Result<()> {
        let Some(key) = to_key(event.detail.into()) else {
            return Ok(());
        };
        let passive_start = !self.keyboard_grabbed && self.passive_trigger.is_none() && down;
        let out = self.input(key, down)?;
        if passive_start {
            if !out.consumed && self.engine.mode() == Mode::Idle {
                self.conn
                    .allow_events(x::Allow::REPLAY_KEYBOARD, event.time)?;
                self.replayed.insert(key);
            } else {
                self.conn
                    .allow_events(x::Allow::ASYNC_KEYBOARD, event.time)?;
                self.passive_trigger = Some(key);
            }
        } else if !out.consumed {
            self.forward(event, down)?;
        }
        if !down {
            self.replayed.remove(&key);
            if self.passive_trigger == Some(key) {
                self.passive_trigger = None;
            }
        }
        self.effects(out.effects)?;
        self.sync_capture()
    }

    fn input(&mut self, key: Key, down: bool) -> Result<Outcome> {
        if self.engine.may_open_overlay(key) {
            self.engine.set_pointer(pointer(&self.conn, self.root)?);
        }
        Ok(self.engine.key(KeyEvent {
            key,
            down,
            at_ms: self.now(),
        }))
    }

    fn forward(&self, mut event: x::KeyPressEvent, down: bool) -> Result<()> {
        let focus = self.conn.get_input_focus()?.reply()?.focus;
        if focus == NONE {
            return Ok(());
        }
        event.event = focus;
        event.child = NONE;
        let mask = if down {
            x::EventMask::KEY_PRESS
        } else {
            x::EventMask::KEY_RELEASE
        };
        self.conn
            .send_event(true, u32::from(x::InputFocus::POINTER_ROOT), mask, event)?;
        Ok(())
    }

    fn sync_capture(&mut self) -> Result<()> {
        let wants = self.engine.mode() != Mode::Idle || self.engine.has_swallowed_keys();
        if wants
            && !self.keyboard_grabbed
            && (self.engine.mode() != Mode::Idle || self.passive_trigger.is_none())
        {
            let grab = self
                .conn
                .grab_keyboard(
                    false,
                    self.root,
                    CURRENT_TIME,
                    x::GrabMode::ASYNC,
                    x::GrabMode::ASYNC,
                )?
                .reply()?;
            if grab.status != x::GrabStatus::SUCCESS {
                let effects = self.engine.stop();
                self.effects(effects)?;
                eprintln!("Kursor: X11 keyboard grab was denied ({:?})", grab.status);
            } else {
                self.keyboard_grabbed = true;
                self.passive_trigger = None;
            }
        }
        if !wants && self.keyboard_grabbed {
            self.conn.ungrab_keyboard(CURRENT_TIME)?;
            self.keyboard_grabbed = false;
        }
        self.update_passives()
    }

    fn update_passives(&mut self) -> Result<()> {
        let wanted = self.engine.idle_grab_keys();
        for &key in self.passive_keys.difference(&wanted) {
            if let Some(code) = keycode(key) {
                self.conn.ungrab_key(code, self.root, x::ModMask::ANY)?;
            }
        }
        let mut active = BTreeSet::new();
        self.unavailable_keys.retain(|key| wanted.contains(key));
        for &key in wanted
            .difference(&self.passive_keys)
            .filter(|key| !self.unavailable_keys.contains(key))
            .collect::<Vec<_>>()
        {
            if let Some(code) = keycode(key) {
                match self
                    .conn
                    .grab_key(
                        false,
                        self.root,
                        x::ModMask::ANY,
                        code,
                        x::GrabMode::ASYNC,
                        x::GrabMode::SYNC,
                    )?
                    .check()
                {
                    Ok(()) => {
                        active.insert(key);
                    }
                    Err(x11rb::errors::ReplyError::X11Error(_)) => {
                        eprintln!("Kursor: an X11 key grab conflicts with another application");
                        self.unavailable_keys.insert(key);
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        self.passive_keys.retain(|key| wanted.contains(key));
        self.passive_keys.extend(active);
        Ok(())
    }

    fn refresh_monitors(&mut self) -> Result<()> {
        let monitors = monitors(&self.conn, self.root, self.root_size)?;
        let effects = self.engine.set_monitors(monitors);
        self.effects(effects)
    }

    fn effects(&mut self, effects: Vec<Effect>) -> Result<()> {
        for effect in effects {
            match effect {
                Effect::Redraw => {
                    if let Some(view) = self.engine.overlay_view() {
                        let bounds = view.monitor.bounds;
                        self.overlay.draw(
                            &self.conn,
                            bounds,
                            Scene::new(view, &self.engine.config().style),
                        )?;
                    } else {
                        self.overlay.hide(&self.conn)?;
                    }
                }
                Effect::MoveTo(point) => self.motion(point, false)?,
                Effect::MoveBy { x, y } => self.motion(Point { x, y }, true)?,
                Effect::Button { button, down } => {
                    let button = x_button(button);
                    // Record newly held buttons before injecting. Only forget
                    // a release after the X server acknowledges it.
                    if down {
                        self.release_guard.update(button, true)?;
                    }
                    self.button(button, down)?;
                    if !down {
                        self.conn.flush()?;
                        self.conn.get_input_focus()?.reply()?;
                        self.release_guard.update(button, false)?;
                    }
                }
                Effect::Click { button, count, .. } => {
                    for _ in 0..count {
                        self.button(x_button(button), true)?;
                        self.button(x_button(button), false)?;
                    }
                }
                Effect::Scroll { x, y } => {
                    for (steps, negative, positive) in [(x, 6, 7), (y, 4, 5)] {
                        let button = if steps < 0 { negative } else { positive };
                        for _ in 0..steps.unsigned_abs() {
                            self.button(button, true)?;
                            self.button(button, false)?;
                        }
                    }
                }
                Effect::OpenConfig => self.open_config()?,
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    fn motion(&self, point: Point, relative: bool) -> Result<()> {
        self.conn.xtest_fake_input(
            x::MOTION_NOTIFY_EVENT,
            relative.into(),
            CURRENT_TIME,
            if relative { NONE } else { self.root },
            coord(point.x),
            coord(point.y),
            0,
        )?;
        Ok(())
    }

    fn button(&self, button: u8, down: bool) -> Result<()> {
        let event = if down {
            x::BUTTON_PRESS_EVENT
        } else {
            x::BUTTON_RELEASE_EVENT
        };
        self.conn
            .xtest_fake_input(event, button, CURRENT_TIME, NONE, 0, 0, 0)?;
        Ok(())
    }

    fn open_config(&mut self) -> Result<()> {
        if let Err(error) = crate::editor::launch(&self.watcher.path) {
            eprintln!("Kursor: could not open settings: {error}");
        }
        Ok(())
    }
}

struct ReleaseGuard {
    child: Child,
    input: Option<ChildStdin>,
}

impl ReleaseGuard {
    fn new() -> Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--x11-release-guard")
            .stdin(Stdio::piped())
            .spawn()?;
        let input = child.stdin.take();
        Ok(Self { child, input })
    }

    fn update(&mut self, button: u8, down: bool) -> io::Result<()> {
        if let Some(input) = &mut self.input {
            input.write_all(&[button | if down { 0x80 } else { 0 }])?;
        }
        Ok(())
    }
}

impl Drop for ReleaseGuard {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.wait();
    }
}

pub fn release_guard() -> Result<()> {
    let mut input = io::stdin().lock();
    let mut buttons = BTreeSet::new();
    loop {
        let mut message = [0];
        match input.read(&mut message) {
            Ok(0) => break,
            Ok(_) => {
                let button = message[0] & 0x7f;
                if !matches!(button, 1 | 2 | 3 | 8 | 9) {
                    continue;
                }
                if message[0] & 0x80 != 0 {
                    buttons.insert(button);
                } else {
                    buttons.remove(&button);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    if !buttons.is_empty() {
        let (conn, _) = x11rb::connect(None)?;
        for button in buttons {
            conn.xtest_fake_input(x::BUTTON_RELEASE_EVENT, button, CURRENT_TIME, NONE, 0, 0, 0)?
                .check()?;
        }
    }
    Ok(())
}

fn to_key(code: u16) -> Option<Key> {
    code.checked_sub(8).map(Key)
}
fn keycode(key: Key) -> Option<u8> {
    u8::try_from(key.0.checked_add(8)?).ok()
}

fn x_button(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

fn pointer(conn: &Conn, root: x::Window) -> Result<Point> {
    let result = conn.query_pointer(root)?.reply()?;
    Ok(Point {
        x: result.root_x.into(),
        y: result.root_y.into(),
    })
}

fn monitors(conn: &Conn, root: x::Window, bounds: Rect) -> Result<Vec<Monitor>> {
    if let Ok(result) = conn.randr_get_monitors(root, true)?.reply() {
        let mut monitors = Vec::new();
        for monitor in result
            .monitors
            .into_iter()
            .filter(|monitor| monitor.width > 0 && monitor.height > 0)
        {
            let name = conn.get_atom_name(monitor.name)?.reply()?.name;
            monitors.push(Monitor {
                id: String::from_utf8_lossy(&name).into_owned(),
                bounds: Rect {
                    x: monitor.x.into(),
                    y: monitor.y.into(),
                    width: monitor.width.into(),
                    height: monitor.height.into(),
                },
            });
        }
        if !monitors.is_empty() {
            return Ok(monitors);
        }
    }
    Ok(vec![Monitor {
        id: "screen".into(),
        bounds,
    }])
}

fn atom(conn: &Conn, name: &str) -> Result<x::Atom> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

fn coord(value: i32) -> i16 {
    value.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}
fn size(value: u32) -> u16 {
    value.clamp(1, u16::MAX.into()) as u16
}

fn x_rect(rect: Rect) -> x::Rectangle {
    x::Rectangle {
        x: coord(rect.x),
        y: coord(rect.y),
        width: size(rect.width),
        height: size(rect.height),
    }
}

struct Overlay {
    window: x::Window,
    gc: x::Gcontext,
    opacity: x::Atom,
    depth: u8,
    visual: x::Visualtype,
    alpha_mask: u32,
    font: x::Font,
    text_height: i16,
    text_width: i16,
    mapped: bool,
    bounds: Option<Rect>,
    buffer: Option<x::Pixmap>,
}

impl Overlay {
    fn new(conn: &Conn, screen: usize, style: &Style) -> Result<Self> {
        let alpha_visual = alpha_visual(conn, screen)?;
        let screen = &conn.setup().roots[screen];
        let root_visual = screen
            .allowed_depths
            .iter()
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.visual_id == screen.root_visual)
            .copied()
            .ok_or("no X11 root visual")?;
        let (depth, visual, alpha_mask) =
            alpha_visual.unwrap_or((screen.root_depth, root_visual, 0));
        let window = conn.generate_id()?;
        let mut attrs = x::CreateWindowAux::new()
            .override_redirect(1)
            .event_mask(x::EventMask::EXPOSURE)
            .background_pixel(0)
            .border_pixel(0);
        if alpha_mask != 0 {
            let colormap = conn.generate_id()?;
            conn.create_colormap(
                x::ColormapAlloc::NONE,
                colormap,
                screen.root,
                visual.visual_id,
            )?
            .check()?;
            attrs = attrs.colormap(colormap);
        }
        conn.create_window(
            depth,
            window,
            screen.root,
            0,
            0,
            1,
            1,
            0,
            x::WindowClass::INPUT_OUTPUT,
            visual.visual_id,
            &attrs,
        )?
        .check()?;
        conn.change_property8(
            x::PropMode::REPLACE,
            window,
            x::AtomEnum::WM_NAME,
            x::AtomEnum::STRING,
            b"Kursor overlay",
        )?;
        conn.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            x::ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )?
        .check()?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, window, &x::CreateGCAux::new().graphics_exposures(0))?
            .check()?;
        let mut result = Self {
            window,
            gc,
            opacity: atom(conn, "_NET_WM_WINDOW_OPACITY")?,
            depth,
            visual,
            alpha_mask,
            font: NONE,
            text_height: 0,
            text_width: 0,
            mapped: false,
            bounds: None,
            buffer: None,
        };
        result.load_font(conn, style)?;
        Ok(result)
    }

    fn load_font(&mut self, conn: &Conn, style: &Style) -> Result<()> {
        let font = conn.generate_id()?;
        let preferred = format!(
            "-*-{}-medium-r-normal-*-{}-*-*-*-*-*-iso8859-1",
            style.font, style.font_size
        );
        let alternative = format!(
            "-*-*-medium-r-normal-*-{}-*-*-*-m-*-iso8859-1",
            style.font_size
        );
        let mut opened = false;
        for name in [preferred.as_bytes(), alternative.as_bytes(), b"fixed"] {
            if conn.open_font(font, name)?.check().is_ok() {
                opened = true;
                break;
            }
        }
        if !opened {
            return Err("could not open an X11 label font".into());
        }
        let metrics = conn.query_font(font)?.reply()?;
        self.text_height = metrics.font_ascent - (metrics.font_ascent + metrics.font_descent) / 2;
        self.text_width = metrics.max_bounds.character_width;
        conn.change_gc(self.gc, &x::ChangeGCAux::new().font(font))?;
        if self.font != NONE {
            conn.close_font(self.font)?;
        }
        self.font = font;
        Ok(())
    }

    fn pixel(&self, rgb: u32, opacity: f64) -> u32 {
        let channel = |value: u32, mask: u32| {
            if mask == 0 {
                return 0;
            }
            ((((u64::from(value) * u64::from(mask >> mask.trailing_zeros()) + 127) / 255) as u32)
                << mask.trailing_zeros())
                & mask
        };
        let alpha = if self.alpha_mask == 0 { 1.0 } else { opacity };
        let premultiply = |value: u32| (f64::from(value) * alpha).round() as u32;
        channel(premultiply(rgb >> 16), self.visual.red_mask)
            | channel(premultiply((rgb >> 8) & 255), self.visual.green_mask)
            | channel(premultiply(rgb & 255), self.visual.blue_mask)
            | channel(premultiply(255), self.alpha_mask)
    }

    fn color(&self, conn: &Conn, rgb: u32) -> Result<()> {
        conn.change_gc(
            self.gc,
            &x::ChangeGCAux::new().foreground(self.pixel(rgb, 1.0)),
        )?;
        Ok(())
    }

    fn fill(
        &self,
        conn: &Conn,
        drawable: x::Drawable,
        rect: Rect,
        rgb: u32,
        opacity: f64,
    ) -> Result<()> {
        conn.change_gc(
            self.gc,
            &x::ChangeGCAux::new().foreground(self.pixel(rgb, opacity)),
        )?;
        conn.poly_fill_rectangle(drawable, self.gc, &[x_rect(rect)])?;
        Ok(())
    }

    fn draw(&mut self, conn: &Conn, bounds: Rect, scene: Scene) -> Result<()> {
        if self.bounds != Some(bounds) {
            conn.configure_window(
                self.window,
                &x::ConfigureWindowAux::new()
                    .x(bounds.x)
                    .y(bounds.y)
                    .width(bounds.width)
                    .height(bounds.height)
                    .stack_mode(x::StackMode::ABOVE),
            )?;
            if self
                .bounds
                .is_none_or(|old| old.width != bounds.width || old.height != bounds.height)
            {
                if let Some(buffer) = self.buffer.take() {
                    conn.free_pixmap(buffer)?;
                }
                let pixmap = conn.generate_id()?;
                conn.create_pixmap(
                    self.depth,
                    pixmap,
                    self.window,
                    size(bounds.width),
                    size(bounds.height),
                )?
                .check()?;
                self.buffer = Some(pixmap);
            }
            self.bounds = Some(bounds);
        }
        if self.alpha_mask == 0 {
            conn.change_property32(
                x::PropMode::REPLACE,
                self.window,
                self.opacity,
                x::AtomEnum::CARDINAL,
                &[(f64::from(u32::MAX) * scene.opacity).round() as u32],
            )?;
        }
        let buffer = self.buffer.expect("overlay has a back buffer");
        self.fill(conn, buffer, scene.bounds, scene.background, scene.opacity)?;
        for (rect, color) in scene.highlights {
            self.fill(conn, buffer, rect, color, scene.opacity)?;
        }
        self.color(conn, scene.accent)?;
        match scene.lines {
            GridLines::Lines => {
                let rectangles: Vec<_> = scene
                    .labels
                    .iter()
                    .map(|label| {
                        let mut bounds = x_rect(label.bounds);
                        bounds.width = bounds.width.saturating_sub(1);
                        bounds.height = bounds.height.saturating_sub(1);
                        bounds
                    })
                    .collect();
                conn.poly_rectangle(buffer, self.gc, &rectangles)?;
            }
            GridLines::Dots => {
                let dots: Vec<_> = scene
                    .labels
                    .iter()
                    .map(|label| x::Point {
                        x: coord(label.bounds.x),
                        y: coord(label.bounds.y),
                    })
                    .collect();
                conn.poly_point(x::CoordMode::ORIGIN, buffer, self.gc, &dots)?;
            }
            GridLines::None => {}
        }
        self.color(conn, scene.foreground)?;
        for label in scene.labels {
            let center = label.bounds.center();
            let text = label.text.as_bytes();
            let mut item = vec![text.len() as u8, 0];
            item.extend_from_slice(text);
            conn.poly_text8(
                buffer,
                self.gc,
                coord(center.x - i32::from(self.text_width) * text.len() as i32 / 2),
                coord(center.y + i32::from(self.text_height)),
                &item,
            )?;
        }
        let dot = x::Arc {
            x: coord(scene.cursor.x - 4),
            y: coord(scene.cursor.y - 4),
            width: 9,
            height: 9,
            angle1: 0,
            angle2: 360 * 64,
        };
        self.color(conn, scene.background)?;
        conn.poly_fill_arc(
            buffer,
            self.gc,
            &[x::Arc {
                x: dot.x.saturating_sub(2),
                y: dot.y.saturating_sub(2),
                width: 13,
                height: 13,
                ..dot
            }],
        )?;
        self.color(conn, scene.cursor_color)?;
        conn.poly_fill_arc(buffer, self.gc, &[dot])?;
        if !self.mapped {
            conn.configure_window(
                self.window,
                &x::ConfigureWindowAux::new().stack_mode(x::StackMode::ABOVE),
            )?;
            conn.map_window(self.window)?;
            self.mapped = true;
        }
        self.present(conn)
    }

    fn present(&self, conn: &Conn) -> Result<()> {
        if let (true, Some(buffer), Some(bounds)) = (self.mapped, self.buffer, self.bounds) {
            conn.copy_area(
                buffer,
                self.window,
                self.gc,
                0,
                0,
                0,
                0,
                size(bounds.width),
                size(bounds.height),
            )?;
        }
        Ok(())
    }

    fn hide(&mut self, conn: &Conn) -> Result<()> {
        if self.mapped {
            conn.unmap_window(self.window)?;
            self.mapped = false;
        }
        Ok(())
    }
}

fn alpha_visual(conn: &Conn, screen: usize) -> Result<Option<(u8, x::Visualtype, u32)>> {
    let selection = atom(conn, &format!("_NET_WM_CM_S{screen}"))?;
    if conn.get_selection_owner(selection)?.reply()?.owner == NONE {
        return Ok(None);
    }
    let formats = conn.render_query_pict_formats()?.reply()?;
    let Some(formats_screen) = formats.screens.get(screen) else {
        return Ok(None);
    };
    for depth in formats_screen
        .depths
        .iter()
        .filter(|depth| depth.depth == 32)
    {
        for visual in &depth.visuals {
            let Some(format) = formats.formats.iter().find(|format| {
                format.id == visual.format
                    && format.type_ == render::PictType::DIRECT
                    && format.direct.alpha_mask != 0
            }) else {
                continue;
            };
            if let Some(native) = conn.setup().roots[screen]
                .allowed_depths
                .iter()
                .flat_map(|depth| &depth.visuals)
                .find(|native| native.visual_id == visual.visual)
            {
                let alpha = u32::from(format.direct.alpha_mask) << format.direct.alpha_shift;
                return Ok(Some((depth.depth, *native, alpha)));
            }
        }
    }
    Ok(None)
}

const MENU_WIDTH: i16 = 166;
const MENU_ROW: i16 = 27;

struct Tray {
    window: x::Window,
    menu: x::Window,
    root: x::Window,
    selection: x::Atom,
    instance: x::Atom,
    opcode: x::Atom,
    owner: x::Window,
    gc: x::Gcontext,
    open: bool,
}

impl Tray {
    fn new(conn: &Conn, screen: usize) -> Result<Self> {
        let root = conn.setup().roots[screen].root;
        let selection = atom(conn, &format!("_NET_SYSTEM_TRAY_S{screen}"))?;
        let instance = atom(conn, &format!("_KURSOR_INSTANCE_S{screen}"))?;
        if conn.get_selection_owner(instance)?.reply()?.owner != NONE {
            return Err("Kursor is already running on this display".into());
        }
        let window = conn.generate_id()?;
        let events =
            x::EventMask::EXPOSURE | x::EventMask::BUTTON_PRESS | x::EventMask::STRUCTURE_NOTIFY;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            24,
            24,
            0,
            x::WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &x::CreateWindowAux::new()
                .background_pixel(0x172132)
                .event_mask(events),
        )?
        .check()?;
        let xembed = atom(conn, "_XEMBED_INFO")?;
        conn.change_property32(x::PropMode::REPLACE, window, xembed, xembed, &[0, 1])?;
        conn.change_property8(
            x::PropMode::REPLACE,
            window,
            x::AtomEnum::WM_NAME,
            x::AtomEnum::STRING,
            b"Kursor",
        )?;
        conn.set_selection_owner(window, instance, CURRENT_TIME)?
            .check()?;
        let menu = conn.generate_id()?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            menu,
            root,
            0,
            0,
            MENU_WIDTH as u16,
            (MENU_ROW * 3) as u16,
            1,
            x::WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &x::CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(0x172132)
                .border_pixel(0x4e6c95)
                .event_mask(events),
        )?
        .check()?;
        let gc = conn.generate_id()?;
        let font = conn.generate_id()?;
        conn.open_font(font, b"fixed")?.check()?;
        conn.create_gc(
            gc,
            window,
            &x::CreateGCAux::new()
                .foreground(0xffffff)
                .background(0x172132)
                .font(font),
        )?
        .check()?;
        Ok(Self {
            window,
            menu,
            root,
            selection,
            instance,
            opcode: atom(conn, "_NET_SYSTEM_TRAY_OPCODE")?,
            owner: NONE,
            gc,
            open: false,
        })
    }

    fn dock(&mut self, conn: &Conn) -> Result<()> {
        let owner = conn.get_selection_owner(self.selection)?.reply()?.owner;
        if self.owner != owner && owner != NONE {
            let event = x::ClientMessageEvent::new(
                32,
                owner,
                self.opcode,
                [CURRENT_TIME, 0, self.window, 0, 0],
            );
            conn.send_event(false, owner, x::EventMask::NO_EVENT, event)?;
        }
        self.owner = owner;
        Ok(())
    }

    fn paint_icon(&self, conn: &Conn, enabled: bool) -> Result<()> {
        conn.clear_area(false, self.window, 0, 0, 0, 0)?;
        conn.change_gc(
            self.gc,
            &x::ChangeGCAux::new().foreground(if enabled { 0x84e1ad } else { 0x939daa }),
        )?;
        conn.poly_segment(
            self.window,
            self.gc,
            &[
                x::Segment {
                    x1: 6,
                    y1: 5,
                    x2: 6,
                    y2: 19,
                },
                x::Segment {
                    x1: 7,
                    y1: 12,
                    x2: 17,
                    y2: 5,
                },
                x::Segment {
                    x1: 7,
                    y1: 12,
                    x2: 17,
                    y2: 19,
                },
            ],
        )?;
        Ok(())
    }

    fn paint_menu(&self, conn: &Conn, enabled: bool) -> Result<()> {
        conn.change_gc(self.gc, &x::ChangeGCAux::new().foreground(0xffffff))?;
        let toggle: &[u8] = if enabled {
            b"Disable Kursor"
        } else {
            b"Enable Kursor"
        };
        for (i, label) in [toggle, b"Open config", b"Quit Kursor"]
            .into_iter()
            .enumerate()
        {
            conn.image_text8(self.menu, self.gc, 12, 18 + i as i16 * MENU_ROW, label)?;
        }
        Ok(())
    }

    fn click(&mut self, conn: &Conn, event: x::ButtonPressEvent) -> Result<Option<i16>> {
        if self.open {
            self.open = false;
            conn.ungrab_pointer(CURRENT_TIME)?;
            conn.unmap_window(self.menu)?;
            return Ok((event.event == self.menu
                && (0..MENU_WIDTH).contains(&event.event_x)
                && (0..MENU_ROW * 3).contains(&event.event_y))
            .then_some(event.event_y / MENU_ROW));
        }
        let screen = conn.get_geometry(self.root)?.reply()?;
        let x = i32::from(event.root_x)
            .min(i32::from(screen.width) - i32::from(MENU_WIDTH) - 2)
            .max(0);
        let y = i32::from(event.root_y)
            .min(i32::from(screen.height) - i32::from(MENU_ROW) * 3 - 2)
            .max(0);
        conn.configure_window(
            self.menu,
            &x::ConfigureWindowAux::new()
                .x(x)
                .y(y)
                .stack_mode(x::StackMode::ABOVE),
        )?;
        conn.map_window(self.menu)?;
        let reply = conn
            .grab_pointer(
                false,
                self.menu,
                x::EventMask::BUTTON_PRESS,
                x::GrabMode::ASYNC,
                x::GrabMode::ASYNC,
                NONE,
                NONE,
                CURRENT_TIME,
            )?
            .reply()?;
        self.open = reply.status == x::GrabStatus::SUCCESS;
        if !self.open {
            conn.unmap_window(self.menu)?;
        }
        Ok(None)
    }
}
