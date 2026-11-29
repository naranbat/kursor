use crate::{Result, reload::Reload, scene::Scene};
use core_foundation::{
    base::TCFType,
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    runloop::{CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode},
    string::{CFString, CFStringRef},
};
use core_graphics::{
    display::CGDisplay,
    event::{
        CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions,
        CGEventTapPlacement, CGEventType, CGMouseButton, CallbackResult, EventField,
        ScrollEventUnit,
    },
    event_source::{CGEventSource, CGEventSourceStateID},
    geometry::CGPoint,
};
use kursor::{
    config::{Config, GridLines},
    engine::{Button, Effect, Engine, KeyEvent},
    geometry::{Monitor, Point, Rect},
    key::Key,
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBezierPath, NSColor,
    NSEventMask, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSFrameRect, NSMenu,
    NSMenuItem, NSPanel, NSRectFill, NSStatusBar, NSStatusItem, NSStringDrawing, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    NSDate, NSDefaultRunLoopMode, NSDictionary, NSObject, NSPoint, NSRect, NSSize, NSString,
};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGEventSourceFlagsState(state: CGEventSourceStateID) -> u64;
    fn CGWarpMouseCursorPosition(point: CGPoint) -> i32;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

struct Keyboard {
    engine: Engine,
    clock: Instant,
    effects: Vec<Effect>,
    needs_reset: bool,
    masked: u64,
}

impl Keyboard {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }

    fn event(&mut self, kind: CGEventType, event: &CGEvent) -> CallbackResult {
        if matches!(
            kind,
            CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
        ) {
            self.needs_reset = true;
            return CallbackResult::Keep;
        }
        let code = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
        let key = physical_key(code);
        if matches!(kind, CGEventType::FlagsChanged) && key == Key(58) {
            // macOS reports a toggle rather than a physical release for Caps
            // Lock. Model it as a pulse so it cannot block future lone taps.
            let at_ms = self.now();
            let pressed = self.engine.key(KeyEvent {
                key,
                down: true,
                at_ms,
            });
            let released = self.engine.key(KeyEvent {
                key,
                down: false,
                at_ms,
            });
            self.effects.extend(pressed.effects);
            self.effects.extend(released.effects);
            return if pressed.consumed {
                CallbackResult::Drop
            } else {
                CallbackResult::Keep
            };
        }
        let down = match kind {
            CGEventType::KeyDown => true,
            CGEventType::KeyUp => false,
            CGEventType::FlagsChanged if code == 63 => event
                .get_flags()
                .contains(CGEventFlags::CGEventFlagSecondaryFn),
            CGEventType::FlagsChanged if key.is_modifier() => modifier_down(key, event.get_flags()),
            _ => return CallbackResult::Keep,
        };
        if self.engine.may_open_overlay(key) {
            self.engine.set_pointer(point(event.location()));
        }
        let result = self.engine.key(KeyEvent {
            key,
            down,
            at_ms: self.now(),
        });
        if result.consumed && key.is_modifier() {
            if down {
                self.masked |= device_mask(key);
            } else {
                self.masked &= !device_mask(key);
            }
        }
        self.effects.extend(result.effects);
        if result.consumed {
            CallbackResult::Drop
        } else {
            CallbackResult::Keep
        }
    }
}

