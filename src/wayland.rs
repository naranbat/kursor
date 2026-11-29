mod bridge;
mod keyboard;

use crate::{Result, reload::Reload, scene::Scene};
use bridge::{Bridge, Command, Event, Frame, Listener, Status, descriptor, poll};
use keyboard::{Keyboard, Keys};
use kursor::{
    config::Config,
    engine::{Button, Command as EngineCommand, Effect, Engine, KeyEvent, Mode},
    geometry::Point,
    key::Key,
};
use std::{
    env, fs,
    io::{self, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const UUID: &str = "kursor@kursor.local";
const REFRESH_MS: u64 = 400;
const SETUP_TIMEOUT: Duration = Duration::from_secs(5);

pub fn is_session() -> bool {
    match env::var("XDG_SESSION_TYPE").as_deref() {
        Ok("x11") => false,
        Ok("wayland") => true,
        _ => env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty()),
    }
}

pub fn install_extension() -> Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        return Err("install the GNOME extension as your desktop user, without sudo".into());
    }
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or("HOME is not set")?;
    let extension = data.join("gnome-shell/extensions").join(UUID);
    fs::create_dir_all(&extension)?;
    for (name, contents) in [
        (
            "metadata.json",
            include_str!("../wayland/gnome-shell/metadata.json"),
        ),
        (
            "extension.js",
            include_str!("../wayland/gnome-shell/extension.js"),
        ),
    ] {
        let destination = extension.join(name);
        if fs::read_to_string(&destination).as_deref().ok() == Some(contents) {
            continue;
        }
        let mut file = tempfile::NamedTempFile::new_in(&extension)?;
        file.write_all(contents.as_bytes())?;
        file.persist(destination)?;
    }
    println!("Installed {}", extension.display());
    println!("Log out and back in, then run: gnome-extensions enable {UUID}");
    Ok(())
}

pub fn run(path: &Path, config: Config) -> Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        return Err("run Kursor as your Wayland desktop user, without sudo".into());
    }
    if let Ok(desktop) = env::var("XDG_CURRENT_DESKTOP")
        && !desktop.is_empty()
        && !desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("gnome"))
    {
        return Err(
            format!("Wayland support currently requires GNOME Shell; detected {desktop}").into(),
        );
    }
    if let Some(path) = keyboard::devices()?.into_iter().find(|path| {
        fs::File::open(path).is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
    }) {
        return Err(format!("cannot read {}: install wayland/70-kursor-keyboard.rules (see README.md), then log in again", path.display()).into());
    }
    if let Ok(skipped) = keyboard::skipped() {
        for path in skipped {
            eprintln!(
                "Kursor: ignoring {}: it is a combined keyboard and pointing device; use another keyboard for Kursor shortcuts",
                path.display()
            );
        }
    }
    let listener = Listener::open()?;
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
    let mut desktop = Desktop {
        engine: Engine::new(config, Vec::new(), Point::default()),
        watcher: Reload::new(path),
        clock: Instant::now(),
        keyboards: Vec::new(),
        keys: Keys::default(),
        enabled: true,
        locked: true,
        capturing: false,
        quit: false,
        warning: None,
    };
    let mut connected = false;
    while !desktop.quit && !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let mut shell = loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if let Some(shell) = listener.accept()? {
                break shell;
            }
            if !connected && start.elapsed() > SETUP_TIMEOUT {
                return Err(format!("GNOME Shell extension is not connected. Run `kursor --install-wayland-extension`, log out and back in, then run `gnome-extensions enable {UUID}`. See README.md for keyboard permissions.").into());
            }
            poll(
                &mut [descriptor(listener.socket.as_raw_fd(), libc::POLLIN)],
                Duration::from_millis(250),
            )?;
        };
        let result = desktop.run(&mut shell, &stop);
        desktop.reset();
        let _ = shell.send(&[Command::Reset]);
        match result {
            Ok(()) => break,
            Err(SessionEnd::Disconnected) => {
                connected = true;
                desktop.locked = true;
            }
            Err(SessionEnd::Input(error)) => return Err(error),
        }
    }
    Ok(())
}

enum SessionEnd {
    Disconnected,
    Input(Box<dyn std::error::Error>),
}

struct Desktop {
    engine: Engine,
    watcher: Reload,
    clock: Instant,
    keyboards: Vec<Keyboard>,
    keys: Keys,
    enabled: bool,
    locked: bool,
    capturing: bool,
    quit: bool,
    warning: Option<String>,
}

