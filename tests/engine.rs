use kursor::{
    config::{self, Config},
    engine::{Action, Button, Effect, Engine, KeyEvent, Mode, Outcome},
    geometry::{Monitor, Point, Rect},
    key::Key,
};

fn desktop(settings: &str) -> Engine {
    let config = Config::parse(settings).unwrap();
    let displays = vec![
        Monitor {
            id: "landscape".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
        },
        Monitor {
            id: "portrait".into(),
            bounds: Rect {
                x: -1200,
                y: -250,
                width: 1200,
                height: 1920,
            },
        },
    ];
    Engine::new(config, displays, Point { x: 100, y: 100 })
}

fn event(engine: &mut Engine, key: &str, down: bool, at_ms: u64) -> Outcome {
    engine.key(KeyEvent {
        key: Key::parse(key).unwrap(),
        down,
        at_ms,
    })
}

fn tap(engine: &mut Engine, key: &str, at_ms: u64) -> Vec<Effect> {
    let mut effects = event(engine, key, true, at_ms).effects;
    effects.extend(event(engine, key, false, at_ms + 10).effects);
    effects
}

const SHOW: &str = if cfg!(target_os = "macos") {
    "CommandLeft"
} else {
    "ShiftLeft"
};
const FREE: &str = if cfg!(target_os = "macos") {
    "OptionLeft"
} else {
    "CtrlLeft"
};
const DRAG: &str = if cfg!(target_os = "macos") {
    "CommandLeft"
} else {
    "AltLeft"
};
const RIGHT: &str = if cfg!(target_os = "macos") {
    "CommandRight"
} else {
    "ShiftRight"
};

#[test]
fn taps_activate_without_consuming_normal_modifier_chords() {
    let mut engine = desktop("{}");
    assert!(!event(&mut engine, SHOW, true, 0).consumed);
    assert!(!event(&mut engine, SHOW, false, 300).consumed);
    assert_eq!(engine.mode(), Mode::Idle);
    event(&mut engine, SHOW, true, 400);
    assert!(!event(&mut engine, "Q", true, 410).consumed);
    assert!(!event(&mut engine, "Q", false, 420).consumed);
    event(&mut engine, SHOW, false, 430);
    assert_eq!(engine.mode(), Mode::Idle);
    assert_eq!(tap(&mut engine, SHOW, 500), [Effect::Redraw]);
    assert_eq!(engine.mode(), Mode::Overlay);
    assert!(event(&mut engine, "Escape", true, 520).consumed);
    assert_eq!(engine.mode(), Mode::Idle);
    assert!(
        event(&mut engine, "Escape", false, 530).consumed,
        "a consumed key owns its release"
    );
}

#[test]
fn geometry_undo_monitor_cycle_and_grid_priority() {
    let mut engine = desktop("keymap: { execute_action: 'Q, Space' }");
    tap(&mut engine, SHOW, 0);
    assert_eq!(
        engine.overlay_view().unwrap().point,
        Point { x: 1280, y: 720 }
    );
    tap(&mut engine, "Q", 20);
    assert_eq!(
        engine.overlay_view().unwrap().point,
        Point { x: 49, y: 720 }
    );
    tap(&mut engine, "Q", 40);
    assert_eq!(engine.overlay_view().unwrap().point, Point { x: 49, y: 27 });
    tap(&mut engine, "Backspace", 60);
    assert_eq!(
        engine.overlay_view().unwrap().point,
        Point { x: 49, y: 720 }
    );
    tap(&mut engine, "Backspace", 80);
    assert_eq!(
        engine.overlay_view().unwrap().point,
        Point { x: 1280, y: 720 }
    );
    tap(&mut engine, "ShiftLeft", 100);
    let view = engine.overlay_view().unwrap();
    assert_eq!(view.monitor.id, "portrait");
    assert_eq!((view.first.cols, view.first.rows), (13, 2));
    assert_eq!(view.point, Point { x: -600, y: 710 });
    let action = tap(&mut engine, "Space", 120);
    assert!(action.contains(&Effect::MoveTo(Point { x: -600, y: 710 })));
    assert!(action.contains(&Effect::Click {
        button: Button::Left,
        count: 1,
        previous: 0
    }));
}

