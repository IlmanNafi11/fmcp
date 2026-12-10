//! Embedded admin UI (plan 04): serves `ui/dist` from the binary.
//!
//! Only compiled with `--features embed-ui`. Routing contract:
//! - `GET /` → `303 /workspace`
//! - `GET /workspace{/*}` → embedded file when it exists (`assets/*`
//!   get immutable cache headers), else `index.html` (SPA fallback)
//! - unknown `/api/*` → JSON `not_found` (fallback never swallows API)
//!
//! `ui/dist` is resolved relative to the workspace root at compile time
//! (`../../ui/dist` from this crate). A missing dist fails the build
//! loudly here rather than shipping a binary with a broken UI.

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../ui/dist"]
struct UiAssets;

/// `GET /` → `/workspace` (the SPA base path).
pub async fn root() -> Redirect {
    Redirect::to("/workspace")
}

/// Serve a `/workspace/*` path: real embedded file when present,
/// otherwise the SPA shell (`index.html`).
pub async fn workspace(uri: axum::http::Uri) -> Response {
    let path = uri
        .path()
        .trim_start_matches("/workspace")
        .trim_start_matches('/');
    if path.is_empty() {
        return serve_file("index.html");
    }
    if let Some(file) = UiAssets::get(path) {
        let immutable = path.starts_with("assets/");
        return file_response(path, &file, immutable);
    }
    serve_file("index.html")
}

fn serve_file(name: &str) -> Response {
    match UiAssets::get(name) {
        Some(file) => file_response(name, &file, false),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "UI assets not embedded; rebuild with --features embed-ui after `npm run build` in ui/",
        )
            .into_response(),
    }
}

fn file_response(path: &str, file: &rust_embed::EmbeddedFile, immutable: bool) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, content_type(path).parse().unwrap());
    headers.insert(
        header::CACHE_CONTROL,
        if immutable {
            "public, max-age=31536000, immutable".parse().unwrap()
        } else {
            "no-cache".parse().unwrap()
        },
    );
    (StatusCode::OK, headers, file.data.clone()).into_response()
}

/// Minimal extension → media type for Vite output. Hand-rolled like the
/// session cookie: no mime crate for five known extensions.
fn content_type(path: &str) -> &'static str {
    if let Some(ext) = path.rsplit('.').next() {
        match ext {
            "html" => "text/html; charset=utf-8",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "svg" => "image/svg+xml",
            "json" => "application/json",
            "woff2" => "font/woff2",
            "woff" => "font/woff",
            "png" => "image/png",
            "ico" => "image/x-icon",
            _ => "application/octet-stream",
        }
    } else {
        "application/octet-stream"
    }
}
