/// A physical key. Values match the standard Linux input key codes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Key(pub u16);

impl Key {
    pub const ESCAPE: Self = Self(1);
    pub const SHIFT_LEFT: Self = Self(42);
    pub const SHIFT_RIGHT: Self = Self(54);
    pub const CTRL_LEFT: Self = Self(29);
    pub const CTRL_RIGHT: Self = Self(97);
    pub const ALT_LEFT: Self = Self(56);
    pub const ALT_RIGHT: Self = Self(100);
    pub const SUPER_LEFT: Self = Self(125);
    pub const SUPER_RIGHT: Self = Self(126);

    pub fn parse(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        let alias = match name.as_str() {
            "ctrl" | "control" | "controlleft" => "ctrlleft",
            "controlright" => "ctrlright",
            "shift" => "shiftleft",
            "alt" | "option" | "optionleft" => "altleft",
            "optionright" => "altright",
            "cmd" | "command" | "commandleft" | "metaleft" | "winleft" => "superleft",
            "commandright" | "metaright" | "winright" => "superright",
            "esc" => "escape",
            "," => "comma",
            "." => "period",
            "/" => "slash",
            "-" => "minus",
            "=" => "equal",
            ";" => "semicolon",
            "'" => "quote",
            "[" => "bracketleft",
            "]" => "bracketright",
            "\\" => "backslash",
            "`" => "backquote",
            _ => &name,
        };
        NAMES
            .iter()
            .find_map(|(code, name)| (*name == alias).then_some(Self(*code)))
    }

    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            Self::SHIFT_LEFT
                | Self::SHIFT_RIGHT
                | Self::CTRL_LEFT
                | Self::CTRL_RIGHT
                | Self::ALT_LEFT
                | Self::ALT_RIGHT
                | Self::SUPER_LEFT
                | Self::SUPER_RIGHT
        )
    }
}

const NAMES: &[(u16, &str)] = &[
    (1, "escape"),
    (2, "1"),
    (3, "2"),
    (4, "3"),
    (5, "4"),
    (6, "5"),
    (7, "6"),
    (8, "7"),
    (9, "8"),
    (10, "9"),
    (11, "0"),
    (12, "minus"),
    (13, "equal"),
    (14, "backspace"),
    (15, "tab"),
    (16, "q"),
    (17, "w"),
    (18, "e"),
    (19, "r"),
    (20, "t"),
    (21, "y"),
    (22, "u"),
    (23, "i"),
    (24, "o"),
    (25, "p"),
    (26, "bracketleft"),
    (27, "bracketright"),
    (28, "enter"),
    (29, "ctrlleft"),
    (30, "a"),
    (31, "s"),
    (32, "d"),
    (33, "f"),
    (34, "g"),
    (35, "h"),
    (36, "j"),
    (37, "k"),
    (38, "l"),
    (39, "semicolon"),
    (40, "quote"),
    (41, "backquote"),
    (42, "shiftleft"),
    (43, "backslash"),
    (44, "z"),
    (45, "x"),
    (46, "c"),
    (47, "v"),
    (48, "b"),
    (49, "n"),
    (50, "m"),
    (51, "comma"),
    (52, "period"),
    (53, "slash"),
    (54, "shiftright"),
    (56, "altleft"),
    (57, "space"),
    (58, "capslock"),
    (59, "f1"),
    (60, "f2"),
    (61, "f3"),
    (62, "f4"),
    (63, "f5"),
    (64, "f6"),
    (65, "f7"),
    (66, "f8"),
    (67, "f9"),
    (68, "f10"),
    (87, "f11"),
    (88, "f12"),
    (97, "ctrlright"),
    (100, "altright"),
    (102, "home"),
    (103, "arrowup"),
    (104, "pageup"),
    (105, "arrowleft"),
    (106, "arrowright"),
    (107, "end"),
    (108, "arrowdown"),
    (109, "pagedown"),
    (110, "insert"),
    (111, "delete"),
    (125, "superleft"),
    (126, "superright"),
    (127, "contextmenu"),
];