#[test]
fn pinned_subgrid_target_supports_pixel_nudges_and_release_to_click() {
    let mut engine = desktop("{}");
    tap(&mut engine, SHOW, 0);
    tap(&mut engine, "Q", 20);
    tap(&mut engine, "Q", 40);
    event(&mut engine, RIGHT, true, 60);
    let pick = event(&mut engine, "Q", true, 70);
    assert!(pick.consumed);
    assert_eq!(pick.effects, [Effect::Redraw]);
    let before = engine.overlay_view().unwrap().point;
    tap(&mut engine, "ArrowRight", 80);
    assert_eq!(engine.overlay_view().unwrap().point.x, before.x + 5);
    event(&mut engine, "CtrlRight", true, 100);
    event(&mut engine, "ArrowLeft", true, 110);
    event(&mut engine, "ArrowLeft", true, 120); // physical autorepeat
    event(&mut engine, "ArrowLeft", false, 130);
    event(&mut engine, "CtrlRight", false, 140);
    event(&mut engine, RIGHT, false, 150);
    let out = event(&mut engine, "Q", false, 160);
    assert!(out.effects.contains(&Effect::MoveTo(Point {
        x: before.x + 3,
        y: before.y
    })));
    assert!(out.effects.contains(&Effect::Click {
        button: Button::Right,
        count: 1,
        previous: 0
    }));
    assert_eq!(engine.mode(), Mode::Idle);
}

#[test]
fn click_series_only_runs_within_threshold_and_preserves_previous_count() {
    let mut engine = desktop("{}");
    tap(&mut engine, SHOW, 0);
    let action = tap(&mut engine, "Space", 20);
    assert!(action.contains(&Effect::Click {
        button: Button::Left,
        count: 1,
        previous: 0
    }));
    let second = tap(&mut engine, "Space", 110);
    assert!(second.contains(&Effect::Click {
        button: Button::Left,
        count: 1,
        previous: 1
    }));
    let third = tap(&mut engine, "Space", 200);
    assert!(third.contains(&Effect::Click {
        button: Button::Left,
        count: 1,
        previous: 2
    }));
    assert!(!event(&mut engine, "Space", true, 220).consumed);
    event(&mut engine, "Space", false, 230);
    tap(&mut engine, SHOW, 250);
    tap(&mut engine, "Space", 270);
    assert!(!event(&mut engine, "Space", true, 700).consumed);
}

#[test]
fn drag_drops_on_next_target_or_when_input_is_interrupted() {
    let mut engine = desktop("{}");
    tap(&mut engine, SHOW, 0);
    event(&mut engine, DRAG, true, 20);
    let start = tap(&mut engine, "Space", 30);
    assert!(start.contains(&Effect::Button {
        button: Button::Left,
        down: true
    }));
    assert!(engine.overlay_view().unwrap().dragging);
    event(&mut engine, DRAG, false, 50);
    tap(&mut engine, "N", 60);
    let drop = tap(&mut engine, "Space", 80);
    assert!(drop.contains(&Effect::MoveTo(Point { x: 2412, y: 720 })));
    assert!(drop.contains(&Effect::Button {
        button: Button::Left,
        down: false
    }));
    assert_eq!(engine.mode(), Mode::Idle);

    tap(&mut engine, SHOW, 100);
    event(&mut engine, DRAG, true, 120);
    tap(&mut engine, "Space", 130);
    let interrupted = engine.input_interrupted();
    assert!(interrupted.contains(&Effect::Button {
        button: Button::Left,
        down: false
    }));
    assert!(engine.stop().is_empty());
    assert_eq!(engine.mode(), Mode::Idle);
}

