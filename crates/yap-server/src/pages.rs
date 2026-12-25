//! The settings page, the setup guide, the first-run checklist, the menu bar menu and the
//! note after an update, built into the binary. Plain HTML, CSS and JS:
//! no build step, nothing fetched from the internet.

use std::sync::LazyLock;

use axum::Router;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use yap_core::VERSION;

const HEADER: &str = include_str!("../assets/header.html");
const SETTINGS: &str = include_str!("../assets/settings.html");
const GUIDE: &str = include_str!("../assets/guide.html");
const WELCOME: &str = include_str!("../assets/welcome.html");
const MENU: &str = include_str!("../assets/menu.html");
const NOTE: &str = include_str!("../assets/note.html");

/// Pages share one header; the version is the binary's own.
fn page(body: &str) -> String {
    body.replace(
        "<!--header-->",
        &HEADER.replace("{{version}}", VERSION).replace('\n', "\n  "),
    )
}

static SETTINGS_PAGE: LazyLock<String> = LazyLock::new(|| page(SETTINGS));
static GUIDE_PAGE: LazyLock<String> = LazyLock::new(|| page(GUIDE));

/// Everything is ours: no outside scripts, styles, fonts or frames.
const POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data:; connect-src 'self'; font-src 'self'; frame-ancestors 'none'; \
base-uri 'none'; form-action 'none'";

fn serve(kind: &'static str, body: impl Into<axum::body::Body>) -> Response {
    let mut res = body.into().into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    // The binary is the version: after an update the page should change at once.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if kind.starts_with("text/html") {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(POLICY),
        );
    }
    res
}

const HTML: &str = "text/html; charset=utf-8";

macro_rules! asset {
    ($kind:expr, $path:literal) => {
        get(|| async { serve($kind, &include_bytes!(concat!("../assets/", $path))[..]) })
    };
}

pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/", get(|| async { serve(HTML, SETTINGS_PAGE.as_str()) }))
        .route("/guide", get(|| async { serve(HTML, GUIDE_PAGE.as_str()) }))
        .route("/welcome", get(|| async { serve(HTML, WELCOME) }))
        .route("/menu", get(|| async { serve(HTML, MENU) }))
        .route("/note", get(|| async { serve(HTML, NOTE) }))
        .route(
            "/assets/note.css",
            asset!("text/css; charset=utf-8", "note.css"),
        )
        .route(
            "/assets/note.js",
            asset!("text/javascript; charset=utf-8", "note.js"),
        )
        .route(
            "/assets/app.css",
            asset!("text/css; charset=utf-8", "app.css"),
        )
        .route(
            "/assets/settings.js",
            asset!("text/javascript; charset=utf-8", "settings.js"),
        )
        .route(
            "/assets/guide.js",
            asset!("text/javascript; charset=utf-8", "guide.js"),
        )
        .route(
            "/assets/welcome.js",
            asset!("text/javascript; charset=utf-8", "welcome.js"),
        )
        .route(
            "/assets/menu.js",
            asset!("text/javascript; charset=utf-8", "menu.js"),
        )
        .route(
            "/assets/fluid.js",
            asset!("text/javascript; charset=utf-8", "fluid.js"),
        )
        .route("/assets/mark.svg", asset!("image/svg+xml", "mark.svg"))
        .route(
            "/assets/fonts/Geist-Variable.woff2",
            asset!("font/woff2", "fonts/Geist-Variable.woff2"),
        )
        .route(
            "/assets/fonts/Allo-Variable.woff2",
            asset!("font/woff2", "fonts/Allo-Variable.woff2"),
        )
        .route(
            "/assets/fonts/GeistMono-Variable.woff2",
            asset!("font/woff2", "fonts/GeistMono-Variable.woff2"),
        )
}

/// The skill as a file, for "Open SKILL.md".
pub fn skill_file(text: String) -> Response {
    serve("text/plain; charset=utf-8", text)
}
