#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod autostart;
mod editor;
mod local_ui;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod reload;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod scene;
mod test_target;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

use kursor::config;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    match run(std::env::args_os().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Kursor: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<OsString>) -> Result<()> {
    let mut args = args.into_iter();
    let mut path = None;
    let mut check = false;
    let mut print_path = false;
    let mut edit = false;
    let mut login = None;
    let mut background = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!(
                    "Kursor — keyboard pointer control\n\nUsage: kursor [--config PATH] [OPTIONS]\n\n  --config PATH            Use a different YAML file\n  --edit-config            Open the local settings editor\n  --check-config           Validate the YAML file without starting Kursor\n  --config-path            Print the YAML file path\n  --start-at-login on|off  Toggle startup for this user\n  --test-target            Open a pointer-event test window"
                );
                #[cfg(target_os = "linux")]
                println!(
                    "  --install-wayland-extension  Install the per-user GNOME Shell extension"
                );
                return Ok(());
            }
            Some("--version" | "-V") => {
                println!("Kursor {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--test-target") => return test_target::run(),
            #[cfg(target_os = "linux")]
            Some("--x11-release-guard") => return x11::release_guard(),
            #[cfg(target_os = "linux")]
            Some("--install-wayland-extension") => return wayland::install_extension(),
            Some("--config") => {
                path = Some(PathBuf::from(
                    args.next().ok_or("--config requires a file path")?,
                ))
            }
            Some("--check-config") => check = true,
            Some("--config-path") => print_path = true,
            Some("--edit-config") => edit = true,
            Some("--background") => background = true,
            Some("--start-at-login") => {
                login = Some(
                    match args.next().as_deref().and_then(|value| value.to_str()) {
                        Some("on") => true,
                        Some("off") => false,
                        _ => return Err("--start-at-login expects on or off".into()),
                    },
                );
            }
            _ => return Err(format!("unknown argument {:?}; see --help", arg).into()),
        }
    }
    let path = path.map_or_else(config::default_path, Ok)?;
    if print_path {
        println!("{}", path.display());
    }
    if check {
        config::load(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        println!("{}: valid", path.display());
    }
    if check || print_path {
        return Ok(());
    }
    if edit {
        return editor::run(&path);
    }
    if let Some(enabled) = login {
        return set_start_at_login(&path, enabled);
    }
    #[cfg(target_os = "windows")]
    if background {
        unsafe {
            windows_sys::Win32::System::Console::FreeConsole();
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = background;
    run_desktop(&path)
}

fn set_start_at_login(path: &Path, enabled: bool) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    {
        autostart::configure(path, enabled)?;
        println!("Start at login: {}", if enabled { "on" } else { "off" });
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (path, enabled);
        Err("start at login is unavailable on this operating system".into())
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
fn run_desktop(path: &Path) -> Result<()> {
    config::create_default(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let config = config::load(path).unwrap_or_else(|error| {
        report_config_error(path, &error);
        config::Config::default()
    });
    #[cfg(target_os = "linux")]
    return if wayland::is_session() {
        wayland::run(path, config)
    } else {
        x11::run(path, config)
    };
    #[cfg(target_os = "windows")]
    return windows::run(path, config);
    #[cfg(target_os = "macos")]
    return macos::run(path, config);
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn run_desktop(_: &Path) -> Result<()> {
    Err("no desktop backend is available for this operating system yet".into())
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
fn report_config_error(path: &Path, error: &str) {
    eprintln!("Kursor: {}: {error}; using defaults", path.display());
}
