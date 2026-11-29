use crate::Result;
use std::{net::SocketAddr, time::Duration};
use tiny_http::{Header, Method, Request, Response, Server};

const IDLE_TIMEOUT: Duration = Duration::from_secs(3 * 60);

pub type Reply = (u16, &'static str, String);

pub fn run(announce: bool, mut route: impl FnMut(&str, &mut Request) -> Reply) -> Result<()> {
    let server =
        Server::http(SocketAddr::from(([127, 0, 0, 1], 0))).map_err(|error| error.to_string())?;
    let address = server.server_addr().to_string();
    let origin = format!("http://{address}");
    let mut entropy = [0; 24];
    getrandom::fill(&mut entropy)
        .map_err(|error| format!("could not generate a local session: {error}"))?;
    let token: String = entropy.iter().map(|byte| format!("{byte:02x}")).collect();
    let prefix = format!("/{token}/");
    let url = format!("{origin}{prefix}");
    if announce {
        println!("{url}");
    }
    open::that_detached(url)?;

    // Pages ping `alive` every minute; stop soon after the last tab closes so
    // the session URL does not stay usable for long.
    while let Some(mut request) = server.recv_timeout(IDLE_TIMEOUT)? {
        // The random path limits access to this session. Verify Host against
        // DNS rebinding and require a matching browser Origin on writes.
        let authorized = header(&request, "Host") == Some(address.as_str())
            && (request.method() == &Method::Get
                || (request.method() == &Method::Post
                    && header(&request, "Origin") == Some(origin.as_str())
                    && header(&request, "Content-Type") == Some("application/json")));
        let (status, kind, body) = if authorized {
            if let Some(path) = request.url().strip_prefix(&prefix).map(str::to_owned) {
                if path == "alive" && request.method() == &Method::Get {
                    (204, "text/plain", String::new())
                } else {
                    route(&path, &mut request)
                }
            } else {
                not_found()
            }
        } else {
            (403, "text/plain", "Access denied".into())
        };
        let mut response = Response::from_string(body).with_status_code(status);
        for (key, value) in [
            ("Content-Type", kind),
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            ("X-Content-Type-Options", "nosniff"),
            (
                "Content-Security-Policy",
                "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
            ),
        ] {
            response.add_header(Header::from_bytes(key, value).expect("static HTTP header"));
        }
        let _ = request.respond(response);
    }
    Ok(())
}

pub fn not_found() -> Reply {
    (404, "text/plain", "Not found".into())
}

pub fn json(response: Result<String>) -> Reply {
    match response {
        Ok(body) => (200, "application/json", body),
        Err(error) => (500, "text/plain; charset=utf-8", error.to_string()),
    }
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv(name))
        .map(|header| header.value.as_str())
}
