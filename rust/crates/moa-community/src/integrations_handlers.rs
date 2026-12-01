use std::fmt::Write as _;

use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sqlx::FromRow;
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write};
use moa_core::fetch_guard::{is_valid_fetch_host_format, parse_target};
use moa_core::security::csrf_token;
use moa_core::RequestContext;
use moa_web::assets::{asset_url, load_apps};
use moa_web::html::escape_html;
use moa_web::shell::{
    render_changelog_dialog, render_design_dialog, render_help_dialog, render_icon_templates,
    render_moa_icon, render_moa_wordmark, render_shell_tools_for_app,
};

use crate::authz::{MSG_BAD_REQUEST, MSG_FORBIDDEN, MSG_NOT_FOUND};
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_design_prefs, parse_pos_num,
    parse_uuid_str, require_community, sidebar_collapsed, to_page_user, CommunityState,
};
use crate::shared_sql::{community_authz, community_page_row, community_palette_css_version};

const ALLOWED_NOTIFICATION_KINDS: &[&str] = &[
    "mention",
    "comment_on_my_page",
    "reply",
    "verify_expired",
    "form_response",
    "handover",
    "recurring_created",
    "review_requested",
    "due_tomorrow",
    "automation_denied",
    "automation_disabled",
];

const CONNECTOR_PROP_TYPES: &[&str] = &[
    "text",
    "number",
    "checkbox",
    "url",
    "date",
    "select",
    "multi_select",
];

#[derive(Debug, Serialize, FromRow)]
struct MeMessengerHookRow {
    id: i64,
    name: String,
    is_active: bool,
    kinds: Vec<String>,
}

#[derive(Debug, FromRow)]
struct AdminMessengerHookRow {
    id: i64,
    name: String,
    url_host: String,
    is_active: bool,
    created_by: i64,
    created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct AdminConnectorRow {
    id: i64,
    public_id: Uuid,
    name: String,
    database_id: i64,
    database_uuid: Uuid,
    url_host: String,
    url_path: String,
    runner_user_id: i64,
    schedule: Value,
    field_map: Value,
    is_active: bool,
    created_by: i64,
    created_at: DateTime<Utc>,
    last_run_at: Option<DateTime<Utc>>,
    last_status: Option<String>,
}

#[derive(Debug, FromRow)]
struct DbLookupRow {
    id: i64,
    page_uuid: Uuid,
    schema: Value,
}

#[derive(Debug, Serialize, FromRow)]
struct GptTurnRow {
    id: i64,
    prompt: String,
    reply: String,
    created_at: DateTime<Utc>,
}

fn check_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    obj.keys().all(|k| allowed.contains(&k.as_str()))
}

fn is_disallowed_control(c: char, allow_newline: bool) -> bool {
    if allow_newline && c == '\n' {
        return false;
    }
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202F}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

fn clean_integration_name(val: Option<&Value>) -> Option<String> {
    let raw = val?.as_str()?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 50
        || raw.chars().any(|c| is_disallowed_control(c, false))
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Validates an outbound integration host/path pair against SSRF & URL allowlist rules
/// matching `Fetch::integrationHost` (`src/Fetch.php`) and `moa_core::fetch_guard`.
fn validate_integration_host(host: &str, path: &str) -> bool {
    if host.is_empty()
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.contains('?')
        || path.contains('#')
    {
        return false;
    }
    if host.len() < 2
        || !host.as_bytes()[0].is_ascii_alphanumeric()
        || !host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return false;
    }
    if !is_valid_fetch_host_format(host) {
        return false;
    }
    let full = format!("https://{host}{path}");
    matches!(parse_target(&full), Ok((parsed_host, _)) if parsed_host == host)
}

