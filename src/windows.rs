use crate::{Result, reload::Reload, scene::Scene};
use kursor::{
    config::{Config, GridLines},
    engine::{Button, Effect, Engine, KeyEvent},
    geometry::{Monitor, Point, Rect},
    key::Key,
};
use std::{
    cell::RefCell,
    io,
    mem::{size_of, zeroed},
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
use windows_sys::core::BOOL;

const APPLY: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const DISPLAY_CHANGED: u32 = WM_APP + 3;
const TRAY_RECREATED: u32 = WM_APP + 4;
const ENGINE_TIMER: usize = 1;
const SETTINGS_TIMER: usize = 2;
const TOGGLE: u32 = 1;
const SETTINGS: u32 = 2;
const QUIT: u32 = 3;
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static INPUT: RefCell<Option<Input>> = const { RefCell::new(None) };
    static PAINT: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

struct Input {
    engine: Engine,
    window: HWND,
    clock: Instant,
    effects: Vec<Effect>,
}

impl Input {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }
}

struct Frame {
    scene: Scene,
    font: Vec<u16>,
}

pub fn run(path: &Path, config: Config) -> Result<()> {
    // This UI thread owns the hook, its message queue, both windows, and all
    // GDI objects. The callback never makes a reentrant borrow of the engine.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let engine = Engine::new(config, monitors()?, pointer()?);
        let instance = GetModuleHandleW(null());
        let name = wide("KursorOverlay");
        if !FindWindowW(name.as_ptr(), null()).is_null() {
            return Err("Kursor is already running in this session".into());
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            Ordering::Relaxed,
        );
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            name.as_ptr(),
            wide("Kursor").as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if window.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let mut tray = tray_data(window);
        if Shell_NotifyIconW(NIM_ADD, &tray) == 0 {
            eprintln!("Kursor: could not add the notification-area icon");
        }
        INPUT.with_borrow_mut(|input| {
            *input = Some(Input {
                engine,
                window,
                clock: Instant::now(),
                effects: Vec::new(),
            })
        });
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), instance, 0);
        let result = if hook.is_null() {
            Err(io::Error::last_os_error().into())
        } else {
            let result = message_loop(window, path, &mut tray);
            UnhookWindowsHookEx(hook);
            result
        };
        let cleanup =
            INPUT.with_borrow_mut(|input| input.take().map(|mut input| input.engine.stop()));
        for effect in cleanup.into_iter().flatten() {
            if let Effect::Button {
                button,
                down: false,
            } = effect
            {
                let _ = mouse_button(button, false);
            }
        }
        Shell_NotifyIconW(NIM_DELETE, &tray);
        DestroyWindow(window);
        result
    }
}

