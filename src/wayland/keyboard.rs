use crate::Result;
use evdev::{EventSummary, SynchronizationCode, raw_stream::RawDevice};
use kursor::key::Key;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    os::{
        fd::{AsRawFd, RawFd},
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub fn devices() -> io::Result<Vec<PathBuf>> {
    let seat = env::var("XDG_SEAT").unwrap_or_else(|_| "seat0".into());
    let mut keyboards = Vec::new();
    for entry in fs::read_dir("/dev/input")? {
        let entry = entry?;
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.strip_prefix("event"))
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            })
            || !entry.file_type()?.is_char_device()
        {
            continue;
        }
        let sysfs = match fs::canonicalize(Path::new("/sys/class/input").join(name)) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !sysfs.starts_with("/sys/devices") || sysfs.starts_with("/sys/devices/virtual") {
            continue;
        }
        let data = match entry.metadata() {
            Ok(metadata) => metadata.rdev(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let udev = format!(
            "/run/udev/data/c{}:{}",
            libc::major(data),
            libc::minor(data)
        );
        match fs::read_to_string(udev) {
            Ok(properties) if is_keyboard(&properties, &seat) => keyboards.push(entry.path()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    keyboards.sort();
    Ok(keyboards)
}

fn is_keyboard(properties: &str, seat: &str) -> bool {
    let mut keyboard = false;
    let mut mixed = false;
    let mut assigned_seat = "seat0";
    for line in properties.lines() {
        match line {
            "E:ID_INPUT_KEYBOARD=1" => keyboard = true,
            "E:ID_INPUT_MOUSE=1"
            | "E:ID_INPUT_TOUCHPAD=1"
            | "E:ID_INPUT_TOUCHSCREEN=1"
            | "E:ID_INPUT_TABLET=1"
            | "E:ID_INPUT_JOYSTICK=1" => mixed = true,
            _ => {
                if let Some(value) = line.strip_prefix("E:ID_SEAT=") {
                    assigned_seat = value;
                }
            }
        }
    }
    keyboard && !mixed && assigned_seat == seat
}

pub struct Keyboard {
    pub path: PathBuf,
    pub pressed: BTreeSet<Key>,
    device: RawDevice,
}

impl Keyboard {
    pub fn grab(path: &Path) -> io::Result<Option<Self>> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        let mut device = RawDevice::from_fd(file.into())?;
        // A keyboard and a pointing device can be functions of the same
        // USB device, but we must never grab their combined event interface.
        if device.supported_relative_axes().is_some()
            || device.supported_absolute_axes().is_some()
            || device.supported_keys().is_some_and(|keys| {
                keys.iter()
                    .any(|key| matches!(key.0, 0x100..=0x15f | 0x220..=0x223 | 0x2c0..=0x2ff))
            })
        {
            return Ok(None);
        }
        if device.get_key_state()?.iter().next().is_some() {
            return Ok(None);
        }
        // Discard events observed before this fd owned the grab. Subsequent
        // events have no other delivery path until the fd is closed.
        match device.fetch_events() {
            Ok(events) => events.for_each(drop),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        device.grab()?;
        if device.get_key_state()?.iter().next().is_some() {
            return Ok(None);
        }
        Ok(Some(Self {
            path: path.to_owned(),
            device,
            pressed: BTreeSet::new(),
        }))
    }

    pub fn fd(&self) -> RawFd {
        self.device.as_raw_fd()
    }

    pub fn events(&mut self) -> Result<Vec<(Key, i32)>> {
        let events = match self.device.fetch_events() {
            Ok(events) => events,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut keys = Vec::new();
        for event in events {
            match event.destructure() {
                EventSummary::Key(_, key, value @ 0..=2) => keys.push((Key(key.0), value)),
                EventSummary::Synchronization(_, SynchronizationCode::SYN_DROPPED, _) => {
                    return Err(
                        "keyboard events were lost; releasing the Wayland keyboard grab".into(),
                    );
                }
                _ => {}
            }
        }
        Ok(keys)
    }
}

#[derive(Default)]
pub struct Keys {
    held: BTreeMap<Key, usize>,
}

impl Keys {
    // Multiple keyboards can have the same physical key held at once. Send
    // one press and one release to the engine and Mutter's virtual keyboard.
    pub fn event(&mut self, device: &mut BTreeSet<Key>, key: Key, value: i32) -> Option<bool> {
        match value {
            0 if device.remove(&key) => {
                let count = self.held.get_mut(&key)?;
                *count -= 1;
                if *count == 0 {
                    self.held.remove(&key);
                    return Some(false);
                }
            }
            1 if device.insert(key) => {
                let count = self.held.entry(key).or_default();
                *count += 1;
                if *count == 1 {
                    return Some(true);
                }
            }
            2 if device.contains(&key) => return Some(true),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_keyboard_interfaces_on_the_current_seat() {
        let keyboard = "E:ID_INPUT_KEYBOARD=1\nE:ID_INPUT=1\n";
        assert!(is_keyboard(keyboard, "seat0"));
        assert!(!is_keyboard(keyboard, "seat1"));
        assert!(is_keyboard(&format!("{keyboard}E:ID_SEAT=seat1"), "seat1"));
        assert!(!is_keyboard(
            &format!("{keyboard}E:ID_INPUT_MOUSE=1\n"),
            "seat0"
        ));
        assert!(!is_keyboard("E:ID_INPUT_KEY=1", "seat0"));
    }

    #[test]
    fn overlapping_keys_keep_ownership_until_the_last_release() {
        let mut keys = Keys::default();
        let mut first = BTreeSet::new();
        let mut second = BTreeSet::new();
        let key = Key::SHIFT_LEFT;
        assert_eq!(keys.event(&mut first, key, 2), None);
        assert_eq!(keys.event(&mut first, key, 1), Some(true));
        assert_eq!(keys.event(&mut second, key, 1), None);
        assert_eq!(keys.event(&mut first, key, 0), None);
        assert_eq!(keys.event(&mut second, key, 2), Some(true));
        assert_eq!(keys.event(&mut second, key, 0), Some(false));
    }
}