pub fn run(path: &Path, config: Config) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("Kursor must run on the main thread")?;
    let bundled = std::env::current_exe().is_ok_and(|exe| {
        exe.ancestors()
            .any(|path| path.extension().is_some_and(|extension| extension == "app"))
    });
    if !bundled {
        eprintln!(
            "Kursor: when launched from a terminal, macOS may grant Accessibility permissions to the terminal itself"
        );
    }
    if !unsafe { AXIsProcessTrusted() && CGPreflightListenEventAccess() } {
        if bundled {
            unsafe {
                let prompt = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
                let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
                AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
                CGRequestListenEventAccess();
            }
        }
        return Err("allow Kursor in System Settings → Privacy & Security → Accessibility and Input Monitoring, then relaunch".into());
    }

    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
        .map_err(|_| "could not create a Core Graphics event source")?;
    let cursor = CGEvent::new(source.clone()).map_err(|_| "could not read the cursor position")?;
    let keyboard = RefCell::new(Keyboard {
        engine: Engine::new(config, monitors()?, point(cursor.location())),
        clock: Instant::now(),
        effects: Vec::new(),
        needs_reset: false,
        masked: 0,
    });
    // The source is installed on this main thread only. It is removed and the
    // tap is invalidated before the borrowed keyboard state goes out of scope.
    let tap = unsafe {
        CGEventTap::new_unchecked(
            CGEventTapLocation::Session,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            vec![
                CGEventType::KeyDown,
                CGEventType::KeyUp,
                CGEventType::FlagsChanged,
            ],
            |_, kind, event| {
                keyboard
                    .try_borrow_mut()
                    .map_or(CallbackResult::Keep, |mut state| state.event(kind, event))
            },
        )
    }
    .map_err(|_| "could not install the macOS keyboard event tap")?;
    let run_loop = CFRunLoop::get_current();
    let tap_source = tap
        .mach_port()
        .create_runloop_source(0)
        .map_err(|_| "could not attach the keyboard event tap")?;
    run_loop.add_source(&tap_source, unsafe { kCFRunLoopCommonModes });
    tap.enable();

    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let stop = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&stop);
    ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;

    let mut desktop = Desktop {
        overlay: Overlay::new(mtm),
        tray: Tray::new(mtm),
        pointer: Injector {
            source,
            held: [false; 5],
            masked: 0,
        },
        watcher: Reload::new(path),
    };
    let result = desktop.event_loop(&app, &keyboard, &tap, &stop);
    let effects = keyboard.borrow_mut().engine.stop();
    let _ = desktop.apply(&keyboard, effects);
    run_loop.remove_source(&tap_source, unsafe { kCFRunLoopCommonModes });
    drop(tap);
    result
}

struct Desktop {
    overlay: Overlay,
    tray: Tray,
    pointer: Injector,
    watcher: Reload,
}

