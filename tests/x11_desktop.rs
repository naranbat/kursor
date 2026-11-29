#![cfg(target_os = "linux")]

use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    COPY_FROM_PARENT, CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{self as x, ConnectionExt as _},
        xtest::ConnectionExt as _,
    },
};

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "starts an isolated Xvfb server; set XVFB if it is not on PATH"]
fn desktop_delivers_pointer_events_without_taking_focus() {
    let mut server = Process(
        Command::new(std::env::var_os("XVFB").unwrap_or_else(|| "Xvfb".into()))
            .args([
                "-displayfd",
                "1",
                "-screen",
                "0",
                "1440x900x24",
                "-nolisten",
                "tcp",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut display = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut display)
        .unwrap();
    let display = format!(":{}", display.trim());
    let (conn, screen) = x11rb::connect(Some(&display)).unwrap();
    let root = conn.setup().roots[screen].root;
    let target = conn.generate_id().unwrap();
    conn.create_window(
        0,
        target,
        root,
        0,
        0,
        1440,
        900,
        0,
        x::WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &x::CreateWindowAux::new().event_mask(
            x::EventMask::BUTTON_PRESS
                | x::EventMask::BUTTON_RELEASE
                | x::EventMask::KEY_PRESS
                | x::EventMask::KEY_RELEASE
                | x::EventMask::POINTER_MOTION,
        ),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.map_window(target).unwrap().check().unwrap();
    conn.set_input_focus(x::InputFocus::PARENT, target, CURRENT_TIME)
        .unwrap()
        .check()
        .unwrap();

    let temp = std::env::temp_dir().join(format!("kursor-test-{}.yaml", std::process::id()));
    struct ConfigFile(std::path::PathBuf);
    impl Drop for ConfigFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    let config = ConfigFile(temp);
    fs::write(&config.0, "keymap:\n  global_middle_button: CtrlLeft+F8\n").unwrap();
    let mut app = Process(
        Command::new(env!("CARGO_BIN_EXE_kursor"))
            .env("DISPLAY", &display)
            .env("XDG_SESSION_TYPE", "x11")
            .arg("--config")
            .arg(&config.0)
            .spawn()
            .unwrap(),
    );
    let overlay = wait_for(|| {
        conn.query_tree(root)
            .unwrap()
            .reply()
            .unwrap()
            .children
            .into_iter()
            .find(|&window| {
                conn.get_property(
                    false,
                    window,
                    x::AtomEnum::WM_NAME,
                    x::AtomEnum::STRING,
                    0,
                    32,
                )
                .unwrap()
                .reply()
                .is_ok_and(|reply| reply.value == b"Kursor overlay")
            })
    });
    wait_for(|| {
        let atom = conn
            .intern_atom(false, b"_KURSOR_INSTANCE_S0")
            .unwrap()
            .reply()
            .unwrap()
            .atom;
        (conn
            .get_selection_owner(atom)
            .unwrap()
            .reply()
            .unwrap()
            .owner
            != NONE)
            .then_some(())
    });
    thread::sleep(Duration::from_millis(30));

    let key = |scan_code: u8, down: bool| {
        let event = if down {
            x::KEY_PRESS_EVENT
        } else {
            x::KEY_RELEASE_EVENT
        };
        conn.xtest_fake_input(event, scan_code + 8, CURRENT_TIME, NONE, 0, 0, 0)
            .unwrap()
            .check()
            .unwrap();
        thread::sleep(Duration::from_millis(8));
    };
    let tap = |code| {
        key(code, true);
        key(code, false);
    };
    let visible = || {
        conn.get_window_attributes(overlay)
            .unwrap()
            .reply()
            .unwrap()
            .map_state
            == x::MapState::VIEWABLE
    };
    let button = |press: bool| {
        wait_for(|| {
            while let Some(event) = conn.poll_for_event().unwrap() {
                match event {
                    Event::ButtonPress(event) if press => return Some(event),
                    Event::ButtonRelease(event) if !press => return Some(event),
                    _ => {}
                }
            }
            None
        })
    };

    key(42, true);
    tap(16);
    key(42, false);
    assert!(!visible(), "Shift+Q must not activate Kursor");
    tap(42);
    wait_for(|| visible().then_some(()));
    assert_eq!(
        conn.get_input_focus().unwrap().reply().unwrap().focus,
        target
    );

    tap(16); // Q, first column
    tap(16); // Q, first row
    tap(57); // Space, center of 55×34 px cell
    let click = button(true);
    assert_eq!((click.detail, click.root_x, click.root_y), (1, 27, 17));
    button(false);
    wait_for(|| (!visible()).then_some(()));

    tap(57);
    assert_eq!(
        button(true).detail,
        1,
        "repeat final key after overlay hides"
    );
    button(false);
    tap(57);
    assert_eq!(button(true).detail, 1, "third click");
    button(false);

    tap(42);
    wait_for(|| visible().then_some(()));
    key(42, true);
    tap(57);
    let shift_click = button(true);
    assert_eq!(shift_click.detail, 1);
    assert!(shift_click.state.contains(x::KeyButMask::SHIFT));
    button(false);
    key(42, false);

    tap(42);
    wait_for(|| visible().then_some(()));
    key(56, true); // drag modifier
    tap(57);
    assert_eq!(button(true).detail, 1);
    key(56, false);
    assert!(visible());
    tap(17);
    tap(17);
    tap(57);
    let drop = button(false);
    assert_eq!((drop.detail, drop.root_x, drop.root_y), (1, 82, 51));
    wait_for(|| (!visible()).then_some(()));

    tap(29); // enter free mode
    let old = conn.query_pointer(root).unwrap().reply().unwrap();
    key(38, true);
    wait_for(|| {
        (conn.query_pointer(root).unwrap().reply().unwrap().root_x > old.root_x).then_some(())
    });
    key(38, false);
    tap(50); // scroll up
    assert_eq!(button(true).detail, 4);
    button(false);
    key(57, true);
    assert_eq!(button(true).detail, 1);
    tap(1); // escape releases free mode button even when the key is held
    assert_eq!(button(false).detail, 1);
    key(57, false);

    key(29, true);
    tap(66); // F8 bound to middle click only with Ctrl
    assert_eq!(button(true).detail, 2);
    button(false);
    key(29, false);

    tap(66); // plain F8 must replay to the focused app
    wait_for(|| {
        while let Some(event) = conn.poll_for_event().unwrap() {
            if let Event::KeyPress(event) = event
                && event.detail == 66 + 8
            {
                return Some(());
            }
        }
        None
    });
    assert_eq!(
        conn.get_input_focus().unwrap().reply().unwrap().focus,
        target
    );

    fs::write(&config.0, "keymap: {show_overlay: F9 tap}\n").unwrap();
    thread::sleep(Duration::from_millis(550));
    tap(42);
    assert!(!visible());
    tap(67); // F9
    wait_for(|| visible().then_some(()));
    tap(1);
    wait_for(|| (!visible()).then_some(()));
    fs::write(&config.0, "behavior: {tap_threshold_ms: 'invalid'}\n").unwrap();
    thread::sleep(Duration::from_millis(550));

    tap(42);
    wait_for(|| visible().then_some(()));
    key(56, true);
    tap(57);
    assert_eq!(button(true).detail, 1);
    key(56, false);
    app.0.kill().unwrap();
    app.0.wait().unwrap();
    assert_eq!(
        button(false).detail,
        1,
        "X11 must release an in-progress drag when Kursor is killed"
    );
    tap(16);
    wait_for(|| {
        while let Some(event) = conn.poll_for_event().unwrap() {
            if let Event::KeyPress(event) = event
                && event.detail == 16 + 8
            {
                return Some(());
            }
        }
        None
    });
}

fn wait_for<T>(mut operation: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(result) = operation() {
            return result;
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "timed out waiting for X11 event"
        );
        thread::sleep(Duration::from_millis(4));
    }
}
