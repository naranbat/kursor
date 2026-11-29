use crate::{geometry::Edge, key::Key};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
};

macro_rules! commands {
    ($($variant:ident => $name:literal: $default:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
        pub enum Command {
            $(#[serde(rename = $name)] $variant),+
        }

        impl Command {
            const DEFAULTS: &[(Self, &str)] = &[$((Self::$variant, $default)),+];

            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
        }
    }
}

commands! {
    Show => "show_overlay": "ShiftLeft tap",
    Hide => "hide_overlay": "Escape",
    Execute => "execute_action": "Space",
    Undo => "undo_selection": "Backspace",
    Monitor => "next_monitor": "ShiftLeft tap, ShiftRight tap",
    Settings => "open_config": "Tab",
    MoveOnly => "move_only": "AltLeft tap",
    HoldRight => "hold_right_button": "ShiftRight",
    HoldMiddle => "hold_middle_button": "",
    HoldBack => "hold_back_button": "",
    HoldForward => "hold_forward_button": "",
    HoldMove => "hold_move": "",
    HoldDrag => "hold_drag": "AltLeft",
    CycleButton => "cycle_button": "",
    CycleAction => "cycle_action": "",
    CycleCount => "cycle_click_count": "",
    Repeat => "repeat_action": "",
    Continuous => "toggle_continuous": "",
    NudgeUp => "nudge_up": "ArrowUp",
    NudgeDown => "nudge_down": "ArrowDown",
    NudgeLeft => "nudge_left": "ArrowLeft",
    NudgeRight => "nudge_right": "ArrowRight",
    FineNudge => "hold_fine_nudge": "CtrlLeft, CtrlRight",
    ToggleFree => "toggle_free_mode": "CtrlLeft tap",
    FreeUp => "free_move_up": "I",
    FreeLeft => "free_move_left": "J",
    FreeDown => "free_move_down": "K",
    FreeRight => "free_move_right": "L",
    FreePrimary => "free_left_button": "Space",
    FreeSecondary => "free_right_button": "R",
    FreeMiddle => "free_middle_button": "E",
    FreeBack => "free_back_button": "Q",
    FreeForward => "free_forward_button": "W",
    FreeSpeed => "free_speed_up": "S, D, F",
    FreeSlow => "free_slow_down": "A",
    ScrollUp => "free_scroll_up": "M",
    ScrollDown => "free_scroll_down": "Comma",
    ScrollLeft => "free_scroll_left": "Period",
    ScrollRight => "free_scroll_right": "Slash",
    StepUp => "free_step_up": "",
    StepDown => "free_step_down": "",
    StepLeft => "free_step_left": "",
    StepRight => "free_step_right": "",
    LargeUp => "free_large_step_up": "",
    LargeDown => "free_large_step_down": "",
    LargeLeft => "free_large_step_left": "",
    LargeRight => "free_large_step_right": "",
    GlobalPrimary => "global_left_button": "",
    GlobalSecondary => "global_right_button": "",
    GlobalMiddle => "global_middle_button": "",
    GlobalBack => "global_back_button": "",
    GlobalForward => "global_forward_button": "",
}

impl Command {
    pub fn is_global_button(self) -> bool {
        matches!(
            self,
            Self::GlobalPrimary
                | Self::GlobalSecondary
                | Self::GlobalMiddle
                | Self::GlobalBack
                | Self::GlobalForward
        )
    }
}

#[derive(Clone, Debug)]
pub struct Binding {
    pub key: Key,
    pub modifiers: Vec<Key>,
    /// 0 for a normal press, 1–3 for taps.
    pub taps: u8,
}

impl Binding {
    fn parse(binding: &str) -> Option<Self> {
        let lower = binding.trim().to_ascii_lowercase();
        let (chord, taps) = [(" triple tap", 3), (" double tap", 2), (" tap", 1)]
            .into_iter()
            .find_map(|(suffix, count)| lower.strip_suffix(suffix).map(|chord| (chord, count)))
            .unwrap_or((&lower, 0));
        let mut keys = chord
            .split('+')
            .map(Key::parse)
            .collect::<Option<Vec<_>>>()?;
        let key = keys.pop()?;
        let unique: BTreeSet<_> = keys.iter().copied().collect();
        if unique.len() != keys.len()
            || keys.contains(&key)
            || keys.iter().any(|key| !key.is_modifier())
        {
            return None;
        }
        Some(Self {
            key,
            modifiers: keys,
            taps,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub grids: Vec<Grid>,
    pub monitors: Monitors,
    pub behavior: Behavior,
    pub style: Style,
    pub keymap: BTreeMap<Command, Vec<Binding>>,
}

#[derive(Clone, Debug)]
pub struct Grid {
    pub name: String,
    pub level1: Layer,
    pub level2: Layer,
    pub subgrid: Layer,
    pub nudge: Nudge,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub cols: u16,
    pub rows: u16,
    pub keys: Vec<(Key, char)>,
}

impl Layer {
    pub fn index(&self, key: Key) -> Option<usize> {
        self.keys
            .iter()
            .position(|&(candidate, _)| candidate == key)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct GridFile {
    name: String,
    level1: Option<LayerFile>,
    level2: Option<LayerFile>,
    subgrid: Option<LayerFile>,
    nudge: Nudge,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerFile {
    cols: u16,
    rows: u16,
    keys: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Nudge {
    pub enabled: bool,
    pub per_cell: u16,
}

impl Default for Nudge {
    fn default() -> Self {
        Self {
            enabled: true,
            per_cell: 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorMode {
    #[default]
    Auto,
    Single,
    Custom,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Monitors {
    pub mode: MonitorMode,
    pub mapping: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "DepthValue", into = "DepthValue")]
pub enum ActionLevel {
    First,
    Second,
    #[default]
    Subgrid,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(untagged)]
enum DepthValue {
    Number(u8),
    Text(String),
}

impl TryFrom<DepthValue> for ActionLevel {
    type Error = &'static str;

    fn try_from(depth: DepthValue) -> Result<Self, Self::Error> {
        match depth {
            DepthValue::Number(1) => Ok(Self::First),
            DepthValue::Number(2) => Ok(Self::Second),
            DepthValue::Text(value) if value == "subgrid" => Ok(Self::Subgrid),
            _ => Err("expected 1, 2, or subgrid"),
        }
    }
}

impl From<ActionLevel> for DepthValue {
    fn from(depth: ActionLevel) -> Self {
        match depth {
            ActionLevel::First => Self::Number(1),
            ActionLevel::Second => Self::Number(2),
            ActionLevel::Subgrid => Self::Text("subgrid".into()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Behavior {
    pub tap_threshold_ms: u64,
    pub multi_click_threshold_ms: u64,
    pub move_duration_ms: u64,
    pub action_level: ActionLevel,
    pub continuous: bool,
    pub follow_cursor: bool,
    pub hide_cursor_after_click: bool,
    pub cursor_park: Edge,
    pub free_mode: FreeBehavior,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            tap_threshold_ms: 200,
            multi_click_threshold_ms: 400,
            move_duration_ms: 80,
            action_level: ActionLevel::Subgrid,
            continuous: false,
            follow_cursor: false,
            hide_cursor_after_click: false,
            cursor_park: Edge::BottomRight,
            free_mode: FreeBehavior::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FreeBehavior {
    pub base_speed_px: f64,
    pub speed_multiplier: f64,
    pub easing: f64,
    pub wheel_speed: u16,
    pub scroll_step: u16,
    pub scroll_large_step: u16,
    pub auto_off_s: u64,
}

impl Default for FreeBehavior {
    fn default() -> Self {
        Self {
            base_speed_px: 8.0,
            speed_multiplier: 2.5,
            easing: 0.2,
            wheel_speed: 4,
            scroll_step: 3,
            scroll_large_step: 12,
            auto_off_s: 10,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GridLines {
    Lines,
    Dots,
    None,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub opacity: f64,
    pub font: String,
    pub font_size: u16,
    pub highlight_color: String,
    pub background_color: String,
    pub text_color: String,
    pub click_color: String,
    pub alternate_click_color: String,
    pub move_color: String,
    pub drag_color: String,
    pub grid_lines: GridLines,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            opacity: 0.85,
            font: "Inter".into(),
            font_size: 13,
            highlight_color: "#355378".into(),
            background_color: "#141c28".into(),
            text_color: "#ffffff".into(),
            click_color: "#84e1ad".into(),
            alternate_click_color: "#d9a4fc".into(),
            move_color: "#8fe0ff".into(),
            drag_color: "#ffc880".into(),
            grid_lines: GridLines::Lines,
        }
    }
}

pub fn rgb(value: &str) -> Option<u32> {
    let hex = value.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ConfigFile {
    version: u16,
    grids: Vec<GridFile>,
    monitors: Monitors,
    behavior: Behavior,
    style: Style,
    keymap: BTreeMap<Command, String>,
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self {
            version: 1,
            grids: Vec::new(),
            monitors: Monitors::default(),
            behavior: Behavior::default(),
            style: Style::default(),
            keymap: BTreeMap::new(),
        }
    }
}

const LETTERS: &str = "QWERTYUIOPASDFGHJKLZXCVBNM";
const SUBGRID: &str = "QWERTASDFGZXCVB";

impl Config {
    pub fn parse(yaml: &str) -> Result<Self, String> {
        let mut file: ConfigFile =
            serde_path_to_error::deserialize(serde_yaml_ng::Deserializer::from_str(yaml))
                .map_err(|err| err.to_string())?;
        if file.version != 1 {
            return Err("version: expected 1".into());
        }
        if file.grids.is_empty() {
            file.grids = ["landscape", "portrait"]
                .map(|name| GridFile {
                    name: name.into(),
                    ..GridFile::default()
                })
                .into();
        }

        let mut grids = Vec::new();
        for (i, grid) in file.grids.into_iter().enumerate() {
            if grid.name.trim().is_empty()
                || grids
                    .iter()
                    .any(|previous: &Grid| previous.name == grid.name)
            {
                return Err(format!(
                    "grids[{i}].name: expected a unique, non-empty name"
                ));
            }
            if !(1..=100).contains(&grid.nudge.per_cell) {
                return Err(format!("grids[{i}].nudge.per_cell: expected 1–100"));
            }
            let portrait = grid.name == "portrait";
            let (cols, rows) = if portrait { (13, 2) } else { (26, 1) };
            let layer = |name, value, cols, rows, keys| {
                parse_layer(value, cols, rows, keys)
                    .map_err(|error| format!("grids[{i}].{name}.{error}"))
            };
            grids.push(Grid {
                name: grid.name,
                level1: layer("level1", grid.level1, cols, rows, LETTERS)?,
                level2: layer("level2", grid.level2, 1, 26, LETTERS)?,
                subgrid: layer("subgrid", grid.subgrid, 5, 3, SUBGRID)?,
                nudge: grid.nudge,
            });
        }
        for (monitor, grid) in &file.monitors.mapping {
            if !grids.iter().any(|candidate| &candidate.name == grid) {
                return Err(format!("monitors.mapping.{monitor}: unknown grid {grid:?}"));
            }
        }
        file.behavior.validate()?;
        file.style.validate()?;

        let mut keymap = BTreeMap::new();
        for (command, default) in default_bindings() {
            let raw = file
                .keymap
                .get(&command)
                .map(String::as_str)
                .unwrap_or(default);
            let mut bindings = Vec::new();
            if !raw.trim().is_empty() {
                let parts = if raw.trim() == "," {
                    vec![raw]
                } else {
                    raw.split(',').collect()
                };
                for part in parts {
                    let binding = Binding::parse(part).ok_or_else(|| {
                        format!("keymap.{}: invalid binding {part:?}", command.name())
                    })?;
                    if requires_press(command) && binding.taps != 0 {
                        return Err(format!(
                            "keymap.{}: expected a press or chord",
                            command.name()
                        ));
                    }
                    bindings.push(binding);
                }
            }
            keymap.insert(command, bindings);
        }
        Ok(Self {
            grids,
            monitors: file.monitors,
            behavior: file.behavior,
            style: file.style,
            keymap,
        })
    }

    pub fn bindings(&self, command: Command) -> &[Binding] {
        &self.keymap[&command]
    }

    pub fn grid_for(&self, monitor: &crate::geometry::Monitor) -> usize {
        let name = match self.monitors.mode {
            MonitorMode::Auto if monitor.bounds.height > monitor.bounds.width => Some("portrait"),
            MonitorMode::Auto => Some("landscape"),
            MonitorMode::Custom => self.monitors.mapping.get(&monitor.id).map(String::as_str),
            MonitorMode::Single => None,
        };
        name.and_then(|name| self.grids.iter().position(|grid| grid.name == name))
            .unwrap_or(0)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::parse("version: 1").expect("built-in config is valid")
    }
}

fn parse_layer(
    layer: Option<LayerFile>,
    cols: u16,
    rows: u16,
    defaults: &str,
) -> Result<Layer, String> {
    let layer = layer.unwrap_or(LayerFile {
        cols,
        rows,
        keys: None,
    });
    let cells = usize::from(layer.cols) * usize::from(layer.rows);
    if !(1..=94).contains(&cells) {
        return Err("cols/rows: expected 1–94 cells".into());
    }
    let keys = layer
        .keys
        .unwrap_or_else(|| defaults.chars().take(cells).collect());
    if keys.chars().count() != cells {
        return Err(format!("keys: expected {cells} keys, one per cell"));
    }
    let mut unique = BTreeSet::new();
    let mut parsed = Vec::new();
    for label in keys.chars() {
        let key = Key::parse(&label.to_string())
            .filter(|&key| unique.insert(key))
            .ok_or_else(|| format!("keys: invalid or repeated label {label:?}"))?;
        parsed.push((key, label.to_ascii_uppercase()));
    }
    Ok(Layer {
        cols: layer.cols,
        rows: layer.rows,
        keys: parsed,
    })
}

fn requires_press(command: Command) -> bool {
    use Command::*;
    matches!(
        command,
        HoldRight
            | HoldMiddle
            | HoldBack
            | HoldForward
            | HoldMove
            | HoldDrag
            | FineNudge
            | NudgeUp
            | NudgeDown
            | NudgeLeft
            | NudgeRight
            | FreeUp
            | FreeDown
            | FreeLeft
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
    )
}

impl Behavior {
    fn validate(&self) -> Result<(), String> {
        for (field, valid) in [
            (
                "tap_threshold_ms",
                (1..=1500).contains(&self.tap_threshold_ms),
            ),
            (
                "multi_click_threshold_ms",
                (1..=1500).contains(&self.multi_click_threshold_ms),
            ),
            ("move_duration_ms", self.move_duration_ms <= 5000),
            (
                "free_mode.base_speed_px",
                (0.1..=200.0).contains(&self.free_mode.base_speed_px),
            ),
            (
                "free_mode.speed_multiplier",
                (1.0..=10.0).contains(&self.free_mode.speed_multiplier),
            ),
            (
                "free_mode.easing",
                (0.01..=1.0).contains(&self.free_mode.easing),
            ),
            (
                "free_mode.wheel_speed",
                (1..=100).contains(&self.free_mode.wheel_speed),
            ),
            (
                "free_mode.scroll_step",
                (1..=100).contains(&self.free_mode.scroll_step),
            ),
            (
                "free_mode.scroll_large_step",
                (1..=100).contains(&self.free_mode.scroll_large_step),
            ),
            ("free_mode.auto_off_s", self.free_mode.auto_off_s <= 86400),
        ] {
            if !valid {
                return Err(format!("behavior.{field}: value out of range"));
            }
        }
        Ok(())
    }
}

impl Style {
    fn validate(&self) -> Result<(), String> {
        if !(0.1..=1.0).contains(&self.opacity) {
            return Err("style.opacity: expected 0.1–1.0".into());
        }
        if !(6..=96).contains(&self.font_size) || self.font.trim().is_empty() {
            return Err("style.font/font_size: expected a name and size 6–96".into());
        }
        for (name, value) in [
            ("highlight_color", &self.highlight_color),
            ("background_color", &self.background_color),
            ("text_color", &self.text_color),
            ("click_color", &self.click_color),
            ("alternate_click_color", &self.alternate_click_color),
            ("move_color", &self.move_color),
            ("drag_color", &self.drag_color),
        ] {
            if rgb(value).is_none() {
                return Err(format!("style.{name}: expected #RRGGBB"));
            }
        }
        Ok(())
    }
}

fn default_bindings() -> impl Iterator<Item = (Command, &'static str)> {
    Command::DEFAULTS.iter().map(|&(command, binding)| {
        if cfg!(target_os = "macos") {
            use Command::*;
            (
                command,
                match command {
                    Show => "CommandLeft tap",
                    HoldRight => "CommandRight",
                    HoldDrag => "CommandLeft",
                    ToggleFree | MoveOnly => "OptionLeft tap",
                    _ => binding,
                },
            )
        } else {
            (command, binding)
        }
    })
}

pub fn default_yaml() -> String {
    let bindings: BTreeMap<_, _> = default_bindings().collect();
    format!(
        "# Physical QWERTY key names. Use Comma for the comma key and an empty string to unbind.\n\
         version: 1\n\
         grids:\n  - name: landscape\n    level1: {{ cols: 26, rows: 1, keys: \"{LETTERS}\" }}\n    \
         level2: {{ cols: 1, rows: 26, keys: \"{LETTERS}\" }}\n    subgrid: {{ cols: 5, rows: 3, keys: \"{SUBGRID}\" }}\n    \
         nudge: {{ enabled: true, per_cell: 4 }}\n  - name: portrait\n    level1: {{ cols: 13, rows: 2, keys: \"{LETTERS}\" }}\n    \
         level2: {{ cols: 1, rows: 26, keys: \"{LETTERS}\" }}\n    subgrid: {{ cols: 5, rows: 3, keys: \"{SUBGRID}\" }}\n    \
         nudge: {{ enabled: true, per_cell: 4 }}\n\
         monitors: {{ mode: auto, mapping: {{}} }}\nbehavior:\n{}style:\n{}keymap:\n{}",
        indented(&Behavior::default()),
        indented(&Style::default()),
        indented(&bindings),
    )
}

fn indented(value: &impl Serialize) -> String {
    serde_yaml_ng::to_string(value)
        .expect("built-in config is serializable")
        .lines()
        .map(|line| format!("  {line}\n"))
        .collect()
}

pub fn default_path() -> Result<PathBuf, String> {
    if cfg!(target_os = "windows") {
        return env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|base| base.join("Kursor/config.yaml"))
            .ok_or_else(|| "LOCALAPPDATA is not set".into());
    }
    if !cfg!(target_os = "macos")
        && let Some(base) = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    {
        return Ok(base.join("kursor/config.yaml"));
    }
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is not set")?;
    let suffix = if cfg!(target_os = "macos") {
        "Library/Application Support/Kursor/config.yaml"
    } else {
        ".config/kursor/config.yaml"
    };
    Ok(home.join(suffix))
}

pub fn load(path: &Path) -> Result<Config, String> {
    let yaml = fs::read_to_string(path).map_err(|error| error.to_string())?;
    Config::parse(&yaml)
}

pub fn create_default(path: &Path) -> std::io::Result<()> {
    use std::{
        fs::OpenOptions,
        io::{ErrorKind, Write},
    };
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    match OpenOptions::new().create_new(true).write(true).open(path) {
        Ok(mut file) => file.write_all(default_yaml().as_bytes()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}