fn validate_recurring_schedule(schedule: &Value) -> Result<(), &'static str> {
    let Some(obj) = schedule.as_object() else {
        return Err("bad_trigger");
    };
    if !check_allowed_keys(obj, &["type", "freq", "weekday", "monthday", "time"]) {
        return Err("unknown_key");
    }
    if obj.get("type").and_then(Value::as_str) != Some("schedule") {
        return Err("bad_schedule");
    }
    let freq = obj
        .get("freq")
        .and_then(Value::as_str)
        .ok_or("bad_schedule")?;
    if !matches!(freq, "daily" | "weekly" | "monthly") {
        return Err("bad_schedule");
    }
    let time_str = obj
        .get("time")
        .and_then(Value::as_str)
        .ok_or("bad_schedule")?;
    let tb = time_str.as_bytes();
    let time_ok = tb.len() == 5
        && tb[2] == b':'
        && ((matches!(tb[0], b'0' | b'1') && tb[1].is_ascii_digit())
            || (tb[0] == b'2' && matches!(tb[1], b'0'..=b'3')))
        && matches!(tb[3], b'0'..=b'5')
        && tb[4] == b'0';
    if !time_ok {
        return Err("bad_schedule");
    }
    if freq == "weekly" {
        let wd = obj
            .get("weekday")
            .and_then(Value::as_i64)
            .ok_or("bad_weekday")?;
        if !(1..=7).contains(&wd) {
            return Err("bad_weekday");
        }
    } else if obj.contains_key("weekday") {
        return Err("bad_schedule");
    }
    if freq == "monthly" {
        match obj.get("monthday") {
            Some(Value::String(s)) if s == "last" => {}
            Some(v) => {
                let d = v.as_i64().ok_or("bad_monthday")?;
                if !(1..=28).contains(&d) {
                    return Err("bad_monthday");
                }
            }
            None => return Err("bad_monthday"),
        }
    } else if obj.contains_key("monthday") {
        return Err("bad_schedule");
    }
    Ok(())
}

fn is_valid_field_map_source(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn find_connector_prop_type<'a>(schema: &'a Value, key: &str) -> Option<&'a str> {
    let arr = schema.as_array()?;
    for item in arr {
        let obj = item.as_object()?;
        if obj.get("key").and_then(Value::as_str) == Some(key) {
            return obj.get("type").and_then(Value::as_str);
        }
    }
    None
}

#[cfg(unix)]
fn lookup_tbox_php_gid() -> Option<u32> {
    let raw = std::fs::read_to_string("/etc/group").ok()?;
    for line in raw.lines() {
        let mut parts = line.split(':');
        let Some(name) = parts.next() else {
            continue;
        };
        let _ = parts.next();
        let Some(gid_str) = parts.next() else {
            continue;
        };
        if name == "tbox-php" {
            return gid_str.parse::<u32>().ok();
        }
    }
    None
}

/// Checks whether a server-managed secret file exists under `/etc/tbox-v2/{hooks|connectors}/{id}.{url|key}`
/// with strict `0640` `root:tbox-php` permissions (`community_secret_configured`).
fn community_secret_configured(kind: &str, id: i64) -> bool {
    if !matches!(kind, "hooks" | "connectors") || id < 1 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ext = if kind == "hooks" { "url" } else { "key" };
        let path = format!("/etc/tbox-v2/{kind}/{id}.{ext}");
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return false;
        };
        let Some(expected_gid) = lookup_tbox_php_gid() else {
            return false;
        };
        let mode = meta.mode();
        meta.file_type().is_file()
            && meta.uid() == 0
            && meta.gid() == expected_gid
            && (mode & 0o777) == 0o640
            && (mode & 0o027) == 0
            && meta.len() > 0
            && meta.len() <= 4096
            && std::fs::File::open(&path).is_ok()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn integration_bad_request(reason: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": "연결 설정을 확인해 주세요",
            "reason": reason,
        })),
    )
        .into_response()
}

