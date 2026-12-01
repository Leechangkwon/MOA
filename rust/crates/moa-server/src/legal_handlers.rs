use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

use axum::extract::{Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use moa_web::html::escape_html;
use serde::Deserialize;

use crate::middleware::parse_design_prefs;
use crate::router::AppState;

#[derive(Deserialize)]
struct LegalEntry {
    version: String,
    file: String,
}

#[derive(Deserialize)]
struct LegalCatalog {
    privacy: Vec<LegalEntry>,
    terms: Vec<LegalEntry>,
}

fn asset_mtime(dir: &Path, file: &str) -> u64 {
    std::fs::metadata(dir.join(file))
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_legal_catalog(repo_root: &Path) -> Option<LegalCatalog> {
    let raw = std::fs::read_to_string(repo_root.join("config/legal.json")).ok()?;
    serde_json::from_str::<LegalCatalog>(&raw).ok()
}

fn render_legal_doc(
    state: &AppState,
    headers: &HeaderMap,
    doc: &str,
    requested_version: Option<&str>,
) -> Response {
    let Some(catalog) = load_legal_catalog(&state.config.repo_root) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "법적 문서 목록을 읽을 수 없습니다").into_response();
    };

    let entries = if doc == "terms" {
        &catalog.terms
    } else {
        &catalog.privacy
    };
    let Some(current) = entries.last() else {
        return (StatusCode::NOT_FOUND, "문서를 찾을 수 없습니다").into_response();
    };
    let selected = match requested_version {
        Some(v) => match entries.iter().find(|e| e.version == v) {
            Some(found) => found,
            None => return (StatusCode::NOT_FOUND, "찾을 수 없습니다").into_response(),
        },
        None => current,
    };

    let html_path = state.config.repo_root.join("content/legal").join(&selected.file);
    let Ok(legal_body) = std::fs::read_to_string(&html_path) else {
        return (StatusCode::NOT_FOUND, "문서 본문을 찾을 수 없습니다").into_response();
    };

    let label = if doc == "terms" { "이용약관" } else { "개인정보 처리방침" };
    let other_doc = if doc == "terms" { "privacy" } else { "terms" };
    let other_label = if other_doc == "privacy" {
        "<strong>개인정보 처리방침</strong>"
    } else {
        "이용약관"
    };
    let is_current = selected.version == current.version;
    let prefs = parse_design_prefs(headers, false);
    let app_css_v = asset_mtime(&state.config.public_assets_dir, "app.css");
    let fav_v = asset_mtime(&state.config.public_assets_dir, "moa-favicon.svg");
    let design_css_v = asset_mtime(&state.config.public_assets_dir, "design.css");
    let has_design_css = design_css_v > 0;

    let mut versions_html = String::new();
    if entries.len() > 1 {
        versions_html.push_str(r#"<nav class="wiki-meta" aria-label="판 목록"><span class="muted">판:</span> "#);
        for item in entries.iter().rev() {
            let v_esc = escape_html(&item.version);
            let cur_attr = if item.version == selected.version {
                r#" aria-current="page""#
            } else {
                ""
            };
            versions_html.push_str(&format!(
                r#"<a href="/tbox/{doc}?v={v_esc}"{cur_attr}>{v_esc}</a> "#
            ));
        }
        versions_html.push_str("</nav>");
    } else {
        versions_html.push_str(r#"<p class="wiki-meta muted">이전 판이 없습니다.</p>"#);
    }

    let current_banner = if !is_current {
        let cur_v = escape_html(&current.version);
        format!(r#"<p class="wiki-meta"><a href="/tbox/{doc}">지금 판(시행일 {cur_v}) 보기</a></p>"#)
    } else {
        String::new()
    };

    let design_link = if has_design_css {
        format!(r#"<link rel="stylesheet" href="/tbox/assets/design.css?v={design_css_v}">"#)
    } else {
        String::new()
    };
    let cur_privacy = if doc == "privacy" { r#" aria-current="page""# } else { "" };
    let cur_terms = if doc == "terms" { r#" aria-current="page""# } else { "" };
    let ver_esc = escape_html(&selected.version);
    let ver_note = if is_current { " · 지금 판입니다" } else { " · 이전 판입니다" };
    let design_attrs = prefs.html_attrs();

    let html = format!(
        r##"<!doctype html>
<html lang="ko"{design_attrs}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{label} · 모아</title>
<link rel="icon" type="image/svg+xml" href="/tbox/assets/moa-favicon.svg?v={fav_v}">
<link rel="stylesheet" href="/tbox/assets/app.css?v={app_css_v}">
{design_link}
</head>
<body class="moa-site" data-legal-doc="{doc}">
<a class="skip" href="#legal-main">본문으로 건너뛰기</a>
<header class="moa-nav"><a class="moa-logo" href="/"><span class="moa-wordmark"><span class="moa-wordmark-badge" aria-hidden="true">m</span>모아</span><span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a><nav aria-label="약관과 방침"><a href="/tbox/privacy"{cur_privacy}><strong>개인정보 처리방침</strong></a><a href="/tbox/terms"{cur_terms}>이용약관</a><a href="/">모아 홈</a></nav></header>
<main id="legal-main" class="moa-member-main">
<article class="wiki-article" aria-labelledby="legal-title">
<header class="wiki-head">
<h1 class="wiki-title" id="legal-title">{label}</h1>
<p class="wiki-summary">시행일 <span data-legal-version>{ver_esc}</span>{ver_note}</p>
{current_banner}
{versions_html}
</header>
{legal_body}
<p class="wiki-meta"><a href="/tbox/{other_doc}">{other_label} 보기</a></p>
</article>
</main>
<footer class="moa-footer"><a class="moa-logo" href="/"><span class="moa-wordmark"><span class="moa-wordmark-badge" aria-hidden="true">m</span>모아</span><span>moa</span></a><p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p></footer>
</body>
</html>"##
    );

    let mut res = (StatusCode::OK, Html(html)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn get_privacy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    render_legal_doc(&state, &headers, "privacy", q.get("v").map(String::as_str))
}

pub async fn get_terms(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    render_legal_doc(&state, &headers, "terms", q.get("v").map(String::as_str))
}

pub async fn redirect_privacy() -> Redirect {
    Redirect::permanent("/tbox/privacy")
}

pub async fn redirect_terms() -> Redirect {
    Redirect::permanent("/tbox/terms")
}

pub async fn get_webmanifest(State(state): State<AppState>) -> Response {
    let v192 = asset_mtime(&state.config.public_assets_dir, "qaredi-icon-192.png");
    let v512 = asset_mtime(&state.config.public_assets_dir, "qaredi-icon-512.png");
    let id_url = format!("{}/", state.config.app_url.trim_end_matches('/'));
    let manifest = serde_json::json!({
        "id": id_url,
        "name": "모아",
        "short_name": "모아",
        "description": "우리 회사의 일과 자료를 한곳에 모아.",
        "lang": "ko",
        "dir": "ltr",
        "start_url": "/",
        "scope": "/",
        "display": "standalone",
        "icons": [
            {
                "src": format!("/tbox/assets/qaredi-icon-192.png?v={v192}"),
                "sizes": "192x192",
                "type": "image/png",
                "purpose": "any"
            },
            {
                "src": format!("/tbox/assets/qaredi-icon-512.png?v={v512}"),
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "any"
            }
        ]
    });

    let body = serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string());
    let mut res = (StatusCode::OK, body).into_response();
    let headers = res.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/manifest+json; charset=utf-8"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}