#[test]
fn action_depth_continuous_and_move_only_are_independent() {
    let mut engine =
        desktop("behavior: { action_level: 1, continuous: true }\nkeymap: { cycle_action: F1 }");
    tap(&mut engine, SHOW, 0);
    tap(&mut engine, "F1", 20);
    assert_eq!(engine.overlay_view().unwrap().action, Action::Move);
    let action = tap(&mut engine, "Q", 40);
    assert_eq!(
        action,
        [Effect::MoveTo(Point { x: 49, y: 720 }), Effect::Redraw]
    );
    assert_eq!(engine.mode(), Mode::Overlay);
    assert!(engine.overlay_view().unwrap().selected_first.is_none());
}

#[test]
fn free_mode_moves_scrolls_and_releases_buttons_on_exit() {
    let mut engine = desktop("behavior: { free_mode: { auto_off_s: 1, easing: 1.0 } }");
    tap(&mut engine, FREE, 0);
    assert_eq!(engine.mode(), Mode::Free);
    assert!(event(&mut engine, "L", true, 20).consumed);
    assert_eq!(engine.tick(36), [Effect::MoveBy { x: 8, y: 0 }]);
    event(&mut engine, "S", true, 40);
    assert_eq!(engine.tick(52), [Effect::MoveBy { x: 20, y: 0 }]);
    event(&mut engine, "L", false, 60);
    event(&mut engine, "S", false, 61);
    assert_eq!(
        event(&mut engine, "M", true, 65).effects,
        [Effect::Scroll { x: 0, y: -1 }]
    );
    event(&mut engine, "M", false, 70);
    assert_eq!(
        event(&mut engine, "Q", true, 80).effects,
        [Effect::Button {
            button: Button::Back,
            down: true
        }]
    );
    engine.tick(1200);
    assert_eq!(
        engine.mode(),
        Mode::Free,
        "holding a button must not time out"
    );
    assert_eq!(
        event(&mut engine, "Q", false, 1300).effects,
        [Effect::Button {
            button: Button::Back,
            down: false
        }]
    );
    engine.tick(2300);
    assert_eq!(engine.mode(), Mode::Idle);
}

#[test]
fn chords_double_taps_and_alternatives_dispatch_in_context() {
    let mut engine = desktop(
        "keymap:\n  show_overlay: 'CtrlRight+F2 double tap, F3'\n  global_middle_button: F8\n",
    );
    assert!(!event(&mut engine, "F2", true, 0).consumed);
    event(&mut engine, "F2", false, 10);
    event(&mut engine, "CtrlRight", true, 20);
    tap(&mut engine, "F2", 30);
    assert_eq!(engine.mode(), Mode::Idle);
    tap(&mut engine, "F2", 90);
    assert_eq!(engine.mode(), Mode::Overlay);
    event(&mut engine, "CtrlRight", false, 120);
    tap(&mut engine, "Escape", 130);
    tap(&mut engine, "F3", 150);
    assert_eq!(engine.mode(), Mode::Overlay);
    tap(&mut engine, "Escape", 175);
    let press = event(&mut engine, "F8", true, 200);
    assert!(press.consumed);
    assert_eq!(
        press.effects,
        [Effect::Button {
            button: Button::Middle,
            down: true
        }]
    );
    assert_eq!(
        engine.reload(Config::default()),
        [Effect::Button {
            button: Button::Middle,
            down: false
        }]
    );
    assert!(event(&mut engine, "F8", false, 220).consumed);
    assert!(!event(&mut engine, "F8", true, 230).consumed);
}

#[test]
fn config_errors_name_the_invalid_field() {
    for (yaml, field) in [
        ("version: 9", "version"),
        (
            "behavior: { free_mode: { easing: 33.0 } }",
            "behavior.free_mode.easing",
        ),
        (
            "style: { highlight_color: orange }",
            "style.highlight_color",
        ),
        (
            "keymap: { show_overlay: 'NothingLikeAKey tap' }",
            "keymap.show_overlay",
        ),
        (
            "grids: [{name: tiny, level1: {cols: 2, rows: 1, keys: QQ}}]",
            "grids[0].level1.keys",
        ),
    ] {
        assert!(Config::parse(yaml).unwrap_err().contains(field));
    }
    assert!(Config::parse(&config::default_yaml()).is_ok());
}
