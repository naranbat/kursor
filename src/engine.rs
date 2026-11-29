use crate::{
    config::{ActionLevel, Config, Layer},
    geometry::{Monitor, Point, Rect},
    key::Key,
};
use std::collections::{BTreeMap, BTreeSet};

pub use crate::config::Command;
use Command::*;

const FRAME_MS: u64 = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl Button {
    pub const ALL: [Self; 5] = [
        Self::Left,
        Self::Right,
        Self::Middle,
        Self::Back,
        Self::Forward,
    ];

    fn next(self) -> Self {
        Self::ALL[(self as usize + 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Click,
    Move,
    Drag,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Idle,
    Overlay,
    Free,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Redraw,
    MoveTo(Point),
    MoveBy {
        x: i32,
        y: i32,
    },
    Click {
        button: Button,
        count: u8,
        previous: u8,
    },
    Button {
        button: Button,
        down: bool,
    },
    Scroll {
        x: i32,
        y: i32,
    },
    OpenConfig,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEvent {
    pub key: Key,
    pub down: bool,
    pub at_ms: u64,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub consumed: bool,
    pub effects: Vec<Effect>,
}

pub struct OverlayView<'a> {
    pub monitor: &'a Monitor,
    pub first: &'a Layer,
    pub second: &'a Layer,
    pub subgrid: &'a Layer,
    pub selected_first: Option<Rect>,
    pub selected_second: Option<Rect>,
    pub point: Point,
    pub button: Button,
    pub action: Action,
    pub dragging: bool,
}

#[derive(Clone, Copy)]
struct Target {
    point: Point,
    button: Button,
    action: Action,
    count: u8,
}

struct Overlay {
    monitor: usize,
    grid: usize,
    first: Option<usize>,
    second: Option<usize>,
    point: Point,
    nudge: Option<Nudge>,
    continuous: bool,
    action: Action,
    button: Button,
    count: u8,
}

struct Nudge {
    key: Key,
    target: Target,
    step_x: f64,
    step_y: f64,
    x: f64,
    y: f64,
}

struct Free {
    active: BTreeMap<Key, Command>,
    last_activity: u64,
    last_frame: u64,
    vx: f64,
    vy: f64,
    dx: f64,
    dy: f64,
    wx: f64,
    wy: f64,
}

struct TapDown {
    key: Key,
    time: u64,
    mode: Mode,
    modifiers: Vec<Key>,
}

struct TapSequence {
    key: Key,
    modifiers: Vec<Key>,
    time: u64,
    mode: Mode,
    count: u8,
    pending: Option<Command>,
}

#[derive(Clone, Copy)]
struct ClickSeries {
    key: Key,
    target: Target,
    time: u64,
}

struct Glide {
    from: Point,
    to: Point,
    start: u64,
    next_frame: u64,
}

pub struct Engine {
    config: Config,
    monitors: Vec<Monitor>,
    pointer: Point,
    enabled: bool,
    overlay: Option<Overlay>,
    free: Option<Free>,
    drag: Option<Button>,
    held: BTreeSet<Key>,
    swallowed: BTreeSet<Key>,
    key_buttons: BTreeMap<Key, Button>,
    button_owners: [usize; 5],
    tap_down: Option<TapDown>,
    tap_sequence: Option<TapSequence>,
    last: Option<Target>,
    series: Option<ClickSeries>,
    glide: Option<Glide>,
}

impl Engine {
    pub fn new(config: Config, monitors: Vec<Monitor>, pointer: Point) -> Self {
        Self {
            config,
            monitors,
            pointer,
            enabled: true,
            overlay: None,
            free: None,
            drag: None,
            held: BTreeSet::new(),
            swallowed: BTreeSet::new(),
            key_buttons: BTreeMap::new(),
            button_owners: [0; 5],
            tap_down: None,
            tap_sequence: None,
            last: None,
            series: None,
            glide: None,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn mode(&self) -> Mode {
        if self.overlay.is_some() {
            Mode::Overlay
        } else if self.free.is_some() {
            Mode::Free
        } else {
            Mode::Idle
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_pointer(&mut self, position: Point) {
        self.pointer = position;
    }

    pub fn overlay_view(&self) -> Option<OverlayView<'_>> {
        let overlay = self.overlay.as_ref()?;
        let monitor = &self.monitors[overlay.monitor];
        let grid = &self.config.grids[overlay.grid];
        let (first, second) = self.selection(overlay);
        let (button, action) = self.pending(overlay);
        Some(OverlayView {
            monitor,
            first: &grid.level1,
            second: &grid.level2,
            subgrid: &grid.subgrid,
            selected_first: first,
            selected_second: second,
            point: overlay.point,
            button,
            action,
            dragging: self.drag.is_some(),
        })
    }

    pub fn repeat_key(&self) -> Option<Key> {
        self.series.map(|series| series.key)
    }

    pub fn release_is_swallowed(&self, key: Key) -> bool {
        self.swallowed.contains(&key)
    }

    pub fn has_swallowed_keys(&self) -> bool {
        !self.swallowed.is_empty()
    }

    pub fn idle_grab_keys(&self) -> BTreeSet<Key> {
        let mut keys = BTreeSet::new();
        if self.enabled {
            for (&command, bindings) in &self.config.keymap {
                if applicable(command, Mode::Idle) {
                    keys.extend(
                        bindings
                            .iter()
                            .filter(|binding| binding.taps == 0 || !binding.key.is_modifier())
                            .map(|binding| binding.key),
                    );
                }
            }
            keys.extend(self.repeat_key());
        }
        keys
    }

    pub fn may_open_overlay(&self, key: Key) -> bool {
        self.enabled
            && self.mode() == Mode::Idle
            && self
                .config
                .bindings(Show)
                .iter()
                .any(|binding| binding.key == key)
    }

    pub fn set_monitors(&mut self, monitors: Vec<Monitor>) -> Vec<Effect> {
        if self.monitors == monitors {
            return Vec::new();
        }
        let selected = self
            .overlay
            .as_ref()
            .map(|overlay| self.monitors[overlay.monitor].id.clone());
        self.monitors = monitors;
        if self.series.is_some_and(|series| {
            !self
                .monitors
                .iter()
                .any(|monitor| monitor.bounds.contains(series.target.point))
        }) {
            self.series = None;
        }
        if let Some(id) = selected {
            if let Some(index) = self
                .monitors
                .iter()
                .position(|monitor| monitor.id == id)
                .or_else(|| self.active_monitor())
            {
                self.glide = None;
                self.reset_overlay(index, self.monitors[index].bounds.center());
                return vec![Effect::Redraw];
            }
            return self.stop();
        }
        Vec::new()
    }

    pub fn reload(&mut self, config: Config) -> Vec<Effect> {
        let effects = self.stop();
        self.config = config;
        effects
    }

    pub fn set_enabled(&mut self, enabled: bool) -> Vec<Effect> {
        self.enabled = enabled;
        if enabled { Vec::new() } else { self.stop() }
    }

    pub fn stop(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.exit_mode(&mut effects);
        self.tap_down = None;
        self.tap_sequence = None;
        self.series = None;
        self.key_buttons.clear();
        for button in Button::ALL {
            if std::mem::take(&mut self.button_owners[button as usize]) != 0 {
                effects.push(Effect::Button {
                    button,
                    down: false,
                });
            }
        }
        effects
    }

    pub fn input_interrupted(&mut self) -> Vec<Effect> {
        let effects = self.stop();
        self.held.clear();
        self.swallowed.clear();
        effects
    }

    pub fn next_deadline(&self) -> Option<u64> {
        let taps = self
            .tap_sequence
            .as_ref()
            .map(|tap| tap.time + self.config.behavior.tap_threshold_ms + 1);
        let clicks = self
            .series
            .map(|series| series.time + self.config.behavior.multi_click_threshold_ms + 1);
        let glide = self.glide.as_ref().map(|glide| glide.next_frame);
        let free = self.free.as_ref().and_then(|free| {
            if free.animating() {
                Some(free.last_frame + FRAME_MS)
            } else if self.config.behavior.free_mode.auto_off_s != 0 && !free.busy() {
                Some(free.last_activity + self.config.behavior.free_mode.auto_off_s * 1000)
            } else {
                None
            }
        });
        [taps, clicks, glide, free].into_iter().flatten().min()
    }

    pub fn tick(&mut self, at_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.advance(at_ms, &mut effects);
        effects
    }

    pub fn key(&mut self, event: KeyEvent) -> Outcome {
        let KeyEvent { key, down, at_ms } = event;
        let mut out = Outcome::default();
        self.advance(at_ms, &mut out.effects);
        if down {
            if !self.held.insert(key) {
                out.consumed = self.swallowed.contains(&key);
                if out.consumed
                    && self
                        .overlay
                        .as_ref()
                        .is_some_and(|overlay| overlay.nudge.is_some())
                    && let Some(command @ (NudgeUp | NudgeDown | NudgeLeft | NudgeRight)) =
                        self.command_for(Mode::Overlay, key, 0, &self.held)
                {
                    self.nudge(command, at_ms, &mut out.effects);
                }
                return out;
            }
            if !self.enabled {
                return out;
            }
            self.begin_tap(key, at_ms);
            out.consumed = self.press(key, at_ms, &mut out.effects);
            if out.consumed {
                self.swallowed.insert(key);
            }
        } else {
            self.held.remove(&key);
            out.consumed = self.swallowed.remove(&key);
            if let Some(button) = self.key_buttons.remove(&key) {
                self.button_up(button, &mut out.effects);
            }
            if let Some(free) = &mut self.free
                && free.active.remove(&key).is_some()
            {
                free.last_activity = at_ms;
            }
            let will_execute = self
                .overlay
                .as_ref()
                .and_then(|overlay| overlay.nudge.as_ref())
                .is_some_and(|nudge| nudge.key == key);
            if will_execute {
                let nudge = self.overlay.as_mut().unwrap().nudge.take().unwrap();
                self.execute(nudge.target, key, at_ms, &mut out.effects);
            }
            self.end_tap(key, at_ms, &mut out.effects);
        }
        if self.overlay.is_some()
            && (key.is_modifier()
                || HOLD_ACTIONS.iter().any(|&command| {
                    self.config
                        .bindings(command)
                        .iter()
                        .any(|binding| binding.key == key)
                }))
        {
            redraw(&mut out.effects);
        }
        out
    }

    fn press(&mut self, key: Key, at_ms: u64, effects: &mut Vec<Effect>) -> bool {
        let mode = self.mode();
        let label = self.label(key);
        if let Some(index) = label {
            self.tap_down = None;
            self.tap_sequence = None;
            self.series = None;
            self.select(index, key, at_ms, effects);
            return true;
        }
        if !key.is_modifier()
            && let Some(series) = self.series.take().filter(|series| {
                series.key == key && self.button_owners[series.target.button as usize] == 0
            })
        {
            self.tap_down = None;
            self.pointer = series.target.point;
            effects.push(Effect::MoveTo(series.target.point));
            effects.push(Effect::Click {
                button: series.target.button,
                count: 1,
                previous: series.target.count,
            });
            let mut target = series.target;
            target.count += 1;
            self.last = Some(target);
            if target.count < 3 {
                self.series = Some(ClickSeries {
                    key,
                    target,
                    time: at_ms,
                });
            }
            self.park(target.point, effects);
            return true;
        }
        if let Some(command) = self.command_for(mode, key, 0, &self.held) {
            self.tap_down = None;
            self.tap_sequence = None;
            self.perform(command, key, at_ms, effects);
            return true;
        }
        if self.overlay.is_some()
            && HOLD_ACTIONS.into_iter().any(|command| {
                self.config
                    .bindings(command)
                    .iter()
                    .any(|binding| binding.key == key)
                    && self.holding(command)
            })
        {
            redraw(effects);
            return true;
        }
        // A non-modifier tap binding owns its down/up pair. Lone modifier taps
        // remain visible to applications so ordinary modifier chords still work.
        !key.is_modifier() && self.tap_down.is_some()
    }

    fn begin_tap(&mut self, key: Key, at_ms: u64) {
        self.tap_down = None;
        let mode = self.mode();
        let modifiers: Vec<_> = self
            .held
            .iter()
            .copied()
            .filter(|&held| held != key)
            .collect();
        let can_tap = modifiers.iter().all(|held| held.is_modifier())
            && self.config.keymap.iter().any(|(&command, bindings)| {
                applicable(command, mode)
                    && bindings.iter().any(|binding| {
                        binding.key == key
                            && binding.taps > 0
                            && binding.modifiers.len() == modifiers.len()
                            && binding
                                .modifiers
                                .iter()
                                .all(|modifier| modifiers.contains(modifier))
                    })
            });
        if self
            .tap_sequence
            .as_ref()
            .is_some_and(|tap| tap.key != key || tap.mode != mode || tap.modifiers != modifiers)
        {
            self.tap_sequence = None;
        }
        if can_tap {
            self.tap_down = Some(TapDown {
                key,
                time: at_ms,
                mode,
                modifiers,
            });
        }
    }

    fn end_tap(&mut self, key: Key, at_ms: u64, effects: &mut Vec<Effect>) {
        let Some(down) = &self.tap_down else {
            return;
        };
        if down.modifiers.contains(&key) {
            self.tap_down = None;
            self.tap_sequence = None;
            return;
        }
        if down.key != key {
            return;
        }
        let down = self.tap_down.take().unwrap();
        if at_ms - down.time > self.config.behavior.tap_threshold_ms || down.mode != self.mode() {
            self.tap_sequence = None;
            return;
        }
        let count = self.tap_sequence.take().map_or(1, |tap| tap.count + 1);
        let held = down.modifiers.iter().copied().collect();
        let command = self.command_for(down.mode, key, count, &held);
        let longer =
            ((count + 1)..=3).any(|count| self.command_for(down.mode, key, count, &held).is_some());
        if longer {
            self.tap_sequence = Some(TapSequence {
                key,
                modifiers: down.modifiers,
                time: at_ms,
                mode: down.mode,
                count,
                pending: command,
            });
        } else if let Some(command) = command {
            self.perform(command, key, at_ms, effects);
        }
    }

    fn command_for(&self, mode: Mode, key: Key, taps: u8, held: &BTreeSet<Key>) -> Option<Command> {
        let mut best = None;
        for (&command, bindings) in &self.config.keymap {
            if !applicable(command, mode) {
                continue;
            }
            for binding in bindings {
                if binding.key != key
                    || binding.taps != taps
                    || !binding
                        .modifiers
                        .iter()
                        .all(|modifier| held.contains(modifier))
                    || (taps > 0 && binding.modifiers.len() != held.len())
                {
                    continue;
                }
                // A contextual command wins over a global button on a tie.
                let priority = (binding.modifiers.len(), !command.is_global_button());
                if best.is_none_or(|(previous, _)| priority > previous) {
                    best = Some((priority, command));
                }
            }
        }
        best.map(|(_, command)| command)
    }

    fn advance(&mut self, at_ms: u64, effects: &mut Vec<Effect>) {
        if self
            .tap_sequence
            .as_ref()
            .is_some_and(|tap| at_ms - tap.time > self.config.behavior.tap_threshold_ms)
        {
            let tap = self.tap_sequence.take().unwrap();
            if let Some(command) = tap
                .pending
                .filter(|_| tap.mode == self.mode() && self.tap_down.is_none())
            {
                self.perform(command, tap.key, at_ms, effects);
            }
        }
        if self.series.is_some_and(|series| {
            at_ms - series.time > self.config.behavior.multi_click_threshold_ms
        }) {
            self.series = None;
        }
        if let Some(glide) = &mut self.glide
            && at_ms >= glide.next_frame
        {
            let progress = ((at_ms - glide.start) as f64
                / self.config.behavior.move_duration_ms as f64)
                .min(1.0);
            let eased = progress * progress * (3.0 - 2.0 * progress);
            self.pointer = Point {
                x: glide.from.x + ((glide.to.x - glide.from.x) as f64 * eased).round() as i32,
                y: glide.from.y + ((glide.to.y - glide.from.y) as f64 * eased).round() as i32,
            };
            effects.push(Effect::MoveTo(self.pointer));
            glide.next_frame = at_ms + FRAME_MS;
            if progress >= 1.0 {
                self.glide = None;
            }
        }
        if let Some(free) = &mut self.free {
            let options = &self.config.behavior.free_mode;
            if options.auto_off_s != 0
                && !free.busy()
                && at_ms - free.last_activity >= options.auto_off_s * 1000
            {
                self.exit_mode(effects);
            } else if free.animating() && at_ms - free.last_frame >= FRAME_MS {
                let frames = (at_ms - free.last_frame).min(64) as f64 / FRAME_MS as f64;
                free.last_frame = at_ms;
                let x = free.axis(FreeLeft, FreeRight);
                let y = free.axis(FreeUp, FreeDown);
                let turbo = free
                    .active
                    .values()
                    .filter(|&&command| command == FreeSpeed)
                    .count();
                let mut speed =
                    options.base_speed_px * options.speed_multiplier.powi(turbo.min(4) as i32);
                if free.active.values().any(|&command| command == FreeSlow) {
                    speed /= options.speed_multiplier;
                }
                if x != 0 && y != 0 {
                    speed *= std::f64::consts::FRAC_1_SQRT_2;
                }
                let easing = 1.0 - (1.0 - options.easing).powf(frames);
                free.vx += (f64::from(x) * speed - free.vx) * easing;
                free.vy += (f64::from(y) * speed - free.vy) * easing;
                free.dx += free.vx * frames;
                free.dy += free.vy * frames;
                let x = take_whole(&mut free.dx);
                let y = take_whole(&mut free.dy);
                if x != 0 || y != 0 {
                    effects.push(Effect::MoveBy { x, y });
                }

                let wheel = f64::from(options.wheel_speed) * frames / 8.0;
                free.wx += f64::from(free.axis(ScrollLeft, ScrollRight)) * wheel;
                free.wy += f64::from(free.axis(ScrollUp, ScrollDown)) * wheel;
                scroll(take_whole(&mut free.wx), take_whole(&mut free.wy), effects);
            }
        }
    }

    fn perform(&mut self, command: Command, key: Key, at_ms: u64, effects: &mut Vec<Effect>) {
        match command {
            Show => {
                if let Some(index) = self.active_monitor() {
                    self.series = None;
                    self.reset_overlay(index, self.monitors[index].bounds.center());
                    redraw(effects);
                }
            }
            Hide => self.exit_mode(effects),
            ToggleFree => {
                if self.free.is_some() {
                    self.exit_mode(effects);
                } else {
                    self.series = None;
                    self.free = Some(Free {
                        active: BTreeMap::new(),
                        last_activity: at_ms,
                        last_frame: at_ms,
                        vx: 0.0,
                        vy: 0.0,
                        dx: 0.0,
                        dy: 0.0,
                        wx: 0.0,
                        wy: 0.0,
                    });
                }
            }
            Execute | MoveOnly => {
                if let Some(overlay) = &self.overlay {
                    if overlay.nudge.is_some() {
                        return;
                    }
                    let mut target = self.target(overlay, overlay.point);
                    if command == MoveOnly {
                        target.action = Action::Move;
                    }
                    self.execute(target, key, at_ms, effects);
                }
            }
            Undo => self.undo(at_ms, effects),
            Monitor => {
                let overlay = self.overlay.as_ref().unwrap();
                let index = (overlay.monitor + 1) % self.monitors.len();
                if index != overlay.monitor {
                    self.reset_overlay(index, self.monitors[index].bounds.center());
                    self.follow(at_ms, effects);
                    redraw(effects);
                }
            }
            Settings => {
                self.exit_mode(effects);
                effects.push(Effect::OpenConfig);
            }
            CycleButton | CycleAction | CycleCount | Continuous => {
                let overlay = self.overlay.as_mut().unwrap();
                match command {
                    CycleButton => overlay.button = overlay.button.next(),
                    CycleAction => {
                        overlay.action = match overlay.action {
                            Action::Click => Action::Move,
                            Action::Move => Action::Drag,
                            Action::Drag => Action::Click,
                        }
                    }
                    CycleCount => overlay.count = overlay.count % 3 + 1,
                    Continuous => overlay.continuous = !overlay.continuous,
                    _ => unreachable!(),
                }
                redraw(effects);
            }
            Repeat => {
                if let Some(target) = self.last.filter(|target| {
                    self.monitors
                        .iter()
                        .any(|monitor| monitor.bounds.contains(target.point))
                }) {
                    self.execute(target, key, at_ms, effects);
                }
            }
            NudgeUp | NudgeDown | NudgeLeft | NudgeRight => self.nudge(command, at_ms, effects),
            _ => self.control(command, key, at_ms, effects),
        }
    }

    fn control(&mut self, command: Command, key: Key, at_ms: u64, effects: &mut Vec<Effect>) {
        let button = match command {
            FreePrimary | GlobalPrimary => Some(Button::Left),
            FreeSecondary | GlobalSecondary => Some(Button::Right),
            FreeMiddle | GlobalMiddle => Some(Button::Middle),
            FreeBack | GlobalBack => Some(Button::Back),
            FreeForward | GlobalForward => Some(Button::Forward),
            _ => None,
        };
        if let Some(button) = button {
            if self.held.contains(&key) {
                if self.key_buttons.insert(key, button).is_none() {
                    self.button_down(button, effects);
                }
            } else if self.button_owners[button as usize] == 0 {
                effects.push(Effect::Click {
                    button,
                    count: 1,
                    previous: 0,
                });
            }
        }
        if command.is_global_button() {
            return;
        }
        let free = self.free.as_mut().unwrap();
        free.last_activity = at_ms;
        let mut step = 1;
        match command {
            StepUp | StepDown | StepLeft | StepRight => {
                step = i32::from(self.config.behavior.free_mode.scroll_step)
            }
            LargeUp | LargeDown | LargeLeft | LargeRight => {
                step = i32::from(self.config.behavior.free_mode.scroll_large_step)
            }
            _ => {
                if !free.animating() {
                    free.last_frame = at_ms;
                }
                free.active.insert(key, command);
            }
        }
        let (x, y) = match command {
            ScrollUp | StepUp | LargeUp => (0, -step),
            ScrollDown | StepDown | LargeDown => (0, step),
            ScrollLeft | StepLeft | LargeLeft => (-step, 0),
            ScrollRight | StepRight | LargeRight => (step, 0),
            _ => (0, 0),
        };
        scroll(x, y, effects);
    }

    fn label(&self, key: Key) -> Option<usize> {
        let overlay = self.overlay.as_ref()?;
        let grid = &self.config.grids[overlay.grid];
        match (overlay.first, overlay.second, overlay.nudge.is_some()) {
            (None, _, _) => grid.level1.index(key),
            (_, None, _) => grid.level2.index(key),
            (_, _, false) => grid.subgrid.index(key),
            _ => None,
        }
    }

    fn select(&mut self, index: usize, key: Key, at_ms: u64, effects: &mut Vec<Effect>) {
        let overlay = self.overlay.as_ref().unwrap();
        let grid = &self.config.grids[overlay.grid];
        let (first, second) = self.selection(overlay);
        if let Some(bounds) = second {
            let cell = bounds.cell(grid.subgrid.cols, grid.subgrid.rows, index);
            let target = self.target(overlay, cell.center());
            if grid.nudge.enabled {
                let nudge = Nudge {
                    key,
                    target,
                    x: f64::from(target.point.x),
                    y: f64::from(target.point.y),
                    step_x: f64::from(cell.width) / f64::from(grid.nudge.per_cell),
                    step_y: f64::from(cell.height) / f64::from(grid.nudge.per_cell),
                };
                let overlay = self.overlay.as_mut().unwrap();
                overlay.point = target.point;
                overlay.nudge = Some(nudge);
                self.follow(at_ms, effects);
                redraw(effects);
            } else {
                self.execute(target, key, at_ms, effects);
            }
            return;
        }

        let (bounds, depth) = if let Some(bounds) = first {
            (
                bounds.cell(grid.level2.cols, grid.level2.rows, index),
                ActionLevel::Second,
            )
        } else {
            (
                self.monitors[overlay.monitor].bounds.cell(
                    grid.level1.cols,
                    grid.level1.rows,
                    index,
                ),
                ActionLevel::First,
            )
        };
        let target = self.target(overlay, bounds.center());
        if self.config.behavior.action_level == depth {
            self.execute(target, key, at_ms, effects);
        } else {
            let overlay = self.overlay.as_mut().unwrap();
            if depth == ActionLevel::First {
                overlay.first = Some(index);
            } else {
                overlay.second = Some(index);
            }
            overlay.point = target.point;
            self.follow(at_ms, effects);
            redraw(effects);
        }
    }

    fn selection(&self, overlay: &Overlay) -> (Option<Rect>, Option<Rect>) {
        let grid = &self.config.grids[overlay.grid];
        let bounds = self.monitors[overlay.monitor].bounds;
        let first = overlay
            .first
            .map(|index| bounds.cell(grid.level1.cols, grid.level1.rows, index));
        let second = first
            .zip(overlay.second)
            .map(|(first, index)| first.cell(grid.level2.cols, grid.level2.rows, index));
        (first, second)
    }

    fn active_monitor(&self) -> Option<usize> {
        self.monitors
            .iter()
            .position(|monitor| monitor.bounds.contains(self.pointer))
            .or_else(|| (!self.monitors.is_empty()).then_some(0))
    }

    fn reset_overlay(&mut self, monitor: usize, point: Point) {
        let grid = self.config.grid_for(&self.monitors[monitor]);
        let overlay = self.overlay.insert(Overlay {
            monitor,
            grid,
            first: None,
            second: None,
            point,
            nudge: None,
            continuous: self
                .overlay
                .as_ref()
                .map_or(self.config.behavior.continuous, |overlay| {
                    overlay.continuous
                }),
            action: self
                .overlay
                .as_ref()
                .map_or(Action::Click, |overlay| overlay.action),
            button: self
                .overlay
                .as_ref()
                .map_or(Button::Left, |overlay| overlay.button),
            count: self.overlay.as_ref().map_or(1, |overlay| overlay.count),
        });
        overlay.point = self.monitors[monitor].bounds.clamp(point);
    }

    fn undo(&mut self, at_ms: u64, effects: &mut Vec<Effect>) {
        let overlay = self.overlay.as_ref().unwrap();
        let (first, second) = self.selection(overlay);
        let bounds = self.monitors[overlay.monitor].bounds;
        let overlay = self.overlay.as_mut().unwrap();
        overlay.point = if overlay.nudge.take().is_some() {
            second.unwrap().center()
        } else if overlay.second.take().is_some() {
            first.unwrap().center()
        } else if overlay.first.take().is_some() {
            bounds.center()
        } else {
            return;
        };
        self.follow(at_ms, effects);
        redraw(effects);
    }

    fn nudge(&mut self, command: Command, at_ms: u64, effects: &mut Vec<Effect>) {
        let overlay = self.overlay.as_ref().unwrap();
        let (_, Some(bounds)) = self.selection(overlay) else {
            return;
        };
        let fine = self.holding(FineNudge);
        let overlay = self.overlay.as_mut().unwrap();
        let Some(nudge) = &mut overlay.nudge else {
            return;
        };
        let (step_x, step_y) = if fine {
            (1.0, 1.0)
        } else {
            (nudge.step_x, nudge.step_y)
        };
        if fine {
            nudge.x = nudge.x.round();
            nudge.y = nudge.y.round();
        }
        match command {
            NudgeUp => nudge.y -= step_y,
            NudgeDown => nudge.y += step_y,
            NudgeLeft => nudge.x -= step_x,
            NudgeRight => nudge.x += step_x,
            _ => unreachable!(),
        }
        nudge.x = nudge.x.clamp(
            f64::from(bounds.x),
            f64::from(bounds.x) + f64::from(bounds.width - 1),
        );
        nudge.y = nudge.y.clamp(
            f64::from(bounds.y),
            f64::from(bounds.y) + f64::from(bounds.height - 1),
        );
        let point = Point {
            x: nudge.x.round() as i32,
            y: nudge.y.round() as i32,
        };
        nudge.target.point = point;
        overlay.point = point;
        self.follow(at_ms, effects);
        redraw(effects);
    }

    fn follow(&mut self, at_ms: u64, effects: &mut Vec<Effect>) {
        if !self.config.behavior.follow_cursor && self.drag.is_none() {
            return;
        }
        let to = self.overlay.as_ref().unwrap().point;
        if self.config.behavior.move_duration_ms == 0 {
            self.pointer = to;
            effects.push(Effect::MoveTo(to));
        } else {
            self.glide = Some(Glide {
                from: self.pointer,
                to,
                start: at_ms,
                next_frame: at_ms + FRAME_MS,
            });
        }
    }

    fn pending(&self, overlay: &Overlay) -> (Button, Action) {
        if let Some(nudge) = &overlay.nudge {
            return (nudge.target.button, nudge.target.action);
        }
        let button = [
            (HoldRight, Button::Right),
            (HoldMiddle, Button::Middle),
            (HoldBack, Button::Back),
            (HoldForward, Button::Forward),
        ]
        .into_iter()
        .find_map(|(command, button)| self.holding(command).then_some(button))
        .unwrap_or(overlay.button);
        let action = if self.holding(HoldDrag) {
            Action::Drag
        } else if self.holding(HoldMove) {
            Action::Move
        } else {
            overlay.action
        };
        (button, action)
    }

    fn holding(&self, command: Command) -> bool {
        self.config.bindings(command).iter().any(|binding| {
            self.held.contains(&binding.key)
                && binding.modifiers.iter().all(|key| self.held.contains(key))
        })
    }

    fn target(&self, overlay: &Overlay, point: Point) -> Target {
        let (button, action) = self.pending(overlay);
        Target {
            point,
            button,
            action,
            count: overlay.count,
        }
    }

    fn execute(&mut self, target: Target, key: Key, at_ms: u64, effects: &mut Vec<Effect>) {
        self.glide = None;
        self.pointer = target.point;
        effects.push(Effect::MoveTo(target.point));
        if let Some(button) = self.drag {
            if target.action != Action::Drag {
                self.drag = None;
                self.button_up(button, effects);
            }
        } else {
            match target.action {
                Action::Click if self.button_owners[target.button as usize] == 0 => {
                    effects.push(Effect::Click {
                        button: target.button,
                        count: target.count,
                        previous: 0,
                    });
                    if target.count < 3 {
                        self.series = Some(ClickSeries {
                            key,
                            target,
                            time: at_ms,
                        });
                    }
                    self.last = Some(target);
                    self.park(target.point, effects);
                }
                Action::Click => {}
                Action::Move => self.last = Some(target),
                Action::Drag => {
                    self.drag = Some(target.button);
                    self.button_down(target.button, effects);
                    // A cycled drag applies to the start, not the subsequent drop.
                    if let Some(overlay) = &mut self.overlay {
                        overlay.action = Action::Click;
                    }
                }
            }
        }
        if let Some(overlay) = &self.overlay {
            if overlay.continuous || self.drag.is_some() {
                self.reset_overlay(overlay.monitor, target.point);
                redraw(effects);
            } else {
                self.exit_mode(effects);
            }
        }
    }

    fn park(&mut self, point: Point, effects: &mut Vec<Effect>) {
        if self.config.behavior.hide_cursor_after_click
            && let Some(monitor) = self
                .monitors
                .iter()
                .find(|monitor| monitor.bounds.contains(point))
        {
            self.pointer = self
                .config
                .behavior
                .cursor_park
                .point(monitor.bounds, point);
            effects.push(Effect::MoveTo(self.pointer));
        }
    }

    fn exit_mode(&mut self, effects: &mut Vec<Effect>) {
        self.glide = None;
        if let Some(button) = self.drag.take() {
            self.button_up(button, effects);
        }
        if let Some(free) = self.free.take() {
            for key in free.active.keys() {
                if let Some(button) = self.key_buttons.remove(key) {
                    self.button_up(button, effects);
                }
            }
        }
        if self.overlay.take().is_some() {
            redraw(effects);
        }
    }

    fn button_down(&mut self, button: Button, effects: &mut Vec<Effect>) {
        let owners = &mut self.button_owners[button as usize];
        *owners += 1;
        if *owners == 1 {
            effects.push(Effect::Button { button, down: true });
        }
    }

    fn button_up(&mut self, button: Button, effects: &mut Vec<Effect>) {
        let owners = &mut self.button_owners[button as usize];
        *owners -= 1;
        if *owners == 0 {
            effects.push(Effect::Button {
                button,
                down: false,
            });
        }
    }
}

impl Free {
    fn axis(&self, negative: Command, positive: Command) -> i32 {
        i32::from(self.active.values().any(|&command| command == positive))
            - i32::from(self.active.values().any(|&command| command == negative))
    }

    fn animating(&self) -> bool {
        self.vx.abs() > 0.05
            || self.vy.abs() > 0.05
            || self.active.values().any(|&command| {
                matches!(
                    command,
                    FreeUp
                        | FreeDown
                        | FreeLeft
                        | FreeRight
                        | ScrollUp
                        | ScrollDown
                        | ScrollLeft
                        | ScrollRight
                )
            })
    }

    fn busy(&self) -> bool {
        !self.active.is_empty()
    }
}

fn applicable(command: Command, mode: Mode) -> bool {
    if command.is_global_button() {
        return true;
    }
    match mode {
        Mode::Idle => matches!(command, Show | ToggleFree | Repeat),
        Mode::Overlay => matches!(
            command,
            Hide | Execute
                | Undo
                | Monitor
                | Settings
                | MoveOnly
                | CycleButton
                | CycleAction
                | CycleCount
                | Repeat
                | Continuous
                | NudgeUp
                | NudgeDown
                | NudgeLeft
                | NudgeRight
        ),
        Mode::Free => matches!(
            command,
            Hide | ToggleFree
                | FreeUp
                | FreeLeft
                | FreeDown
                | FreeRight
                | FreePrimary
                | FreeSecondary
                | FreeMiddle
                | FreeBack
                | FreeForward
                | FreeSpeed
                | FreeSlow
                | ScrollUp
                | ScrollDown
                | ScrollLeft
                | ScrollRight
                | StepUp
                | StepDown
                | StepLeft
                | StepRight
                | LargeUp
                | LargeDown
                | LargeLeft
                | LargeRight
        ),
    }
}

const HOLD_ACTIONS: [Command; 6] = [
    HoldRight,
    HoldMiddle,
    HoldBack,
    HoldForward,
    HoldMove,
    HoldDrag,
];

fn redraw(effects: &mut Vec<Effect>) {
    if !effects.contains(&Effect::Redraw) {
        effects.push(Effect::Redraw);
    }
}

fn take_whole(value: &mut f64) -> i32 {
    let integer = *value as i32;
    *value -= f64::from(integer);
    integer
}

fn scroll(x: i32, y: i32, effects: &mut Vec<Effect>) {
    if x != 0 || y != 0 {
        effects.push(Effect::Scroll { x, y });
    }
}
