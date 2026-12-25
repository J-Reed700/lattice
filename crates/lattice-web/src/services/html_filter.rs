//! Shared HTML visibility and page-chrome filtering for web text extractors.
//!
//! Both the chat page reader (`web::page`) and the structured reference
//! extractor (`reference_text`) must strip hidden elements (a common vector for
//! prompt injection) and non-article page chrome consistently.

use scraper::ElementRef;

const NON_CONTENT_TAGS: &[&str] = &["script", "style", "noscript", "template", "svg", "iframe"];

const CHROME_LANDMARK_TAGS: &[&str] = &["nav", "footer", "aside"];

const BOILERPLATE_ROLES: &[&str] = &["banner", "complementary", "contentinfo", "navigation"];

const BOILERPLATE_TOKENS: &[&str] = &[
    "cookie-banner",
    "cookie-consent",
    "ad-slot",
    "advertisement",
    "newsletter-popup",
    "related-posts",
    "promo-banner",
    "sidebar",
    "nav-menu",
];

/// Whether an inline CSS `style` attribute hides its element from human readers.
///
/// Intentionally excludes `opacity: 0` so SSR pages with entrance animations
/// (for example Framer Motion `initial={{ opacity: 0 }}`) are not stripped.
pub(crate) fn has_hidden_style(style: &str) -> bool {
    for decl in style.split(';') {
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        let val = raw_val
            .trim()
            .to_ascii_lowercase()
            .trim_end_matches("!important")
            .trim()
            .to_owned();
        if (prop == "display" && val == "none")
            || (prop == "visibility" && val == "hidden")
            || (prop == "font-size" && matches!(val.as_str(), "0" | "0px" | "0em" | "0rem"))
        {
            return true;
        }
    }
    false
}

/// Whether `name` is a page-chrome landmark (`nav`, `footer`, `aside`).
///
/// Callers decide how aggressively to filter these: reference extraction skips
/// them outright, while chat reads skip their list/table chrome but keep
/// paragraphs and headings (such as `<aside>` documentation callouts and
/// article `<footer>` bylines).
pub(crate) fn is_chrome_landmark(name: &str) -> bool {
    CHROME_LANDMARK_TAGS.contains(&name)
}

/// Whether `element` is marked as boilerplate chrome via `role`, `class`, or `id`.
pub(crate) fn is_boilerplate_container(element: ElementRef<'_>) -> bool {
    let value = element.value();
    if let Some(role) = value.attr("role") {
        let role_lower = role.trim().to_ascii_lowercase();
        if BOILERPLATE_ROLES.contains(&role_lower.as_str()) {
            return true;
        }
    }
    for attr in ["class", "id"] {
        let Some(raw) = value.attr(attr) else {
            continue;
        };
        for token in raw.split(|c: char| c.is_whitespace() || c == ',') {
            if token.is_empty() {
                continue;
            }
            let lower = token.to_ascii_lowercase();
            if BOILERPLATE_TOKENS.contains(&lower.as_str()) {
                return true;
            }
        }
    }
    false
}

/// Whether `element` is non-content, hidden from human readers, or explicit
/// boilerplate chrome (excluding semantic landmarks like `<aside>`/`<footer>`
/// whose handling differs between chat and reference extraction).
pub(crate) fn is_hidden_or_non_content(element: ElementRef<'_>) -> bool {
    let value = element.value();
    if NON_CONTENT_TAGS.contains(&value.name()) {
        return true;
    }
    if value.attr("hidden").is_some() {
        return true;
    }
    if value
        .attr("aria-hidden")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
    {
        return true;
    }
    if value.attr("style").is_some_and(has_hidden_style) {
        return true;
    }
    is_boilerplate_container(element)
}

/// Collect visible descendant text from `element`, skipping any hidden or
/// non-content subtrees so injected instructions never leak through `element.text()`.
pub(crate) fn collect_visible_text(element: ElementRef<'_>, preserve_whitespace: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    collect_visible_parts(element, &mut parts);
    if preserve_whitespace {
        parts.concat().trim().to_string()
    } else {
        parts.join(" ").trim().to_string()
    }
}

fn collect_visible_parts(element: ElementRef<'_>, out: &mut Vec<String>) {
    for child in element.children() {
        if let Some(text) = child.value().as_text() {
            out.push(text.to_string());
        } else if let Some(child_el) = ElementRef::wrap(child) {
            if !is_hidden_or_non_content(child_el) {
                collect_visible_parts(child_el, out);
            }
        }
    }
}
