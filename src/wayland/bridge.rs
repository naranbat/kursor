use crate::{Result, scene::Scene};
use kursor::{
    config::GridLines,
    geometry::{Monitor, Point, Rect},
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    time::{Duration, Instant},
};

pub const VERSION: u32 = 1;
const MAX_INPUT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_millis(200);

pub struct Listener {
    pub socket: UnixListener,
    path: PathBuf,
    _lock: fs::File,
    uid: u32,
}

impl Listener {
    pub fn open() -> Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let runtime = PathBuf::from(
            env::var_os("XDG_RUNTIME_DIR")
                .ok_or("XDG_RUNTIME_DIR is not set; start Kursor in your GNOME session")?,
        );
        let info = fs::symlink_metadata(&runtime)?;
        if !runtime.is_absolute() || !info.is_dir() || info.uid() != uid || info.mode() & 0o077 != 0
        {
            return Err(
                "XDG_RUNTIME_DIR must be a private directory owned by the current user".into(),
            );
        }
        let directory = runtime.join("kursor-wayland");
        match fs::create_dir(&directory) {
            Ok(()) => fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let info = fs::symlink_metadata(&directory)?;
        if !info.is_dir() || info.uid() != uid || info.mode() & 0o077 != 0 {
            return Err(
                "Kursor's Wayland runtime directory must be private and owned by the current user"
                    .into(),
            );
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(directory.join("lock"))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock {
                return Err("Kursor is already running in this user session".into());
            }
            return Err(error.into());
        }
        let path = directory.join("gnome.sock");
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let socket = UnixListener::bind(&path)?;
        let listener = Self {
            socket,
            path,
            _lock: lock,
            uid,
        };
        listener.socket.set_nonblocking(true)?;
        Ok(listener)
    }