impl Desktop {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn run(
        &mut self,
        shell: &mut Bridge,
        stop: &AtomicBool,
    ) -> std::result::Result<(), SessionEnd> {
        let mut ready = false;
        let mut refresh_at = 0;
        let accepted = Instant::now();
        while !self.quit && !stop.load(Ordering::Relaxed) {
            let events = shell.recv().map_err(|_| SessionEnd::Disconnected)?;
            for event in events {
                if !ready {
                    if !matches!(event, Event::Desktop { .. }) {
                        return Err(SessionEnd::Disconnected);
                    }
                    ready = true;
                }
                self.shell_event(event, shell)?;
                if self.quit {
                    return Ok(());
                }
            }
            if !ready && accepted.elapsed() > SETUP_TIMEOUT {
                return Err(SessionEnd::Input(
                    "GNOME Shell did not initialize the Kursor connection".into(),
                ));
            }
            let now = self.now();
            if now >= refresh_at {
                refresh_at = now + REFRESH_MS;
                if ready {
                    // A live socket alone does not prove the compositor is
                    // servicing the forwarded keyboard. Release grabs when
                    // the Shell main loop stops responding.
                    let (point, pending) = shell.pointer().map_err(|_| SessionEnd::Disconnected)?;
                    if self.engine.mode() == Mode::Idle {
                        self.engine.set_pointer(point);
                    }
                    for event in pending {
                        self.shell_event(event, shell)?;
                    }
                    if self.quit {
                        return Ok(());
                    }
                    self.refresh(shell)?;
                }
            }
            if self
                .engine
                .next_deadline()
                .is_some_and(|deadline| now >= deadline)
            {
                let effects = self.engine.tick(now);
                self.apply(shell, effects, None)?;
            }
            if ready {
                self.status(shell)?;
            }

            let mut fds = vec![descriptor(shell.socket.as_raw_fd(), libc::POLLIN)];
            fds.extend(
                self.keyboards
                    .iter()
                    .map(|keyboard| descriptor(keyboard.fd(), libc::POLLIN)),
            );
            let deadline = self
                .engine
                .next_deadline()
                .unwrap_or(refresh_at)
                .min(refresh_at);
            poll(
                &mut fds,
                Duration::from_millis(deadline.saturating_sub(self.now())),
            )
            .map_err(|error| SessionEnd::Input(error.into()))?;
            // Process lock, disable and disconnect messages before hardware input.
            if fds[0].revents != 0 {
                continue;
            }
            if fds[1..]
                .iter()
                .any(|fd| fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0)
            {
                self.reset();
                Self::send(shell, &[Command::Reset])?;
                refresh_at = 0;
                continue;
            }
            for (index, fd) in fds[1..].iter().enumerate() {
                if index >= self.keyboards.len() || self.quit || self.locked || !self.enabled {
                    break;
                }
                if fd.revents & libc::POLLIN == 0 {
                    continue;
                }
                let events = match self.keyboards[index].events() {
                    Ok(events) => events,
                    Err(error) => {
                        self.reset();
                        Self::send(shell, &[Command::Reset])?;
                        self.warn(shell, Some(error.to_string()))?;
                        refresh_at = 0;
                        break;
                    }
                };
                for (key, value) in events {
                    if index >= self.keyboards.len() || self.quit || self.locked || !self.enabled {
                        break;
                    }
                    let keyboard = &mut self.keyboards[index];
                    if let Some(down) = self.keys.event(&mut keyboard.pressed, key, value) {
                        self.key(shell, key, value, down)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn shell_event(
        &mut self,
        event: Event,
        shell: &mut Bridge,
    ) -> std::result::Result<(), SessionEnd> {
        match event {
            Event::Desktop {
                version,
                locked,
                pointer,
                monitors,
            } => {
                if version != bridge::VERSION {
                    return Err(SessionEnd::Input("GNOME Wayland extension protocol mismatch; reinstall the extension and log in again".into()));
                }
                if locked && !self.locked {
                    self.reset();
                    Self::send(shell, &[Command::Reset])?;
                }
                let resume = self.locked && !locked;
                self.locked = locked;
                self.engine.set_pointer(Point {
                    x: pointer[0],
                    y: pointer[1],
                });
                let effects = self.engine.set_monitors(
                    monitors
                        .into_iter()
                        .filter_map(|monitor| monitor.into_monitor())
                        .collect(),
                );
                self.apply(shell, effects, None)?;
                if resume {
                    self.refresh(shell)?;
                }
                self.status(shell)?;
            }
            Event::Toggle => {
                self.enabled = !self.enabled;
                if !self.enabled {
                    self.reset();
                    self.warning = None;
                    Self::send(shell, &[Command::Reset])?;
                } else {
                    self.refresh(shell)?;
                }
                self.status(shell)?;
            }
            Event::Settings => self.open_settings(),
            Event::Quit => self.quit = true,
            Event::Pointer { .. } => {}
        }
        Ok(())
    }

    fn refresh(&mut self, shell: &mut Bridge) -> std::result::Result<(), SessionEnd> {
        if let Some(config) = self.watcher.check() {
            let effects = self.engine.reload(config);
            self.apply(shell, effects, None)?;
        }
        if self.locked || !self.enabled {
            return Ok(());
        }
        let devices = keyboard::devices().map_err(|error| {
            SessionEnd::Input(format!("could not discover keyboards: {error}").into())
        })?;
        if self
            .keyboards
            .iter()
            .any(|keyboard| !devices.contains(&keyboard.path))
        {
            self.reset();
            Self::send(shell, &[Command::Reset])?;
        }
        for path in devices {
            if self.keyboards.iter().any(|keyboard| keyboard.path == path) {
                continue;
            }
            match Keyboard::grab(&path) {
                Ok(Some(keyboard)) => self.keyboards.push(keyboard),
                Ok(None) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(libc::ENODEV) =>
                {
                    continue;
                }
                Err(error) => {
                    let warning = if error.kind() == io::ErrorKind::PermissionDenied {
                        format!("Keyboard permission missing: {}", path.display())
                    } else {
                        format!(
                            "Cannot take keyboard input from {}: {error}",
                            path.display()
                        )
                    };
                    self.reset();
                    Self::send(shell, &[Command::Reset])?;
                    return self.warn(shell, Some(warning));
                }
            }
        }
        if self.keyboards.is_empty() {
            return self.warn(
                shell,
                Some("Waiting for a supported physical keyboard on this seat".into()),
            );
        }
        if !self.capturing {
            Self::send(shell, &[Command::Capture { active: true }])?;
            self.capturing = true;
        }
        self.warn(shell, None)
    }

    fn warn(
        &mut self,
        shell: &mut Bridge,
        warning: Option<String>,
    ) -> std::result::Result<(), SessionEnd> {
        if self.warning != warning {
            self.warning = warning;
            self.status(shell)?;
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.keyboards.clear();
        self.keys = Keys::default();
        let _ = self.engine.input_interrupted();
        self.capturing = false;
    }

    fn key(
        &mut self,
        shell: &mut Bridge,
        key: Key,
        value: i32,
        down: bool,
    ) -> std::result::Result<(), SessionEnd> {
        if value != 2
            && self.engine.may_open_overlay(key)
            && self
                .engine
                .config()
                .bindings(EngineCommand::Show)
                .iter()
                .any(|binding| binding.key == key && (binding.taps == 0) == down)
        {
            let (point, pending) = shell.pointer().map_err(|_| SessionEnd::Disconnected)?;
            self.engine.set_pointer(point);
            for event in pending {
                self.shell_event(event, shell)?;
            }
            if self.locked || !self.enabled || self.quit {
                return Ok(());
            }
        }
        let outcome = self.engine.key(KeyEvent {
            key,
            down,
            at_ms: self.now(),
        });
        let forward =
            (!outcome.consumed && value != 2).then_some(Command::Key { code: key.0, down });
        self.apply(shell, outcome.effects, forward)
    }

    fn apply(
        &mut self,
        shell: &mut Bridge,
        effects: Vec<Effect>,
        forward: Option<Command>,
    ) -> std::result::Result<(), SessionEnd> {
        let mut commands = Vec::new();
        commands.extend(forward);
        let mut open_settings = false;
        for effect in effects {
            commands.push(match effect {
                Effect::Redraw => Command::Overlay {
                    frame: self.engine.overlay_view().map(|view| {
                        let bounds = view.monitor.bounds;
                        let style = &self.engine.config().style;
                        Frame::new(bounds, Scene::new(view, style), style.font.clone())
                    }),
                },
                Effect::MoveTo(point) => Command::Move {
                    x: point.x,
                    y: point.y,
                    relative: false,
                },
                Effect::MoveBy { x, y } => Command::Move {
                    x,
                    y,
                    relative: true,
                },
                Effect::Click { button, count, .. } => Command::Click {
                    button: button_number(button),
                    count,
                },
                Effect::Button { button, down } => Command::Button {
                    button: button_number(button),
                    down,
                },
                Effect::Scroll { x, y } => Command::Scroll { x, y },
                Effect::OpenConfig => {
                    open_settings = true;
                    continue;
                }
            });
        }
        Self::send(shell, &commands)?;
        if open_settings {
            self.open_settings();
        }
        Ok(())
    }

    fn send(shell: &mut Bridge, commands: &[Command]) -> std::result::Result<(), SessionEnd> {
        shell.send(commands).map_err(|_| SessionEnd::Disconnected)
    }

    fn status(&self, shell: &mut Bridge) -> std::result::Result<(), SessionEnd> {
        shell
            .send_status(Status {
                enabled: self.enabled,
                warning: self.warning.clone(),
                mode: match self.engine.mode() {
                    Mode::Idle => "idle",
                    Mode::Overlay => "grid",
                    Mode::Free => "free",
                },
            })
            .map_err(|_| SessionEnd::Disconnected)
    }

    fn open_settings(&self) {
        if let Err(error) = crate::editor::launch(&self.watcher.path) {
            eprintln!("Kursor: could not open settings: {error}");
        }
    }
}

fn button_number(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kursor::geometry::{Monitor, Rect};
    use serde_json::Value;
    use std::{
        io::{BufRead, BufReader},
        os::unix::net::UnixStream,
    };

    #[test]
    fn reports_modes_forwards_ordinary_keys_and_resets_on_lock() {
        let (local, shell) = UnixStream::pair().unwrap();
        shell
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut bridge = Bridge::new(local).unwrap();
        let mut shell = BufReader::new(shell);
        let mut read = || {
            let mut line = String::new();
            shell.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        let monitor = Monitor {
            id: "monitor-1".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 800,
            },
        };
        let config = Config::parse("keymap: {show_overlay: F8}").unwrap();
        let mut desktop = Desktop {
            engine: Engine::new(config, vec![monitor], Point { x: 200, y: 200 }),
            watcher: Reload::new(Path::new("/nonexistent/config.yaml")),
            clock: Instant::now(),
            keyboards: Vec::new(),
            keys: Keys::default(),
            enabled: true,
            locked: false,
            capturing: false,
            quit: false,
            warning: None,
        };
        desktop.status(&mut bridge).ok().unwrap();
        assert_eq!(read()["mode"], "idle");

        for (down, at_ms) in [(true, 0), (false, 10)] {
            desktop.engine.key(KeyEvent {
                key: Key::parse("CtrlLeft").unwrap(),
                down,
                at_ms,
            });
        }
        desktop.status(&mut bridge).ok().unwrap();
        assert_eq!(read()["mode"], "free");

        let deadline = desktop.engine.next_deadline().unwrap();
        let effects = desktop.engine.tick(deadline);
        desktop.apply(&mut bridge, effects, None).ok().unwrap();
        desktop.status(&mut bridge).ok().unwrap();
        assert_eq!(read()["mode"], "idle");

        desktop.status(&mut bridge).ok().unwrap();
        let q = Key::parse("Q").unwrap();
        desktop.key(&mut bridge, q, 1, true).ok().unwrap();
        assert_eq!(
            read(),
            serde_json::json!({"type":"key","code":16,"down":true})
        );
        desktop.key(&mut bridge, q, 0, false).ok().unwrap();
        assert_eq!(read()["down"], false);

        let opened = desktop.engine.key(KeyEvent {
            key: Key::parse("F8").unwrap(),
            down: true,
            at_ms: 0,
        });
        desktop
            .apply(&mut bridge, opened.effects, None)
            .ok()
            .unwrap();
        let overlay = read();
        assert_eq!(overlay["type"], "overlay");
        assert_eq!(overlay["frame"]["labels"].as_array().unwrap().len(), 676);
        desktop.status(&mut bridge).ok().unwrap();
        assert_eq!(read()["mode"], "grid");

        desktop.key(&mut bridge, q, 1, true).ok().unwrap();
        let highlight = read();
        assert_eq!(
            highlight["type"], "overlay",
            "selection keys must not reach the virtual keyboard"
        );
        assert_eq!(highlight["frame"]["labels"].as_array().unwrap().len(), 26);

        desktop
            .shell_event(
                Event::Desktop {
                    version: bridge::VERSION,
                    locked: true,
                    pointer: [0, 0],
                    monitors: Vec::new(),
                },
                &mut bridge,
            )
            .ok()
            .unwrap();
        assert_eq!(read()["type"], "reset");
        let status = read();
        assert_eq!(status["type"], "status");
        assert_eq!(status["mode"], "idle");
        assert!(desktop.locked);
        assert_eq!(desktop.engine.mode(), Mode::Idle);
        assert!(!desktop.engine.has_swallowed_keys());
    }
}