impl Desktop {
    fn event_loop(
        &mut self,
        app: &NSApplication,
        keyboard: &RefCell<Keyboard>,
        tap: &CGEventTap<'_>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let mut refresh_at = 0;
        let mut secure = false;
        let mut enabled = true;
        while !stop.load(Ordering::Relaxed) {
            let deadline = autoreleasepool(|_| -> Result<_> {
                let past = NSDate::distantPast();
                while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&past),
                    unsafe { NSDefaultRunLoopMode },
                    true,
                ) {
                    app.sendEvent(&event);
                }
                let (effects, deadline) = {
                    let mut state = keyboard.borrow_mut();
                    let now = state.now();
                    let mut effects = std::mem::take(&mut state.effects);
                    if now >= refresh_at {
                        refresh_at = now + 250;
                        let blocked = unsafe { IsSecureEventInputEnabled() };
                        if blocked != secure {
                            secure = blocked;
                            effects.extend(state.engine.set_enabled(enabled && !secure));
                            if secure {
                                effects.extend(state.engine.input_interrupted());
                                state.masked = 0;
                            }
                            if !secure {
                                tap.enable();
                            }
                            self.tray.update(enabled, secure);
                        }
                        effects.extend(state.engine.set_monitors(monitors()?));
                        if let Some(config) = self.watcher.check() {
                            effects.extend(state.engine.reload(config));
                        }
                    }
                    if std::mem::take(&mut state.needs_reset) {
                        effects.extend(state.engine.input_interrupted());
                        state.masked = 0;
                        if !secure {
                            tap.enable();
                        }
                    }
                    match self.tray.target.ivars().replace(TrayAction::None) {
                        TrayAction::Toggle => {
                            enabled = !enabled;
                            effects.extend(state.engine.set_enabled(enabled && !secure));
                            self.tray.update(enabled, secure);
                        }
                        TrayAction::Settings => effects.push(Effect::OpenConfig),
                        TrayAction::Quit => return Ok(None),
                        TrayAction::None => {}
                    }
                    effects.extend(state.engine.tick(now));
                    (
                        effects,
                        state
                            .engine
                            .next_deadline()
                            .unwrap_or(refresh_at)
                            .min(refresh_at),
                    )
                };
                self.apply(keyboard, effects)?;
                app.updateWindows();
                Ok(Some(deadline))
            })?;
            let Some(deadline) = deadline else {
                break;
            };
            let timeout = deadline.saturating_sub(keyboard.borrow().now());
            if timeout > 0 {
                CFRunLoop::run_in_mode(
                    unsafe { kCFRunLoopDefaultMode },
                    Duration::from_millis(timeout),
                    true,
                );
            }
        }
        Ok(())
    }

    fn apply(&mut self, keyboard: &RefCell<Keyboard>, effects: Vec<Effect>) -> Result<()> {
        self.pointer.masked = keyboard.borrow().masked;
        for effect in effects {
            match effect {
                Effect::Redraw => {
                    let state = keyboard.borrow();
                    let style = &state.engine.config().style;
                    if let Some(view) = state.engine.overlay_view() {
                        let bounds = view.monitor.bounds;
                        self.overlay
                            .show(bounds, Scene::new(view, style), &style.font);
                    } else {
                        self.overlay.panel.orderOut(None);
                    }
                }
                Effect::MoveTo(point) => self.pointer.move_to(point)?,
                Effect::MoveBy { x, y } => {
                    let point = self.pointer.position()?;
                    self.pointer.move_to(Point {
                        x: point.x.saturating_add(x),
                        y: point.y.saturating_add(y),
                    })?;
                }
                Effect::Click {
                    button,
                    count,
                    previous,
                } => {
                    for step in 1..=count {
                        self.pointer.button(button, true, previous + step)?;
                        self.pointer.button(button, false, previous + step)?;
                    }
                }
                Effect::Button { button, down } => self.pointer.button(button, down, 1)?,
                Effect::Scroll { x, y } => self.pointer.scroll(x, y)?,
                Effect::OpenConfig => {
                    if let Err(error) = crate::editor::launch(&self.watcher.path) {
                        eprintln!("Kursor: could not open settings: {error}");
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum TrayAction {
    None,
    Toggle,
    Settings,
    Quit,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<TrayAction>]
    struct TrayTarget;

    impl TrayTarget {
        #[unsafe(method(kursorToggle:))]
        fn toggle(&self, _: &NSMenuItem) { self.ivars().set(TrayAction::Toggle); }

        #[unsafe(method(kursorSettings:))]
        fn settings(&self, _: &NSMenuItem) { self.ivars().set(TrayAction::Settings); }

        #[unsafe(method(kursorQuit:))]
        fn quit(&self, _: &NSMenuItem) { self.ivars().set(TrayAction::Quit); }
    }
);

struct Tray {
    item: Retained<NSStatusItem>,
    toggle: Retained<NSMenuItem>,
    target: Retained<TrayTarget>,
    mtm: MainThreadMarker,
}

impl Tray {
    fn new(mtm: MainThreadMarker) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(-1.0);
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let target = TrayTarget::alloc(mtm).set_ivars(Cell::new(TrayAction::None));
        let target: Retained<TrayTarget> = unsafe { msg_send![super(target), init] };
        let add = |title, action| unsafe {
            let item = menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(""),
            );
            item.setTarget(Some(&target));
            item
        };
        let toggle = add("Disable Kursor", sel!(kursorToggle:));
        add("Open config", sel!(kursorSettings:));
        add("Quit Kursor", sel!(kursorQuit:));
        item.setMenu(Some(&menu));
        let tray = Self {
            item,
            toggle,
            target,
            mtm,
        };
        tray.update(true, false);
        tray
    }

    fn update(&self, enabled: bool, secure: bool) {
        if let Some(button) = self.item.button(self.mtm) {
            button.setTitle(&NSString::from_str(if secure {
                "Kursor 🔒"
            } else {
                "Kursor"
            }));
            button.setToolTip(Some(&NSString::from_str(if secure {
                "Keyboard control paused: macOS Secure Input is active"
            } else if !enabled {
                "Kursor is disabled"
            } else {
                "Kursor is enabled"
            })));
        }
        self.toggle.setTitle(&NSString::from_str(if enabled {
            "Disable Kursor"
        } else {
            "Enable Kursor"
        }));
    }
}

struct Frame {
    scene: Scene,
    font: Retained<NSFont>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Option<Frame>>]
    struct GridView;

    impl GridView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            if let Some(frame) = self.ivars().borrow().as_ref() { draw(frame); }
        }
    }
);

