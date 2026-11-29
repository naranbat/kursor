use kursor::{
    config::{GridLines, Layer, Style, rgb},
    engine::{Action, Button, OverlayView},
    geometry::{Point, Rect},
};

pub struct Label {
    pub bounds: Rect,
    pub text: String,
}

pub struct Scene {
    pub bounds: Rect,
    pub background: u32,
    pub foreground: u32,
    pub accent: u32,
    pub lines: GridLines,
    pub font_size: u16,
    pub opacity: f64,
    pub highlights: Vec<(Rect, u32)>,
    pub labels: Vec<Label>,
    pub cursor: Point,
    pub cursor_color: u32,
}

impl Scene {
    pub fn new(view: OverlayView<'_>, style: &Style) -> Self {
        let monitor = view.monitor.bounds;
        let bounds = Rect {
            x: 0,
            y: 0,
            ..monitor
        };
        let local = |rect: Rect| Rect {
            x: rect.x - monitor.x,
            y: rect.y - monitor.y,
            ..rect
        };
        let color = |value| rgb(value).expect("validated color");
        let accent = color(&style.highlight_color);
        let cursor_color = match (view.dragging, view.action, view.button) {
            (true, _, _) | (_, Action::Drag, _) => color(&style.drag_color),
            (_, Action::Move, _) => color(&style.move_color),
            (_, Action::Click, Button::Left) => color(&style.click_color),
            _ => color(&style.alternate_click_color),
        };
        let mut highlights = Vec::new();
        let mut labels = Vec::new();
        if let Some(first) = view.selected_first {
            let first = local(first);
            highlights.push((first, accent));
            if let Some(second) = view.selected_second {
                let second = local(second);
                highlights.push((second, color(&style.background_color)));
                labels.extend(layer_labels(second, view.subgrid));
            } else {
                labels.extend(layer_labels(first, view.second));
            }
        } else {
            for first in layer_labels(bounds, view.first) {
                for mut second in layer_labels(first.bounds, view.second) {
                    second.text.insert_str(0, &first.text);
                    labels.push(second);
                }
            }
        }
        Self {
            bounds,
            background: color(&style.background_color),
            foreground: color(&style.text_color),
            accent,
            lines: style.grid_lines,
            font_size: style.font_size,
            opacity: style.opacity,
            highlights,
            labels,
            cursor: Point {
                x: view.point.x - monitor.x,
                y: view.point.y - monitor.y,
            },
            cursor_color,
        }
    }
}

fn layer_labels(bounds: Rect, layer: &Layer) -> impl Iterator<Item = Label> + '_ {
    layer
        .keys
        .iter()
        .enumerate()
        .map(move |(index, &(_, key))| Label {
            bounds: bounds.cell(layer.cols, layer.rows, index),
            text: key.to_string(),
        })
}
