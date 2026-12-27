//! Keeps other web pages out. A page from anywhere may open a socket to this computer, and a host name that an
//! attacker controls may point here, so neither the address nor the browser's rules are enough.

use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

fn local(authority: &str) -> bool {
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn allowed(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).map(|v| v.to_str().unwrap_or("?"));
    let origin = text(header::ORIGIN).is_none_or(|o| o.strip_prefix("http://").is_some_and(local));
    origin && text(header::HOST).is_some_and(local)
}

pub async fn only_local(request: Request, next: Next) -> Response {
    if allowed(request.headers()) { next.run(request).await } else { StatusCode::FORBIDDEN.into_response() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_pages_and_other_names_are_refused() {
        let check = |host: &str, origin: Option<&str>| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().unwrap());
            if let Some(origin) = origin {
                headers.insert(header::ORIGIN, origin.parse().unwrap());
            }
            allowed(&headers)
        };
        assert!(check("127.0.0.1:14210", None));
        assert!(check("localhost:1420", Some("http://localhost:1420")));
        assert!(check("[::1]:1420", Some("http://[::1]:1420")));
        assert!(!check("127.0.0.1:14210", Some("https://evil.example")));
        assert!(!check("127.0.0.1:14210", Some("http://127.0.0.1.evil.example")));
        assert!(!check("127.0.0.1:14210", Some("null")));
        assert!(!check("evil.example:14210", None));
    }
}