struct Overlay {
    panel: Retained<NSPanel>,
    view: Retained<GridView>,
}

impl Overlay {
    fn new(mtm: MainThreadMarker) -> Self {
        let initial = native_rect(Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        });
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            initial,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            true,
        );
        unsafe {
            panel.setReleasedWhenClosed(false);
        }
        panel.setIgnoresMouseEvents(true);
        panel.setHidesOnDeactivate(false);
        panel.setHasShadow(false);
        panel.setLevel(25);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let view = GridView::alloc(mtm).set_ivars(RefCell::new(None));
        let view: Retained<GridView> = unsafe { msg_send![super(view), initWithFrame: initial] };
        panel.setContentView(Some(&view));
        Self { panel, view }
    }

    fn show(&self, bounds: Rect, scene: Scene, font_name: &str) {
        let font_size = f64::from(scene.font_size);
        let font = NSFont::fontWithName_size(&NSString::from_str(font_name), font_size)
            .unwrap_or_else(|| NSFont::systemFontOfSize(font_size));
        self.panel.setAlphaValue(scene.opacity);
        self.view.ivars().replace(Some(Frame { scene, font }));
        let mut frame = native_rect(bounds);
        frame.origin.y =
            CGDisplay::main().bounds().size.height - frame.origin.y - frame.size.height;
        self.panel.setFrame_display(frame, false);
        self.view.setNeedsDisplay(true);
        self.panel.orderFrontRegardless();
    }
}

fn draw(frame: &Frame) {
    let scene = &frame.scene;
    color(scene.background).setFill();
    NSRectFill(native_rect(scene.bounds));
    for &(bounds, rgb) in &scene.highlights {
        color(rgb).setFill();
        NSRectFill(native_rect(bounds));
    }
    color(scene.accent).setFill();
    match scene.lines {
        GridLines::Lines => {
            for label in &scene.labels {
                NSFrameRect(native_rect(label.bounds));
            }
        }
        GridLines::Dots => {
            for label in &scene.labels {
                NSRectFill(NSRect::new(
                    NSPoint::new(f64::from(label.bounds.x), f64::from(label.bounds.y)),
                    NSSize::new(1.0, 1.0),
                ));
            }
        }
        GridLines::None => {}
    }
    let foreground = color(scene.foreground);
    let attribute_names = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    let attributes = NSDictionary::from_slices(
        &attribute_names,
        &[&*frame.font as &objc2::runtime::AnyObject, &foreground],
    );
    for label in &scene.labels {
        let text = NSString::from_str(&label.text);
        let center = label.bounds.center();
        unsafe {
            let size = text.sizeWithAttributes(Some(&attributes));
            text.drawAtPoint_withAttributes(
                NSPoint::new(
                    f64::from(center.x) - size.width / 2.0,
                    f64::from(center.y) - size.height / 2.0,
                ),
                Some(&attributes),
            );
        }
    }
    let marker = NSRect::new(
        NSPoint::new(
            f64::from(scene.cursor.x) - 4.0,
            f64::from(scene.cursor.y) - 4.0,
        ),
        NSSize::new(9.0, 9.0),
    );
    color(scene.cursor_color).setFill();
    NSBezierPath::bezierPathWithOvalInRect(marker).fill();
}

