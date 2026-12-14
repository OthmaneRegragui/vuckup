use axum::http::header;
use axum::response::IntoResponse;

const INDEX_HTML: &str = include_str!("../../static/index.html");
const SOURCES_HTML: &str = include_str!("../../static/sources.html");
const SOURCE_HTML: &str = include_str!("../../static/source.html");
const VERSIONS_HTML: &str = include_str!("../../static/versions.html");
const SETTINGS_HTML: &str = include_str!("../../static/settings.html");
const LOGIN_HTML: &str = include_str!("../../static/login.html");
const HEAD_WIDGET: &str = include_str!("../../static/widgets/head.html");
const SIDEBAR_WIDGET: &str = include_str!("../../static/widgets/sidebar.html");
const ACCOUNT_WIDGET: &str = include_str!("../../static/widgets/account.html");
const FOOTER_WIDGET: &str = include_str!("../../static/widgets/footer.html");
const APP_CSS: &str = include_str!("../../static/app.css");
const APP_JS: &str = include_str!("../../static/app.js");
const ICON_SVG: &str = include_str!("../../static/icon.svg");

const HEAD_SLOT: &str = "<!-- widget:head -->";
const SIDEBAR_SLOT: &str = "<!-- widget:sidebar -->";
const ACCOUNT_SLOT: &str = "<!-- widget:account -->";
const FOOTER_SLOT: &str = "<!-- widget:footer -->";

/// Expand the shared page widgets. `active` names the nav entry to highlight:
/// `overview`, `sources`, or `settings` (or `login` for the standalone page).
fn render_page(body: &str, active: &str, title: &str) -> String {
    let nav_class = |name: &str| {
        if name == active {
            " class=\"active\""
        } else {
            ""
        }
    };
    let head = HEAD_WIDGET.replace("{{PAGE_TITLE}}", title);
    let sidebar = SIDEBAR_WIDGET
        .replace("{{NAV_OVERVIEW}}", nav_class("overview"))
        .replace("{{NAV_SOURCES}}", nav_class("sources"))
        .replace("{{NAV_SETTINGS}}", nav_class("settings"));

    body.replace(HEAD_SLOT, &head)
        .replace(SIDEBAR_SLOT, &sidebar)
        .replace(ACCOUNT_SLOT, ACCOUNT_WIDGET)
        .replace(FOOTER_SLOT, FOOTER_WIDGET)
}

fn html(body: String) -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        body,
    )
}

pub async fn index() -> impl IntoResponse {
    html(render_page(INDEX_HTML, "overview", "Overview · vuckup"))
}

pub async fn sources() -> impl IntoResponse {
    html(render_page(SOURCES_HTML, "sources", "Sources · vuckup"))
}

pub async fn source() -> impl IntoResponse {
    html(render_page(SOURCE_HTML, "sources", "Source · vuckup"))
}

pub async fn versions() -> impl IntoResponse {
    html(render_page(VERSIONS_HTML, "sources", "Versions · vuckup"))
}

pub async fn settings() -> impl IntoResponse {
    html(render_page(SETTINGS_HTML, "settings", "Settings · vuckup"))
}

pub async fn login() -> impl IntoResponse {
    html(render_page(LOGIN_HTML, "login", "Sign in · vuckup"))
}

pub async fn css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        APP_CSS,
    )
}

pub async fn js() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ],
        APP_JS,
    )
}

/// App icon, also used as the favicon and by the README.
pub async fn icon() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        ICON_SVG,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widgets_are_expanded_and_nav_is_marked() {
        let page = render_page(INDEX_HTML, "overview", "Overview · vuckup");
        assert!(page.contains("class=\"active\""));
        assert!(page.contains("Overview"));
        assert!(!page.contains("{{NAV_"));
        assert!(!page.contains(HEAD_SLOT));
        assert!(!page.contains(SIDEBAR_SLOT));
        assert!(!page.contains(ACCOUNT_SLOT));
        assert!(!page.contains(FOOTER_SLOT));
        assert!(page.contains("id=\"logout\""));
        assert!(page.contains("id=\"toasts\""));
        assert!(page.contains("/static/app.js"));
        assert!(page.contains("/static/icon.svg"));
    }

    #[test]
    fn each_widget_page_has_exactly_one_active_nav_entry() {
        for (body, active) in [
            (INDEX_HTML, "overview"),
            (SOURCES_HTML, "sources"),
            (SOURCE_HTML, "sources"),
            (VERSIONS_HTML, "sources"),
            (SETTINGS_HTML, "settings"),
        ] {
            let page = render_page(body, active, "Test · vuckup");
            assert_eq!(page.matches("class=\"active\"").count(), 1, "{active}");
        }
    }

    #[test]
    fn login_page_expands_without_a_sidebar() {
        let page = render_page(LOGIN_HTML, "login", "Sign in · vuckup");
        assert!(page.contains("id=\"login-form\""));
        assert!(!page.contains(SIDEBAR_SLOT));
        assert!(!page.contains(HEAD_SLOT));
        assert!(!page.contains(ACCOUNT_SLOT));
        assert!(!page.contains(FOOTER_SLOT));
        assert!(
            !page.contains("id=\"logout\""),
            "the login page has no sign-out control"
        );
    }
}