/// Renders the Community Integrations & Sharing settings page (`GET /community/integrations`).
pub async fn integrations_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /integrations",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let prefs = parse_design_prefs(&headers, session.user.high_contrast);
    let collapsed = sidebar_collapsed(&headers);
    let page_user = to_page_user(&session.user);
    let csrf = csrf_token(&session.session_id, &state.config.app_secret);

    let app_css = escape_html(&asset_url(&state.config.public_assets_dir, "app.css"));
    let comm_css = escape_html(&asset_url(
        &state.config.public_assets_dir,
        "community/community.css",
    ));
    let palette_ver = community_palette_css_version(state.db.pool())
        .await
        .unwrap_or_else(|_| "0".to_string());
    let palette_href = format!("/community/palette.css?v={palette_ver}");
    let app_js = escape_html(&asset_url(&state.config.public_assets_dir, "app.js"));
    let editor_js = escape_html(&asset_url(
        &state.config.public_assets_dir,
        "community/editor.js",
    ));

    let apps = load_apps(&state.config.repo_root);
    let mut rail_links = String::new();
    let mut mobile_links = String::new();
    for app in &apps {
        let active_attr = if app.key == "community" {
            r#" aria-current="page""#
        } else {
            ""
        };
        let path_esc = escape_html(&app.path);
        let name_esc = escape_html(&app.name);
        let desc_esc = escape_html(&app.desc);
        let icon_svg = render_moa_icon(&app.icon);
        let _ = write!(
            rail_links,
            r#"<a class="app-rail__item" href="{path_esc}" title="{name_esc} — {desc_esc}"{active_attr}>{icon_svg}<span class="app-rail__label">{name_esc}</span></a>"#
        );
        let _ = write!(
            mobile_links,
            r#"<a class="mobile-app-menu__item" href="{path_esc}"{active_attr}><span>{name_esc}</span><small>{desc_esc}</small></a>"#
        );
    }

    let shell_tools = render_shell_tools_for_app(
        &page_user,
        "community-home",
        "community",
        session.acting,
        &state.config.repo_root,
    );
    let design_dialog = render_design_dialog(&prefs);
    let help_dialog = render_help_dialog(Some("community-integrations"));
    let changelog_dialog =
        render_changelog_dialog(&state.config.repo_root, can_admin(&session.user.role));
    let icon_templates = render_icon_templates();
    let collapsed_attr = if collapsed {
        r#" data-sidebar-collapsed="1""#
    } else {
        ""
    };
    let can_write_attr = if can_community_write(&session.user.role) {
        "1"
    } else {
        "0"
    };
    let admin_attr = if can_admin(&session.user.role) {
        "1"
    } else {
        "0"
    };
    let wordmark = render_moa_wordmark();

    let html = format!(
        r##"<!doctype html>
<html lang="ko" data-theme="{}" data-theme-explicit="{}" data-contrast="{}" data-wordmark="{}" data-motion="{}"{collapsed_attr}>
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>공유·연동 설정 — 모아 업무</title>
  <meta name="csrf-token" content="{}">
  <link rel="stylesheet" href="{app_css}">
  <link rel="stylesheet" href="{palette_href}">
  <link rel="stylesheet" href="{comm_css}">
  <script defer src="{app_js}"></script>
  <script type="module" src="{editor_js}"></script>
</head>
<body class="community-body" data-app="community" data-area="work" data-help-key="community-integrations" data-can-write="{can_write_attr}" data-user-id="{}" data-user-role="{}">
  <a class="skip-link" href="#main-content">본문으로 건너뛰기</a>
  <div class="shell">
    <nav class="app-rail" aria-label="모아 앱">{rail_links}</nav>
    <header class="topbar">
      <div class="topbar__left">
        <button id="sidebar-toggle" class="btn btn--icon btn--quiet" type="button" aria-label="사이드바 접기/펼치기" aria-expanded="true"><span class="icon" data-icon="menu"></span></button>
        <a class="brand" href="/community/" aria-label="모아 업무 홈">{wordmark}</a>
        <div class="mobile-app-switcher">
          <button id="mobile-app-menu-btn" class="btn btn--quiet btn--small" type="button" aria-haspopup="menu" aria-expanded="false">모아 업무 ▾</button>
          <div id="mobile-app-menu" class="mobile-app-menu" role="menu" hidden>{mobile_links}</div>
        </div>
      </div>
      <div class="topbar__right">
        <button id="comm-search-btn" class="btn btn--quiet btn--small" type="button" aria-keyshortcuts="Control+k Meta+k"><span class="icon" data-icon="search"></span><span>검색</span></button>
        <button id="comm-notify-btn" class="btn btn--icon btn--quiet" type="button" aria-label="받은 알림" aria-haspopup="dialog" aria-controls="notify-dialog"><span class="icon" data-icon="bell"></span><span id="comm-notify-badge" class="badge badge--internal" hidden></span></button>
        {shell_tools}
      </div>
    </header>
    <aside id="comm-sidebar" class="sidebar" aria-label="업무 탐색">
      <div class="sidebar__section">
        <nav class="nav" aria-label="주요 메뉴">
          <a class="nav__item" href="/community/"><span>업무 홈</span></a>
          <a class="nav__item" href="/community/my-tasks"><span>내 작업</span></a>
          <a class="nav__item" href="/community/workspace"><span>문서 · 공간</span></a>
          <a class="nav__item" href="/community/suggestions"><span>내 제안</span></a>
          <a class="nav__item" href="/community/cafe"><span>우리 공간 · 카페</span></a>
        </nav>
      </div>
      <div id="nav-community-tree" class="sidebar__section"></div>
    </aside>
    <main id="main-content" class="main" tabindex="-1">
      <header class="page-head"><div class="page-head__text"><h1 class="page-head__title">공유·연동 설정</h1><p class="page-head__sub">모음과 권한 그룹을 정리하고, 공개 중인 페이지와 알림 연결을 관리합니다.</p></div></header>
      <div id="integrations-settings" data-admin="{admin_attr}"></div>
      <p id="msg" class="msg" role="alert" aria-live="polite"></p>
    </main>
  </div>
  {design_dialog}
  {help_dialog}
  {changelog_dialog}
  {icon_templates}
</body>
</html>"##,
        escape_html(prefs.theme.as_deref().unwrap_or("")),
        if prefs.theme.is_some() { "1" } else { "0" },
        if prefs.high_contrast { "high" } else { "normal" },
        escape_html(&prefs.wordmark),
        escape_html(&prefs.motion),
        escape_html(&csrf),
        session.user.id,
        escape_html(&session.user.role),
    );

    no_store_html(StatusCode::OK, html)
}