    pub fn accept(&self) -> Result<Option<Bridge>> {
        let socket = match self.socket.accept() {
            Ok((socket, _)) => socket,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if peer_uid(socket.as_raw_fd())? != self.uid {
            return Ok(None);
        }
        Ok(Some(Bridge::new(socket)?))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

// SO_PEERCRED exposes the connecting process's kernel-authenticated UID.
fn peer_uid(fd: RawFd) -> io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut size,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

pub struct Bridge {
    pub socket: UnixStream,
    input: Vec<u8>,
    last_status: Option<Status>,
}

impl Bridge {
    pub fn new(socket: UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            input: Vec::new(),
            last_status: None,
        })
    }

    pub fn send_status(&mut self, status: Status) -> Result<()> {
        if self.last_status.as_ref() != Some(&status) {
            self.send(&[Command::Status(status.clone())])?;
            self.last_status = Some(status);
        }
        Ok(())
    }

    pub fn send(&mut self, messages: &[Command]) -> Result<()> {
        let mut encoded = Vec::new();
        for message in messages {
            serde_json::to_writer(&mut encoded, message)?;
            encoded.push(b'\n');
        }
        let deadline = Instant::now() + TIMEOUT;
        let mut unsent = encoded.as_slice();
        while !unsent.is_empty() {
            match self.socket.write(unsent) {
                Ok(0) => return Err("GNOME Shell disconnected".into()),
                Ok(sent) => unsent = &unsent[sent..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if !ready(self.socket.as_raw_fd(), libc::POLLOUT, deadline)? {
                        return Err("GNOME Shell stopped responding".into());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    pub fn recv(&mut self) -> Result<Vec<Event>> {
        let mut chunk = [0; 4096];
        let mut events = Vec::new();
        loop {
            match self.socket.read(&mut chunk) {
                Ok(0) => return Err("GNOME Shell disconnected".into()),
                Ok(n) => self.input.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(events),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
            let mut parsed = 0;
            for line in self.input.split_inclusive(|&byte| byte == b'\n') {
                if !line.ends_with(b"\n") {
                    break;
                }
                if line.len() > MAX_INPUT || events.len() >= 256 {
                    return Err("invalid GNOME Shell message size".into());
                }
                events.push(serde_json::from_slice(line)?);
                parsed += line.len();
            }
            self.input.drain(..parsed);
            if self.input.len() > MAX_INPUT {
                return Err("invalid GNOME Shell message size".into());
            }
        }
    }

    pub fn pointer(&mut self) -> Result<(Point, Vec<Event>)> {
        self.send(&[Command::QueryPointer])?;
        let deadline = Instant::now() + TIMEOUT;
        let mut events = Vec::new();
        while ready(self.socket.as_raw_fd(), libc::POLLIN, deadline)? {
            let mut response = None;
            for event in self.recv()? {
                match event {
                    Event::Pointer { x, y } => response = Some(Point { x, y }),
                    other => events.push(other),
                }
            }
            if let Some(point) = response {
                return Ok((point, events));
            }
        }
        Err("GNOME Shell did not return the pointer position".into())
    }
}

pub fn poll(fds: &mut [libc::pollfd], timeout: Duration) -> io::Result<()> {
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    let status = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis) };
    if status < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

pub fn descriptor(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

fn ready(fd: RawFd, events: libc::c_short, deadline: Instant) -> io::Result<bool> {
    let mut fds = [descriptor(fd, events)];
    poll(&mut fds, deadline.saturating_duration_since(Instant::now()))?;
    Ok(fds[0].revents != 0)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Desktop {
        version: u32,
        locked: bool,
        pointer: [i32; 2],
        monitors: Vec<Output>,
    },
    Pointer {
        x: i32,
        y: i32,
    },
    Toggle,
    Settings,
    Quit,
}

#[derive(Debug, Deserialize)]
pub struct Output {
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Output {
    pub fn into_monitor(self) -> Option<Monitor> {
        if self.width == 0
            || self.height == 0
            || self.width > 32768
            || self.height > 32768
            || self.x.abs_diff(0) > 32768
            || self.y.abs_diff(0) > 32768
        {
            return None;
        }
        Some(Monitor {
            id: self.id,
            bounds: Rect {
                x: self.x,
                y: self.y,
                width: self.width,
                height: self.height,
            },
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Capture { active: bool },
    Status(Status),
    QueryPointer,
    Overlay { frame: Option<Frame> },
    Key { code: u16, down: bool },
    Move { x: i32, y: i32, relative: bool },
    Button { button: u8, down: bool },
    Click { button: u8, count: u8 },
    Scroll { x: i32, y: i32 },
    Reset,
}

#[derive(Clone, PartialEq, Serialize)]
pub struct Status {
    pub enabled: bool,
    pub warning: Option<String>,
    pub mode: &'static str,
}

#[derive(Serialize)]
pub struct Frame {
    bounds: [i64; 4],
    background: u32,
    foreground: u32,
    accent: u32,
    lines: &'static str,
    font: String,
    font_size: u16,
    opacity: f64,
    highlights: Vec<([i64; 4], u32)>,
    labels: Vec<([i64; 4], String)>,
    cursor: [i32; 2],
    cursor_color: u32,
}

impl Frame {
    pub fn new(bounds: Rect, scene: Scene, font: String) -> Self {
        Self {
            bounds: rect(bounds),
            background: scene.background,
            foreground: scene.foreground,
            accent: scene.accent,
            lines: match scene.lines {
                GridLines::Lines => "lines",
                GridLines::Dots => "dots",
                GridLines::None => "none",
            },
            font,
            font_size: scene.font_size,
            opacity: scene.opacity,
            highlights: scene
                .highlights
                .into_iter()
                .map(|(bounds, color)| (rect(bounds), color))
                .collect(),
            labels: scene
                .labels
                .into_iter()
                .map(|label| (rect(label.bounds), label.text))
                .collect(),
            cursor: [scene.cursor.x, scene.cursor.y],
            cursor_color: scene.cursor_color,
        }
    }
}

fn rect(bounds: Rect) -> [i64; 4] {
    [
        bounds.x.into(),
        bounds.y.into(),
        bounds.width.into(),
        bounds.height.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_frames_keep_the_unread_tail() {
        let (socket, mut shell) = UnixStream::pair().unwrap();
        let mut bridge = Bridge::new(socket).unwrap();
        shell.write_all(b"{\"type\":\"settings\"}\n{\"ty").unwrap();
        assert!(matches!(
            bridge.recv().unwrap().as_slice(),
            [Event::Settings]
        ));
        shell
            .write_all(b"pe\":\"pointer\",\"x\":-10,\"y\":4}\n")
            .unwrap();
        assert!(matches!(
            bridge.recv().unwrap().as_slice(),
            [Event::Pointer { x: -10, y: 4 }]
        ));
    }
}
