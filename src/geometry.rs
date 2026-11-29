use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn center(self) -> Point {
        Point {
            x: self.x + (self.width / 2) as i32,
            y: self.y + (self.height / 2) as i32,
        }
    }

    pub fn contains(self, point: Point) -> bool {
        self.clamp(point) == point
    }

    pub fn clamp(self, point: Point) -> Point {
        Point {
            x: point
                .x
                .clamp(self.x, self.x + self.width.saturating_sub(1) as i32),
            y: point
                .y
                .clamp(self.y, self.y + self.height.saturating_sub(1) as i32),
        }
    }

    pub fn cell(self, cols: u16, rows: u16, index: usize) -> Self {
        let column = index as u32 % u32::from(cols);
        let row = index as u32 / u32::from(cols);
        let split = |size: u32, parts: u16, at: u32| {
            (u64::from(size) * u64::from(at) / u64::from(parts)) as u32
        };
        let x = split(self.width, cols, column).min(self.width.saturating_sub(1));
        let y = split(self.height, rows, row).min(self.height.saturating_sub(1));
        Self {
            x: self.x + x as i32,
            y: self.y + y as i32,
            width: (split(self.width, cols, column + 1) - x).max(1),
            height: (split(self.height, rows, row + 1) - y).max(1),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Monitor {
    pub id: String,
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Edge {
    pub fn point(self, bounds: Rect, from: Point) -> Point {
        let mut point = bounds.clamp(from);
        match self {
            Self::Left | Self::TopLeft | Self::BottomLeft => point.x = bounds.x,
            Self::Right | Self::TopRight | Self::BottomRight => {
                point.x = bounds.x + bounds.width.saturating_sub(1) as i32;
            }
            _ => {}
        }
        match self {
            Self::Top | Self::TopLeft | Self::TopRight => point.y = bounds.y,
            Self::Bottom | Self::BottomLeft | Self::BottomRight => {
                point.y = bounds.y + bounds.height.saturating_sub(1) as i32;
            }
            _ => {}
        }
        point
    }
}