/// Lists available messenger webhook channels and the user's subscribed notification kinds
/// (`GET /community/api/me/messenger`).
pub async fn me_messenger_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/me/messenger",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let rows = match sqlx::query_as::<_, MeMessengerHookRow>(
        "SELECT h.id, h.name, h.is_active, COALESCE(m.kinds, '{}'::text[]) AS kinds \
           FROM community.messenger_hooks h \
           LEFT JOIN community.user_messenger m ON m.hook_id = h.id AND m.user_id = $1 \
          ORDER BY h.id",
    )
    .bind(session.user.id)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    (StatusCode::OK, Json(json!({ "hooks": rows }))).into_response()
}

/// Updates the current user's subscribed notification kinds for a messenger hook
/// (`PUT /community/api/me/messenger`).
pub async fn me_messenger_put(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "PUT /api/me/messenger",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(obj, &["hook_id", "kinds"]) {
        return bad_req(MSG_BAD_REQUEST);
    }

    let Some(hook_id) = obj.get("hook_id").and_then(Value::as_i64) else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(kinds_arr) = obj.get("kinds").and_then(Value::as_array) else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if kinds_arr.len() > 20 {
        return bad_req(MSG_BAD_REQUEST);
    }
    let mut kinds = Vec::new();
    for item in kinds_arr {
        let Some(k) = item.as_str() else {
            return bad_req(MSG_BAD_REQUEST);
        };
        if !ALLOWED_NOTIFICATION_KINDS.contains(&k) {
            return bad_req(MSG_BAD_REQUEST);
        }
        if !kinds.iter().any(|x: &String| x == k) {
            kinds.push(k.to_string());
        }
    }

    let pool = state.db.pool();
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community.messenger_hooks WHERE id = $1)",
    )
    .bind(hook_id)
    .fetch_one(pool)
    .await
    .unwrap_or(false);
    if !exists {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if sqlx::query(
        "INSERT INTO community.user_messenger (user_id, hook_id, kinds) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (user_id, hook_id) DO UPDATE SET kinds = EXCLUDED.kinds",
    )
    .bind(session.user.id)
    .bind(hook_id)
    .bind(&kinds)
    .execute(pool)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
}