fn color(rgb: u32) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(rgb >> 16) / 255.0,
        f64::from((rgb >> 8) & 255) / 255.0,
        f64::from(rgb & 255) / 255.0,
        1.0,
    )
}

fn native_rect(rect: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(f64::from(rect.x), f64::from(rect.y)),
        NSSize::new(f64::from(rect.width), f64::from(rect.height)),
    )
}

fn monitors() -> Result<Vec<Monitor>> {
    let ids = CGDisplay::active_displays().map_err(|_| "could not enumerate macOS displays")?;
    Ok(ids
        .into_iter()
        .map(|id| {
            let bounds = CGDisplay::new(id).bounds();
            Monitor {
                id: id.to_string(),
                bounds: Rect {
                    x: bounds.origin.x as i32,
                    y: bounds.origin.y as i32,
                    width: bounds.size.width as u32,
                    height: bounds.size.height as u32,
                },
            }
        })
        .filter(|monitor| monitor.bounds.width > 0 && monitor.bounds.height > 0)
        .collect())
}

struct Injector {
    source: CGEventSource,
    held: [bool; 5],
    masked: u64,
}

impl Injector {
    fn position(&self) -> Result<Point> {
        let event =
            CGEvent::new(self.source.clone()).map_err(|_| "could not read the cursor position")?;
        Ok(point(event.location()))
    }

    fn move_to(&self, point: Point) -> Result<()> {
        let position = CGPoint::new(f64::from(point.x), f64::from(point.y));
        let (button, kind) = if let Some(button) = Button::ALL
            .into_iter()
            .find(|&button| self.held[button as usize])
        {
            let kind = match button {
                Button::Left => CGEventType::LeftMouseDragged,
                Button::Right => CGEventType::RightMouseDragged,
                _ => CGEventType::OtherMouseDragged,
            };
            (button, kind)
        } else {
            (Button::Left, CGEventType::MouseMoved)
        };
        if unsafe { CGWarpMouseCursorPosition(position) } != 0 {
            return Err("could not move the cursor".into());
        }
        self.post_mouse(position, button, kind, 0)
    }

    fn button(&mut self, button: Button, down: bool, click_count: u8) -> Result<()> {
        let kind = match (button, down) {
            (Button::Left, true) => CGEventType::LeftMouseDown,
            (Button::Left, false) => CGEventType::LeftMouseUp,
            (Button::Right, true) => CGEventType::RightMouseDown,
            (Button::Right, false) => CGEventType::RightMouseUp,
            (_, true) => CGEventType::OtherMouseDown,
            (_, false) => CGEventType::OtherMouseUp,
        };
        let position = self.position()?;
        self.post_mouse(
            CGPoint::new(f64::from(position.x), f64::from(position.y)),
            button,
            kind,
            click_count,
        )?;
        self.held[button as usize] = down;
        Ok(())
    }