fn message_loop(window: HWND, path: &Path, tray: &mut NOTIFYICONDATAW) -> Result<()> {
    let mut reload = Reload::new(path);
    // GetMessage blocks while idle or waiting for the next engine deadline.
    unsafe {
        SetTimer(window, SETTINGS_TIMER, 500, None);
        let mut message: MSG = zeroed();
        loop {
            let status = GetMessageW(&mut message, null_mut(), 0, 0);
            if status == 0 {
                break;
            }
            if status < 0 {
                return Err(io::Error::last_os_error().into());
            }
            match message.message {
                APPLY => apply(window, path),
                WM_TIMER if message.wParam == ENGINE_TIMER => {
                    INPUT.with_borrow_mut(|input| {
                        let input = input.as_mut().unwrap();
                        input.effects.extend(input.engine.tick(input.now()));
                    });
                    apply(window, path);
                }
                WM_TIMER if message.wParam == SETTINGS_TIMER => {
                    if let Some(config) = reload.check() {
                        INPUT.with_borrow_mut(|input| {
                            let input = input.as_mut().unwrap();
                            input.effects.extend(input.engine.reload(config));
                        });
                        apply(window, path);
                    }
                }
                TRAY if matches!(
                    message.lParam as u32,
                    WM_RBUTTONUP | WM_LBUTTONUP | WM_CONTEXTMENU
                ) =>
                {
                    let enabled =
                        INPUT.with_borrow(|input| input.as_ref().unwrap().engine.enabled());
                    match tray_menu(window, enabled)? {
                        TOGGLE => {
                            INPUT.with_borrow_mut(|input| {
                                let input = input.as_mut().unwrap();
                                input.effects.extend(input.engine.set_enabled(!enabled));
                            });
                            let text = if enabled {
                                "Kursor (disabled)"
                            } else {
                                "Kursor"
                            };
                            tray.szTip.fill(0);
                            let text = wide(text);
                            tray.szTip[..text.len()].copy_from_slice(&text);
                            Shell_NotifyIconW(NIM_MODIFY, tray);
                            apply(window, path);
                        }
                        SETTINGS => open_config(path),
                        QUIT => break,
                        _ => {}
                    }
                }
                DISPLAY_CHANGED => {
                    let monitors = monitors()?;
                    INPUT.with_borrow_mut(|input| {
                        let input = input.as_mut().unwrap();
                        input.effects.extend(input.engine.set_monitors(monitors));
                    });
                    apply(window, path);
                }
                TRAY_RECREATED => {
                    Shell_NotifyIconW(NIM_ADD, tray);
                }
                _ => {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }
    Ok(())
}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // WH_KEYBOARD_LL supplies a valid KBDLLHOOKSTRUCT for this invocation.
        let event = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        {
            let key = physical_key(event);
            let consumed = INPUT.with(|input| {
                let Ok(mut input) = input.try_borrow_mut() else {
                    return false;
                };
                let Some(input) = input.as_mut() else {
                    return false;
                };
                if input.engine.may_open_overlay(key) {
                    if let Ok(point) = pointer() {
                        input.engine.set_pointer(point);
                    }
                }
                let out = input.engine.key(KeyEvent {
                    key,
                    down: event.flags & LLKHF_UP == 0,
                    at_ms: input.now(),
                });
                if !out.effects.is_empty() || input.engine.next_deadline().is_some() {
                    input.effects.extend(out.effects);
                    // Post instead of rendering or injecting from inside the low-level hook.
                    unsafe {
                        PostMessageW(input.window, APPLY, 0, 0);
                    }
                }
                out.consumed
            });
            if consumed {
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

fn physical_key(event: &KBDLLHOOKSTRUCT) -> Key {
    let scan = event.scanCode as u16;
    if event.flags & LLKHF_EXTENDED == 0 {
        return Key(if scan == 0 {
            0x200 | event.vkCode as u16
        } else {
            scan
        });
    }
    let code = match scan {
        0x1d => 97,
        0x38 => 100,
        0x47 => 102,
        0x48 => 103,
        0x49 => 104,
        0x4b => 105,
        0x4d => 106,
        0x4f => 107,
        0x50 => 108,
        0x51 => 109,
        0x52 => 110,
        0x53 => 111,
        0x5b => 125,
        0x5c => 126,
        0x5d => 127,
        _ => 0x100 | scan,
    };
    Key(code)
}

fn apply(window: HWND, path: &Path) {
    let effects =
        INPUT.with_borrow_mut(|input| std::mem::take(&mut input.as_mut().unwrap().effects));
    for effect in effects {
        let result = match effect {
            Effect::Redraw => {
                redraw(window);
                Ok(())
            }
            Effect::MoveTo(point) => move_to(point),
            Effect::MoveBy { x, y } => pointer().and_then(|point| {
                move_to(Point {
                    x: point.x.saturating_add(x),
                    y: point.y.saturating_add(y),
                })
            }),
            Effect::Click { button, count, .. } => {
                let flags = button_flags(button);
                let inputs: Vec<INPUT> = (0..count)
                    .flat_map(|_| [mouse(flags.0, flags.2), mouse(flags.1, flags.2)])
                    .collect();
                inject(&inputs)
            }
            Effect::Button { button, down } => mouse_button(button, down),
            Effect::Scroll { x, y } => {
                let mut axes = Vec::with_capacity(2);
                if x != 0 {
                    axes.push(mouse(MOUSEEVENTF_HWHEEL, (x * WHEEL_DELTA as i32) as u32));
                }
                if y != 0 {
                    axes.push(mouse(MOUSEEVENTF_WHEEL, (-y * WHEEL_DELTA as i32) as u32));
                }
                inject(&axes)
            }
            Effect::OpenConfig => {
                open_config(path);
                Ok(())
            }
        };
        if let Err(error) = result {
            eprintln!("Kursor: {error}");
        }
    }
    let delay = INPUT.with_borrow(|input| {
        let input = input.as_ref().unwrap();
        input
            .engine
            .next_deadline()
            .map(|deadline| deadline.saturating_sub(input.now()).max(1))
    });
    unsafe {
        KillTimer(window, ENGINE_TIMER);
        if let Some(delay) = delay {
            SetTimer(window, ENGINE_TIMER, delay as u32, None);
        }
    }
}

fn redraw(window: HWND) {
    let frame = INPUT.with_borrow(|input| {
        let engine = &input.as_ref().unwrap().engine;
        engine.overlay_view().map(|view| {
            let bounds = view.monitor.bounds;
            let style = &engine.config().style;
            let frame = Frame {
                scene: Scene::new(view, style),
                font: wide(&style.font),
            };
            (bounds, frame)
        })
    });
    if let Some((bounds, frame)) = frame {
        let alpha = (frame.scene.opacity * 255.0).round() as u8;
        PAINT.with_borrow_mut(|current| *current = Some(frame));
        unsafe {
            SetLayeredWindowAttributes(window, 0, alpha, LWA_ALPHA);
            SetWindowPos(
                window,
                HWND_TOPMOST,
                bounds.x,
                bounds.y,
                bounds.width as i32,
                bounds.height as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
            );
            InvalidateRect(window, null(), 0);
        }
    } else {
        PAINT.with_borrow_mut(|current| *current = None);
        unsafe {
            ShowWindow(window, SW_HIDE);
        }
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => 1,
        WM_CLOSE => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        WM_DISPLAYCHANGE => {
            unsafe {
                PostMessageW(window, DISPLAY_CHANGED, 0, 0);
            }
            0
        }
        message if message != 0 && message == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            unsafe {
                PostMessageW(window, TRAY_RECREATED, 0, 0);
            }
            0
        }
        WM_PAINT => {
            unsafe {
                let mut paint = zeroed();
                let dc = BeginPaint(window, &mut paint);
                if !dc.is_null() {
                    PAINT.with_borrow(|frame| {
                        if let Some(frame) = frame {
                            draw(window, dc, frame);
                        }
                    });
                }
                EndPaint(window, &paint);
            }
            0
        }
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

fn draw(window: HWND, dc: HDC, frame: &Frame) {
    let scene = &frame.scene;
    let width = scene.bounds.width as i32;
    let height = scene.bounds.height as i32;
    // The memory bitmap is only used during this paint, then restored and freed.
    unsafe {
        let memory = CreateCompatibleDC(dc);
        if memory.is_null() {
            return;
        }
        let bitmap = CreateCompatibleBitmap(dc, width, height);
        if bitmap.is_null() {
            DeleteDC(memory);
            return;
        }
        let old_bitmap = SelectObject(memory, bitmap);
        fill(memory, scene.bounds, scene.background);
        for &(bounds, color) in &scene.highlights {
            fill(memory, bounds, color);
        }
        let grid = CreateSolidBrush(color_ref(scene.accent));
        match scene.lines {
            GridLines::Lines => {
                for label in &scene.labels {
                    FrameRect(memory, &native_rect(label.bounds), grid);
                }
            }
            GridLines::Dots => {
                for label in &scene.labels {
                    SetPixelV(
                        memory,
                        label.bounds.x,
                        label.bounds.y,
                        color_ref(scene.accent),
                    );
                }
            }
            GridLines::None => {}
        }
        DeleteObject(grid);
        let dpi = GetDpiForWindow(window).max(96);
        let font_px = i32::from(scene.font_size) * dpi as i32 / 96;
        let font = CreateFontW(
            -font_px,
            0,
            0,
            0,
            FW_MEDIUM as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            OUT_DEFAULT_PRECIS.into(),
            CLIP_DEFAULT_PRECIS.into(),
            ANTIALIASED_QUALITY.into(),
            DEFAULT_PITCH.into(),
            frame.font.as_ptr(),
        );
        let old_font = SelectObject(memory, font);
        SetBkMode(memory, TRANSPARENT as i32);
        SetTextColor(memory, color_ref(scene.foreground));
        for label in &scene.labels {
            let text: Vec<_> = label.text.encode_utf16().collect();
            DrawTextW(
                memory,
                text.as_ptr(),
                text.len() as i32,
                &mut native_rect(label.bounds),
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP,
            );
        }
        SelectObject(memory, old_font);
        DeleteObject(font);
        let brush = CreateSolidBrush(color_ref(scene.cursor_color));
        let old_brush = SelectObject(memory, brush);
        Ellipse(
            memory,
            scene.cursor.x - 5,
            scene.cursor.y - 5,
            scene.cursor.x + 6,
            scene.cursor.y + 6,
        );
        SelectObject(memory, old_brush);
        DeleteObject(brush);
        BitBlt(dc, 0, 0, width, height, memory, 0, 0, SRCCOPY);
        SelectObject(memory, old_bitmap);
        DeleteObject(bitmap);
        DeleteDC(memory);
    }
}

fn fill(dc: HDC, bounds: Rect, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color_ref(color));
        FillRect(dc, &native_rect(bounds), brush);
        DeleteObject(brush);
    }
}

fn native_rect(rect: Rect) -> RECT {
    RECT {
        left: rect.x,
        top: rect.y,
        right: rect.x + rect.width as i32,
        bottom: rect.y + rect.height as i32,
    }
}

fn color_ref(rgb: u32) -> u32 {
    ((rgb & 255) << 16) | (rgb & 0xff00) | (rgb >> 16)
}

fn monitors() -> Result<Vec<Monitor>> {
    let mut monitors: Vec<Monitor> = Vec::new();
    unsafe extern "system" fn add(handle: HMONITOR, _: HDC, _: *mut RECT, state: LPARAM) -> BOOL {
        // The callback is synchronous and `state` refers to our caller's Vec.
        unsafe {
            let monitors = &mut *(state as *mut Vec<Monitor>);
            let mut info: MONITORINFOEXW = zeroed();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(handle, &mut info.monitorInfo) != 0 {
                let rect = info.monitorInfo.rcMonitor;
                let id = String::from_utf16_lossy(
                    &info.szDevice[..info
                        .szDevice
                        .iter()
                        .position(|&u| u == 0)
                        .unwrap_or(info.szDevice.len())],
                );
                monitors.push(Monitor {
                    id,
                    bounds: Rect {
                        x: rect.left,
                        y: rect.top,
                        width: (rect.right - rect.left) as u32,
                        height: (rect.bottom - rect.top) as u32,
                    },
                });
            }
        }
        1
    }
    if unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(add),
            &mut monitors as *mut Vec<Monitor> as LPARAM,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    monitors.sort_by(|a, b| (a.bounds.x, a.bounds.y, &a.id).cmp(&(b.bounds.x, b.bounds.y, &b.id)));
    Ok(monitors)
}

fn pointer() -> Result<Point> {
    let mut position = POINT::default();
    if unsafe { GetCursorPos(&mut position) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(Point {
        x: position.x,
        y: position.y,
    })
}

fn move_to(point: Point) -> Result<()> {
    if unsafe { SetCursorPos(point.x, point.y) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn button_flags(button: Button) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, u32) {
    match button {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        Button::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1 as u32),
        Button::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2 as u32),
    }
}

fn mouse_button(button: Button, down: bool) -> Result<()> {
    let (press, release, data) = button_flags(button);
    inject(&[mouse(if down { press } else { release }, data)])
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data,
                ..MOUSEINPUT::default()
            },
        },
    }
}

fn inject(inputs: &[INPUT]) -> Result<()> {
    if !inputs.is_empty()
        && unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        } != inputs.len() as u32
    {
        return Err(format!(
            "could not inject pointer input ({}); Windows may block input into elevated windows",
            io::Error::last_os_error()
        )
        .into());
    }
    Ok(())
}

fn tray_data(window: HWND) -> NOTIFYICONDATAW {
    let mut tray = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: unsafe { LoadIconW(null_mut(), IDI_APPLICATION) },
        ..NOTIFYICONDATAW::default()
    };
    let title = wide("Kursor");
    tray.szTip[..title.len()].copy_from_slice(&title);
    tray
}

fn tray_menu(window: HWND, enabled: bool) -> Result<u32> {
    let point = pointer()?;
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        AppendMenuW(
            menu,
            MF_STRING,
            TOGGLE as usize,
            wide(if enabled {
                "Disable Kursor"
            } else {
                "Enable Kursor"
            })
            .as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            SETTINGS as usize,
            wide("Open config").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, QUIT as usize, wide("Quit Kursor").as_ptr());
        SetForegroundWindow(window);
        let command = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            window,
            null(),
        );
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        Ok(command as u32)
    }
}

fn open_config(path: &Path) {
    if let Err(error) = crate::editor::launch(path) {
        eprintln!("Kursor: could not open settings: {error}");
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