/// Lists all messenger webhook configurations (`GET /community/api/admin/messenger-hooks`).
pub async fn admin_messenger_hooks_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/messenger-hooks",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let rows = match sqlx::query_as::<_, AdminMessengerHookRow>(
        "SELECT id, name, url_host, is_active, created_by, created_at \
           FROM community.messenger_hooks ORDER BY id",
    )
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let hooks: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "url_host": r.url_host,
                "is_active": r.is_active,
                "created_by": r.created_by,
                "created_at": r.created_at,
                "secret_configured": community_secret_configured("hooks", r.id),
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "hooks": hooks }))).into_response()
}

/// Creates a new messenger webhook configuration (`POST /community/api/admin/messenger-hooks`).
pub async fn admin_messenger_hooks_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/messenger-hooks",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    admin_messenger_hook_save(&state, &ctx, &session.user, None, body).await
}

/// Updates an existing messenger webhook configuration (`PATCH /community/api/admin/messenger-hooks/{num}`).
pub async fn admin_messenger_hooks_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(num_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "PATCH /api/admin/messenger-hooks/{num}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(hook_id) = parse_pos_num(&num_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    admin_messenger_hook_save(&state, &ctx, &session.user, Some(hook_id), body).await
}

async fn admin_messenger_hook_save(
    state: &CommunityState,
    ctx: &RequestContext,
    user: &moa_db::models::UserRow,
    existing_id: Option<i64>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(obj, &["name", "url_host", "is_active"]) {
        return bad_req(MSG_BAD_REQUEST);
    }

    let pool = state.db.pool();
    let old = match existing_id {
        Some(id) => {
            match sqlx::query_as::<_, AdminMessengerHookRow>(
                "SELECT id, name, url_host, is_active, created_by, created_at \
                   FROM community.messenger_hooks WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await
            {
                Ok(Some(r)) => Some(r),
                Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            }
        }
        None => None,
    };

    let name = match obj.get("name") {
        Some(v) => match clean_integration_name(Some(v)) {
            Some(n) => n,
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => match old.as_ref() {
            Some(r) => r.name.clone(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
    };

    let host = match obj.get("url_host") {
        Some(v) => match v.as_str() {
            Some(s) => s.to_string(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => match old.as_ref() {
            Some(r) => r.url_host.clone(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
    };
    if !validate_integration_host(&host, "/") {
        return bad_req(MSG_BAD_REQUEST);
    }

    let is_active = match obj.get("is_active") {
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => old.as_ref().is_some_and(|r| r.is_active),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let hook_id: i64 = match old {
        None => {
            match sqlx::query_scalar(
                "INSERT INTO community.messenger_hooks (name, url_host, is_active, created_by) \
                 VALUES ($1, $2, $3, $4) RETURNING id",
            )
            .bind(&name)
            .bind(&host)
            .bind(is_active)
            .bind(user.id)
            .fetch_one(&mut *tx)
            .await
            {
                Ok(id) => id,
                Err(_) => {
                    let _ = tx.rollback().await;
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
                }
            }
        }
        Some(prev) => {
            if sqlx::query(
                "UPDATE community.messenger_hooks SET name = $1, url_host = $2, is_active = $3 WHERE id = $4",
            )
            .bind(&name)
            .bind(&host)
            .bind(is_active)
            .bind(prev.id)
            .execute(&mut *tx)
            .await
            .is_err()
            {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            prev.id
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        state,
        ctx,
        Some(user),
        "integration.configure",
        Some("system"),
        Some(hook_id),
        None,
        "allow",
        None,
        Some(&json!({
            "purpose": "messenger",
            "host": host,
            "is_active": is_active,
        })),
        "메신저 연동 설정",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "id": hook_id,
            "secret_file_id": hook_id,
            "secret_configured": community_secret_configured("hooks", hook_id),
        })),
    )
        .into_response()
}

/// Lists all external data connectors (`GET /community/api/admin/connectors`).
pub async fn admin_connectors_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/connectors",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let rows = match sqlx::query_as::<_, AdminConnectorRow>(
        "SELECT c.id, c.public_id, c.name, c.database_id, d.public_id AS database_uuid, \
                c.url_host, c.url_path, c.runner_user_id, c.schedule, c.field_map, \
                c.is_active, c.created_by, c.created_at, c.last_run_at, c.last_status \
           FROM community.data_connectors c \
           JOIN community.databases d ON d.id = c.database_id \
          ORDER BY c.id",
    )
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let connectors: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "public_id": r.public_id,
                "name": r.name,
                "database_id": r.database_uuid,
                "url_host": r.url_host,
                "url_path": r.url_path,
                "runner_user_id": r.runner_user_id,
                "schedule": r.schedule,
                "field_map": r.field_map,
                "is_active": r.is_active,
                "created_by": r.created_by,
                "created_at": r.created_at,
                "last_run_at": r.last_run_at,
                "last_status": r.last_status,
                "secret_configured": community_secret_configured("connectors", r.id),
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "connectors": connectors }))).into_response()
}

/// Creates a new external data connector (`POST /community/api/admin/connectors`).
pub async fn admin_connectors_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/connectors",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    admin_connector_save(&state, &ctx, &session.user, None, body).await
}

/// Updates an existing external data connector (`PATCH /community/api/admin/connectors/{id}`).
pub async fn admin_connectors_patch(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "PATCH /api/admin/connectors/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(connector_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    admin_connector_save(&state, &ctx, &session.user, Some(connector_uuid), body).await
}

async fn admin_connector_save(
    state: &CommunityState,
    ctx: &RequestContext,
    user: &moa_db::models::UserRow,
    existing_uuid: Option<Uuid>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(
        obj,
        &[
            "name",
            "database_id",
            "url_host",
            "url_path",
            "schedule",
            "field_map",
            "is_active",
        ],
    ) {
        return bad_req(MSG_BAD_REQUEST);
    }

    let pool = state.db.pool();
    let old = match existing_uuid {
        Some(uuid) => {
            match sqlx::query_as::<_, AdminConnectorRow>(
                "SELECT c.id, c.public_id, c.name, c.database_id, d.public_id AS database_uuid, \
                        c.url_host, c.url_path, c.runner_user_id, c.schedule, c.field_map, \
                        c.is_active, c.created_by, c.created_at, c.last_run_at, c.last_status \
                   FROM community.data_connectors c \
                   JOIN community.databases d ON d.id = c.database_id \
                  WHERE c.public_id = $1",
            )
            .bind(uuid)
            .fetch_optional(pool)
            .await
            {
                Ok(Some(r)) => Some(r),
                Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            }
        }
        None => None,
    };

    let name = match obj.get("name") {
        Some(v) => match clean_integration_name(Some(v)) {
            Some(n) => n,
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => match old.as_ref() {
            Some(r) => r.name.clone(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
    };

    let host = match obj.get("url_host") {
        Some(v) => match v.as_str() {
            Some(s) => s.to_string(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => match old.as_ref() {
            Some(r) => r.url_host.clone(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
    };

    let path = match obj.get("url_path") {
        Some(v) => match v.as_str() {
            Some(s) => s.to_string(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => match old.as_ref() {
            Some(r) => r.url_path.clone(),
            None => return bad_req(MSG_BAD_REQUEST),
        },
    };

    if !validate_integration_host(&host, &path) {
        return bad_req(MSG_BAD_REQUEST);
    }

    let is_active = match obj.get("is_active") {
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return bad_req(MSG_BAD_REQUEST),
        },
        None => old.as_ref().is_some_and(|r| r.is_active),
    };

    let db_lookup = if let Some(db_val) = obj.get("database_id") {
        let Some(db_uuid) = db_val.as_str().and_then(parse_uuid_str) else {
            return integration_bad_request("database");
        };
        sqlx::query_as::<_, DbLookupRow>(
            "SELECT d.id, p.public_id AS page_uuid, d.schema \
               FROM community.databases d \
               JOIN community.pages p ON p.id = d.page_id \
              WHERE d.public_id = $1",
        )
        .bind(db_uuid)
        .fetch_optional(pool)
        .await
    } else if let Some(ref prev) = old {
        sqlx::query_as::<_, DbLookupRow>(
            "SELECT d.id, p.public_id AS page_uuid, d.schema \
               FROM community.databases d \
               JOIN community.pages p ON p.id = d.page_id \
              WHERE d.id = $1",
        )
        .bind(prev.database_id)
        .fetch_optional(pool)
        .await
    } else {
        return integration_bad_request("database");
    };

    let db_row = match db_lookup {
        Ok(Some(r)) => r,
        Ok(None) => return integration_bad_request("database"),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page = match community_page_row(pool, db_row.page_uuid, user).await {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if !community_authz::decide_page_change(user, &page).0 {
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if let Some(ref prev) = old {
        if prev.database_id != db_row.id {
            return integration_bad_request("database_immutable");
        }
    }

    let schedule = match obj.get("schedule") {
        Some(v) => v.clone(),
        None => match old.as_ref() {
            Some(r) => r.schedule.clone(),
            None => return integration_bad_request("shape"),
        },
    };
    if let Err(reason) = validate_recurring_schedule(&schedule) {
        return integration_bad_request(reason);
    }

    let field_map = match obj.get("field_map") {
        Some(v) => v.clone(),
        None => match old.as_ref() {
            Some(r) => r.field_map.clone(),
            None => return integration_bad_request("shape"),
        },
    };
    let Some(fmap) = field_map.as_object() else {
        return integration_bad_request("shape");
    };
    if fmap.len() > 30 {
        return integration_bad_request("shape");
    }
    for (from_key, to_val) in fmap {
        if !is_valid_field_map_source(from_key) {
            return integration_bad_request("field_map");
        }
        let Some(to_key) = to_val.as_str() else {
            return integration_bad_request("field_map");
        };
        let Some(ptype) = find_connector_prop_type(&db_row.schema, to_key) else {
            return integration_bad_request("field_map");
        };
        if !CONNECTOR_PROP_TYPES.contains(&ptype) {
            return integration_bad_request("field_map");
        }
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (row_id, public_id_str): (i64, String) = match old {
        None => {
            let new_uuid = Uuid::new_v4();
            match sqlx::query_scalar(
                "INSERT INTO community.data_connectors \
                     (public_id, name, database_id, url_host, url_path, runner_user_id, schedule, field_map, is_active, created_by) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $6) \
                 RETURNING id",
            )
            .bind(new_uuid)
            .bind(&name)
            .bind(db_row.id)
            .bind(&host)
            .bind(&path)
            .bind(user.id)
            .bind(&schedule)
            .bind(&field_map)
            .bind(is_active)
            .fetch_one(&mut *tx)
            .await
            {
                Ok(id) => (id, new_uuid.to_string()),
                Err(_) => {
                    let _ = tx.rollback().await;
                    return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
                }
            }
        }
        Some(prev) => {
            if sqlx::query(
                "UPDATE community.data_connectors \
                    SET name = $1, url_host = $2, url_path = $3, schedule = $4, field_map = $5, is_active = $6 \
                  WHERE id = $7",
            )
            .bind(&name)
            .bind(&host)
            .bind(&path)
            .bind(&schedule)
            .bind(&field_map)
            .bind(is_active)
            .bind(prev.id)
            .execute(&mut *tx)
            .await
            .is_err()
            {
                let _ = tx.rollback().await;
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            (prev.id, prev.public_id.to_string())
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        state,
        ctx,
        Some(user),
        "integration.configure",
        Some("system"),
        Some(row_id),
        None,
        "allow",
        None,
        Some(&json!({
            "purpose": "connector",
            "host": host,
            "is_active": is_active,
        })),
        "데이터 커넥터 설정",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "id": public_id_str,
            "secret_file_id": row_id,
            "secret_configured": community_secret_configured("connectors", row_id),
        })),
    )
        .into_response()
}

async fn gpt_table_ready(pool: &sqlx::PgPool) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT to_regclass('community.gpt_turns') IS NOT NULL")
        .fetch_one(pool)
        .await
        .unwrap_or(false)
}

fn is_gpt_enabled() -> bool {
    std::env::var("COMMUNITY_GPT_ENABLED").as_deref() == Ok("1")
        && std::env::var("OPENAI_API_KEY").is_ok_and(|k| !k.is_empty())
}

/// Returns dormant community GPT status and conversation history (`GET /community/api/messenger/gpt`).
pub async fn messenger_gpt_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "GET /api/messenger/gpt",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    if !gpt_table_ready(pool).await {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "메신저 업데이트를 준비하고 있어요. 잠시 뒤 다시 열어 주세요.",
        );
    }

    let mut turns = match sqlx::query_as::<_, GptTurnRow>(
        "SELECT id, prompt, reply, created_at \
           FROM community.gpt_turns \
          WHERE user_id = $1 \
          ORDER BY id DESC LIMIT 40",
    )
    .bind(session.user.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    turns.reverse();

    let csrf = csrf_token(&session.session_id, &state.config.app_secret);
    (
        StatusCode::OK,
        Json(json!({
            "enabled": is_gpt_enabled(),
            "turns": turns,
            "csrf_token": csrf,
        })),
    )
        .into_response()
}

/// Handles dormant community GPT turn submissions (`POST /community/api/messenger/gpt`).
pub async fn messenger_gpt_post(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/messenger/gpt",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    if !gpt_table_ready(pool).await {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "메신저 업데이트를 준비하고 있어요. 잠시 뒤 다시 열어 주세요.",
        );
    }

    if !is_gpt_enabled() {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "GPT 연결이 아직 설정되지 않았어요. ChatGPT에서 이어서 대화할 수 있습니다.",
        );
    }

    let Ok(Json(val)) = body else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(obj) = val.as_object() else {
        return bad_req(MSG_BAD_REQUEST);
    };
    if !check_allowed_keys(obj, &["body", "request_id"]) {
        return bad_req(MSG_BAD_REQUEST);
    }
    let Some(request_id) = obj
        .get("request_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req(MSG_BAD_REQUEST);
    };
    let Some(raw_body) = obj.get("body").and_then(Value::as_str) else {
        return bad_req("글의 길이와 입력 내용을 확인해 주세요.");
    };
    if raw_body.chars().count() > 6000
        || raw_body
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return bad_req("글의 길이와 입력 내용을 확인해 주세요.");
    }
    let trimmed_body = raw_body.trim();
    if trimmed_body.is_empty() {
        return bad_req("보낼 내용을 입력해 주세요.");
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(78219, $1)")
        .bind(session.user.id as i32)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(false);
    if !locked {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::CONFLICT,
            "GPT가 이전 답변을 작성 중이에요. 잠시 뒤 다시 보내 주세요.",
        );
    }

    if let Ok(Some(existing)) = sqlx::query_as::<_, GptTurnRow>(
        "SELECT id, prompt, reply, created_at \
           FROM community.gpt_turns \
          WHERE user_id = $1 AND request_id = $2",
    )
    .bind(session.user.id)
    .bind(request_id)
    .fetch_optional(&mut *tx)
    .await
    {
        if existing.prompt != trimmed_body {
            let _ = tx.rollback().await;
            return json_err(StatusCode::CONFLICT, "전송 내용을 확인하고 새로 보내 주세요.");
        }
        if tx.commit().await.is_err() {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        return (StatusCode::OK, Json(json!({ "turn": existing }))).into_response();
    }

    let hourly_count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint \
           FROM community.gpt_turns \
          WHERE user_id = $1 AND created_at > now() - interval '1 hour'",
    )
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);
    if hourly_count >= 20 {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "GPT는 한 시간에 20번까지 대화할 수 있어요. 잠시 쉬었다 다시 만나요.",
        );
    }

    let model = std::env::var("COMMUNITY_GPT_MODEL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "gpt-4.1-mini".to_string());
    let model_ok = (1..=80).contains(&model.len())
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !model_ok {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "GPT 모델 설정을 확인해 주세요.",
        );
    }

    // Dormant endpoint (`messenger_api.php`): `moa-community` does not link an outbound
    // HTTP client crate (`reqwest` is isolated to `moa-core`/`moa-server`), so live OpenAI
    // transport returns 502 cleanly without altering `Cargo.toml`.
    let _ = tx.rollback().await;
    json_err(
        StatusCode::BAD_GATEWAY,
        "GPT에 연결하지 못했어요. 작성한 내용은 남아 있으니 잠시 뒤 다시 보내 주세요.",
    )
}