    fn post_mouse(
        &self,
        position: CGPoint,
        button: Button,
        kind: CGEventType,
        click_count: u8,
    ) -> Result<()> {
        let (native, number) = match button {
            Button::Left => (CGMouseButton::Left, 0),
            Button::Right => (CGMouseButton::Right, 1),
            Button::Middle => (CGMouseButton::Center, 2),
            Button::Back => (CGMouseButton::Center, 3),
            Button::Forward => (CGMouseButton::Center, 4),
        };
        let event = CGEvent::new_mouse_event(self.source.clone(), kind, position, native)
            .map_err(|_| "could not create a pointer event")?;
        event.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, number);
        event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, i64::from(click_count));
        self.post(event);
        Ok(())
    }

    fn scroll(&self, x: i32, y: i32) -> Result<()> {
        let event =
            CGEvent::new_scroll_event(self.source.clone(), ScrollEventUnit::LINE, 2, -y, -x, 0)
                .map_err(|_| "could not create a scroll event")?;
        self.post(event);
        Ok(())
    }

    fn post(&self, event: CGEvent) {
        let mut flags =
            unsafe { CGEventSourceFlagsState(CGEventSourceStateID::CombinedSessionState) }
                & !self.masked;
        for (left, right, flag) in [
            (
                Key::SHIFT_LEFT,
                Key::SHIFT_RIGHT,
                CGEventFlags::CGEventFlagShift,
            ),
            (
                Key::CTRL_LEFT,
                Key::CTRL_RIGHT,
                CGEventFlags::CGEventFlagControl,
            ),
            (
                Key::ALT_LEFT,
                Key::ALT_RIGHT,
                CGEventFlags::CGEventFlagAlternate,
            ),
            (
                Key::SUPER_LEFT,
                Key::SUPER_RIGHT,
                CGEventFlags::CGEventFlagCommand,
            ),
        ] {
            let family = device_mask(left) | device_mask(right);
            if self.masked & family != 0 && flags & family == 0 {
                flags &= !flag.bits();
            }
        }
        event.set_flags(CGEventFlags::from_bits_retain(flags));
        event.post(CGEventTapLocation::Session);
    }
}

fn point(point: CGPoint) -> Point {
    Point {
        x: point.x.round() as i32,
        y: point.y.round() as i32,
    }
}

fn modifier_down(key: Key, flags: CGEventFlags) -> bool {
    flags.bits() & device_mask(key) != 0
}

fn device_mask(key: Key) -> u64 {
    match key {
        Key::CTRL_LEFT => 0x0001,
        Key::SHIFT_LEFT => 0x0002,
        Key::SHIFT_RIGHT => 0x0004,
        Key::SUPER_LEFT => 0x0008,
        Key::SUPER_RIGHT => 0x0010,
        Key::ALT_LEFT => 0x0020,
        Key::ALT_RIGHT => 0x0040,
        Key::CTRL_RIGHT => 0x2000,
        Key(58) => CGEventFlags::CGEventFlagAlphaShift.bits(),
        _ => 0,
    }
}

fn physical_key(code: i64) -> Key {
    const CODES: &[(i64, u16)] = &[
        (0, 30),
        (1, 31),
        (2, 32),
        (3, 33),
        (4, 35),
        (5, 34),
        (6, 44),
        (7, 45),
        (8, 46),
        (9, 47),
        (11, 48),
        (12, 16),
        (13, 17),
        (14, 18),
        (15, 19),
        (16, 21),
        (17, 20),
        (18, 2),
        (19, 3),
        (20, 4),
        (21, 5),
        (22, 7),
        (23, 6),
        (24, 13),
        (25, 10),
        (26, 8),
        (27, 12),
        (28, 9),
        (29, 11),
        (30, 27),
        (31, 24),
        (32, 22),
        (33, 26),
        (34, 23),
        (35, 25),
        (36, 28),
        (37, 38),
        (38, 36),
        (39, 40),
        (40, 37),
        (41, 39),
        (42, 43),
        (43, 51),
        (44, 53),
        (45, 49),
        (46, 50),
        (47, 52),
        (48, 15),
        (49, 57),
        (50, 41),
        (51, 14),
        (53, 1),
        (54, 126),
        (55, 125),
        (56, 42),
        (57, 58),
        (58, 56),
        (59, 29),
        (60, 54),
        (61, 100),
        (62, 97),
        (96, 63),
        (97, 64),
        (98, 65),
        (99, 61),
        (100, 66),
        (101, 67),
        (103, 87),
        (109, 68),
        (111, 88),
        (114, 110),
        (115, 102),
        (116, 104),
        (117, 111),
        (118, 62),
        (119, 107),
        (120, 60),
        (121, 109),
        (122, 59),
        (123, 105),
        (124, 106),
        (125, 108),
        (126, 103),
    ];
    CODES
        .iter()
        .find_map(|&(native, key)| (native == code).then_some(Key(key)))
        .unwrap_or(Key(0x100 | code as u16))
}
