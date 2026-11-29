use crate::{Result, local_ui};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, io::Read};
use tiny_http::{Method, Request};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PointerEvent {
    kind: String,
    target: String,
    at: f64,
    x: i32,
    y: i32,
    screen_x: i32,
    screen_y: i32,
    button: Option<i16>,
    buttons: u16,
    count: i32,
    modifiers: [bool; 4],
    delta_x: f64,
    delta_y: f64,
    delta_mode: u32,
}

pub fn run() -> Result<()> {
    let mut log = VecDeque::new();
    local_ui::run(true, |route, request| match (request.method(), route) {
        (&Method::Get, "") => (
            200,
            "text/html; charset=utf-8",
            include_str!("test_target/index.html").into(),
        ),
        (&Method::Get, "shared.css") => (200, "text/css", include_str!("editor/editor.css").into()),
        (&Method::Get, "target.css") => (
            200,
            "text/css",
            include_str!("test_target/target.css").into(),
        ),
        (&Method::Get, "target.js") => (
            200,
            "text/javascript; charset=utf-8",
            include_str!("test_target/target.js").into(),
        ),
        (&Method::Get, "log") => local_ui::json(serde_json::to_string(&log).map_err(Into::into)),
        (&Method::Post, "log") => append(request, &mut log).map_or_else(
            |error| (400, "text/plain; charset=utf-8", error.to_string()),
            |()| (204, "text/plain", String::new()),
        ),
        (&Method::Post, "clear") => {
            log.clear();
            (204, "text/plain", String::new())
        }
        _ => local_ui::not_found(),
    })
}

fn append(request: &mut Request, log: &mut VecDeque<PointerEvent>) -> Result<()> {
    let mut body = Vec::new();
    request
        .as_reader()
        .take(256 * 1024 + 1)
        .read_to_end(&mut body)?;
    if body.len() > 256 * 1024 {
        return Err("event batch too large".into());
    }
    let events: Vec<PointerEvent> = serde_json::from_slice(&body)?;
    for event in events {
        if log.len() == 4096 {
            log.pop_front();
        }
        log.push_back(event);
    }
    Ok(())
}
