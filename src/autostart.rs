use crate::Result;
#[cfg(not(target_os = "windows"))]
use std::path::PathBuf;
use std::{env, path::Path};

pub fn configure(path: &Path, enabled: bool) -> Result<()> {
    let command = if enabled {
        let binary = env::current_exe()?;
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            env::current_dir()?.join(path)
        };
        Some((binary, path))
    } else {
        None
    };
    install(
        command
            .as_ref()
            .map(|(binary, path)| (binary.as_path(), path.as_path())),
    )
}

#[cfg(not(target_os = "windows"))]
fn home() -> Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".into())
}

#[cfg(not(target_os = "windows"))]
fn write(path: &Path, entry: Option<String>) -> Result<()> {
    use std::{
        fs,
        io::{ErrorKind, Write},
    };
    if let Some(entry) = entry {
        let directory = path.parent().expect("autostart path has a parent");
        fs::create_dir_all(directory)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(entry.as_bytes())?;
        file.persist(path)?;
    } else if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn install(command: Option<(&Path, &Path)>) -> Result<()> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map_or_else(|| home().map(|path| path.join(".config")), Ok)?;
    let text = if let Some((binary, config)) = command {
        let binary = desktop_argument(binary)?;
        let config = desktop_argument(config)?;
        Some(format!(
            "[Desktop Entry]\nType=Application\nName=Kursor\nExec={binary} --config {config}\nTerminal=false\n"
        ))
    } else {
        None
    };
    write(&base.join("autostart/kursor.desktop"), text)
}

#[cfg(target_os = "linux")]
fn desktop_argument(path: &Path) -> Result<String> {
    let path = path
        .to_str()
        .ok_or("the desktop entry requires a Unicode path")?;
    if path.contains(['\n', '\r']) {
        return Err("the desktop entry path cannot contain a newline".into());
    }
    let mut value = "\"".to_string();
    for ch in path.chars() {
        // Escape once for Exec's quoting and once for the desktop-entry key.
        match ch {
            '\\' => value.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                value.push_str(r"\\");
                value.push(ch);
            }
            '%' => value.push_str("%%"),
            _ => value.push(ch),
        }
    }
    value.push('"');
    Ok(value)
}

#[cfg(target_os = "macos")]
fn install(command: Option<(&Path, &Path)>) -> Result<()> {
    let entry = if let Some((binary, config)) = command {
        let escape = |path: &Path| -> Result<String> {
            Ok(path
                .to_str()
                .ok_or("the launch agent requires a Unicode path")?
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"))
        };
        let binary = escape(binary)?;
        let config = escape(config)?;
        Some(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
            <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
            <plist version=\"1.0\"><dict>\n\
            <key>Label</key><string>com.kursor.desktop</string>\n\
            <key>ProgramArguments</key><array><string>{binary}</string><string>--config</string><string>{config}</string></array>\n\
            <key>LimitLoadToSessionType</key><string>Aqua</string>\n\
            <key>RunAtLoad</key><true/>\n\
            </dict></plist>\n"
        ))
    } else {
        None
    };
    write(
        &home()?.join("Library/LaunchAgents/com.kursor.desktop.plist"),
        entry,
    )
}

#[cfg(target_os = "windows")]
fn install(command: Option<(&Path, &Path)>) -> Result<()> {
    use std::{io, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
    };
    let key: Vec<_> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0"
        .encode_utf16()
        .collect();
    let name: Vec<_> = "Kursor\0".encode_utf16().collect();
    let status = if let Some((binary, config)) = command {
        let quote = |path: &Path| {
            let mut quoted: Vec<_> = std::iter::once(b'"' as u16)
                .chain(path.as_os_str().encode_wide())
                .collect();
            let trailing = quoted
                .iter()
                .rev()
                .take_while(|&&letter| letter == b'\\' as u16)
                .count();
            quoted.extend(std::iter::repeat_n(b'\\' as u16, trailing));
            quoted.push(b'"' as u16);
            quoted
        };
        let mut value = quote(binary);
        value.extend(" --background --config ".encode_utf16());
        value.extend(quote(config));
        value.push(0);
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * size_of::<u16>()) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if status != ERROR_SUCCESS && (command.is_some() || status != ERROR_FILE_NOT_FOUND) {
        return Err(io::Error::from_raw_os_error(status as i32).into());
    }
    Ok(())
}
