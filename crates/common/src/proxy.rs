//! A streaming HTTP forward: Pilot to an engine's app API, Tower to a device. Bodies stream both ways and are never held whole, so a
//! large upload costs no memory here.

use axum::{
    body::Body,
    extract::Request,
    http::{HeaderMap, HeaderName, HeaderValue},
    response::Response,
};

/// Headers about one hop of a connection, never passed on.
const HOP_BY_HOP: &[&str] =
    &["connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade", "host"];

fn end_to_end(headers: &HeaderMap) -> impl Iterator<Item = (&HeaderName, &HeaderValue)> {
    headers.iter().filter(|(name, _)| !HOP_BY_HOP.contains(&name.as_str()))
}

/// Removes the headers about one hop of a connection, before passing a request or answer on.
pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    for name in HOP_BY_HOP {
        headers.remove(*name);
    }
}

/// Sends `request` to `target` (a full URL, path and query included) with `set` replacing any header of the same name, and returns the
/// answer as it streams in.
pub async fn forward(
    client: &reqwest::Client,
    target: &str,
    request: Request,
    set: &[(HeaderName, HeaderValue)],
) -> Result<Response, reqwest::Error> {
    let (parts, body) = request.into_parts();
    let mut headers = HeaderMap::new();
    for (name, value) in end_to_end(&parts.headers) {
        headers.append(name, value.clone());
    }
    for (name, value) in set {
        headers.insert(name, value.clone());
    }
    let answer =
        client.request(parts.method, target).headers(headers).body(reqwest::Body::wrap_stream(body.into_data_stream())).send().await?;

    let mut response = Response::builder().status(answer.status());
    for (name, value) in end_to_end(answer.headers()) {
        response = response.header(name, value);
    }
    Ok(response.body(Body::from_stream(answer.bytes_stream())).expect("status and headers came from a valid response"))
}
