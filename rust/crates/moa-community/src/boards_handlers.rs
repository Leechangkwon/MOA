use std::collections::HashSet;
use std::fmt::Write as _;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder, Row};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, PermissionSpec, ROLE_MANAGER};
use moa_core::search_text::{long_enough, SEARCH_BUSY_MSG, SEARCH_SHORT_MSG, SEARCH_TIMEOUT_MSG};
use moa_core::security::csrf_token;
use moa_core::RequestContext;
use moa_db::auth::SessionUser;
use moa_db::models::UserRow;
use moa_web::assets::{asset_url, load_apps};
use moa_web::html::escape_html;
use moa_web::shell::{
    render_changelog_dialog, render_design_dialog, render_help_dialog, render_icon_templates,
    render_moa_icon, render_moa_wordmark, render_shell_tools_for_app,
};

use crate::authz::{
    authz_error_message, decide_board_moderate, decide_board_read, decide_board_write,
    decide_hide, decide_publish, decide_unpublish, AuthUser, BoardRow, PageRow as AuthPageRow,
};
use crate::board_cursor::{
    build_board_cursor_sql, decode_cursor, encode_cursor, format_cursor_date, BoardSort,
    CursorDirection, CursorRow, SqlParam,
};
use crate::comments_notify::community_notify;
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_design_prefs, parse_pos_num,
    parse_uuid_str, require_community, sidebar_collapsed, to_page_user, CommunityState,
};
use crate::doc::{self};
use crate::palette::{self, PaletteRow};
use crate::shared_sql::{
    community_attachments_sensitive, community_file_refs_ok, community_page_row,
    community_page_row_by_id, community_page_tags, community_rewrite_derived, doc::extract_doc,
    effective_share_viewer_id, load_user_permissions, PageRow, SpaceRow,
};

/// Maximum board name length in characters.
const MAX_BOARD_NAME_LEN: usize = 50;
/// Maximum board description length in characters.
const MAX_BOARD_DESC_LEN: usize = 200;
/// Maximum tags allowed on a page.
const MAX_PAGE_TAGS: usize = 10;
/// Maximum single tag length in characters.
const MAX_TAG_LEN: usize = 40;
/// Default board page size.
const BOARD_PAGE_SIZE: i32 = 20;

/// Extracts a PostgreSQL SQLSTATE code from an `sqlx::Error`, if present.
pub fn sql_error_code(err: &sqlx::Error) -> Option<String> {
    if let sqlx::Error::Database(db_err) = err {
        return db_err.code().map(|c| c.to_string());
    }
    None
}

/// Maps `UserRow` to `crate::authz::AuthUser` (with `reauth_fresh = false`; use
/// `AuthUser::from_session` when fresh reauth state is needed).
pub fn to_auth_user(user: &UserRow) -> AuthUser {
    AuthUser {
        id: user.id,
        role: user.role.clone(),
        team_id: user.team_id,
        is_active: user.is_active,
        reauth_fresh: false,
    }
}

/// Maps `crate::shared_sql::PageRow` to `crate::authz::PageRow`.
pub fn to_auth_page_row(row: &PageRow) -> AuthPageRow {
    AuthPageRow {
        id: row.id,
        space_id: row.space_id,
        space_kind: row.space_kind.clone(),
        space_owner_user_id: row.space_owner_user_id,
        space_team_id: row.space_team_id,
        space_owner_team_id: row.owner_team_id,
        space_access_level: Some(row.space_access_level.clone()),
        space_is_active: row.space_is_active,
        space_board_kind: row.space_board_kind.clone().unwrap_or_default(),
        space_area: row.space_area.clone(),
        author_id: row.author_id,
        visibility: row.visibility.clone(),
        published_from: row.published_from.clone(),
        published_at: row.published_at,
        published_board_id: row.published_board_id,
        pub_kind: row.pub_kind.clone(),
        pub_access_level: row.pub_access_level.clone(),
        pub_team_id: row.pub_team_id,
        pub_is_active: row.pub_is_active.unwrap_or(true),
        pub_board_kind: row.pub_board_kind.clone(),
        pub_area: row.pub_area.clone(),
        deleted_at: row.deleted_at,
        hidden_at: row.hidden_at,
        purged_at: row.purged_at,
        share_level: row.share_level.clone(),
        share_user_id: row.share_user_id,
        database_id: row.database_id,
        dbself_public_id: row.db_self_public_id.map(|u| u.to_string()),
        dbself_purpose: row.db_self_purpose.clone(),
        form_view_id: row.form_view_id.clone(),
        form_direct_share: row.form_direct_share,
        web_publish_allowed: row.web_publish_allowed,
        ai_excluded: false,
        ai_allowed_version: row.ai_allowed_version.map(i64::from),
        doc_version: row.doc_version as i64,
        ..Default::default()
    }
}

/// Maps `crate::shared_sql::SpaceRow` to `crate::authz::BoardRow`.
pub fn to_auth_board_row(space: &SpaceRow) -> BoardRow {
    BoardRow {
        id: Some(space.id),
        kind: space.kind.clone(),
        access_level: space.access_level.clone(),
        team_id: space.team_id,
        is_active: space.is_active,
        board_kind: space.board_kind.clone().unwrap_or_default(),
        area: space.area.clone(),
    }
}

/// Strips control characters and collapses whitespace into single spaces, bounded to `max_chars`.
pub fn clean_single_line_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut last_space = true;
    for ch in raw.chars() {
        let mapped = if ch == '\r' || ch == '\n' || ch == '\t' {
            ' '
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(mapped);
            last_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() > max_chars {
        trimmed.chars().take(max_chars).collect()
    } else {
        trimmed.to_string()
    }
}

/// Strips unsafe control chars while preserving newlines, trimmed and bounded to `max_chars`.
pub fn clean_plain_text(raw: &str, max_chars: usize) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            out.push(ch);
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() > max_chars {
        trimmed.chars().take(max_chars).collect()
    } else {
        trimmed.to_string()
    }
}

/// Normalizes a single tag string (`None` if empty or invalid).
pub fn normalize_tag(raw: &str) -> Option<String> {
    let cleaned = clean_single_line_text(raw, MAX_TAG_LEN);
    let trimmed = cleaned.trim().trim_start_matches('#').trim();
    if trimmed.is_empty() {
        None
    } else if trimmed.chars().count() > MAX_TAG_LEN {
        Some(trimmed.chars().take(MAX_TAG_LEN).collect())
    } else {
        Some(trimmed.to_string())
    }
}

/// Parses and deduplicates a list of tags (`MAX_PAGE_TAGS`, preserving first casing).
pub fn parse_tags(raw: &Value) -> Result<Vec<String>, &'static str> {
    let Some(arr) = raw.as_array() else {
        return Err("태그는 배열이어야 합니다.");
    };
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err("태그 형식이 잘못되었습니다.");
        };
        if let Some(tag) = normalize_tag(s) {
            let norm = tag.to_lowercase();
            if seen.insert(norm) {
                if out.len() >= MAX_PAGE_TAGS {
                    return Err("태그는 최대 10개까지 지정할 수 있습니다.");
                }
                out.push(tag);
            }
        }
    }
    Ok(out)
}

/// Truncates a title for audit target summaries (30 chars max with ellipsis).
pub fn target_title_30(title: &str) -> String {
    let count = title.chars().count();
    if count <= 30 {
        title.to_string()
    } else {
        let mut s: String = title.chars().take(29).collect();
        s.push('…');
        s
    }
}

/// Computes the canonical 12-hex palette version directly from live `community.palettes`,
/// degrading gracefully to the empty palette hash on DB/privilege failure.
pub async fn palette_version_from_db(pool: &PgPool) -> String {
    #[derive(FromRow)]
    struct PRow {
        name: String,
        light_hex: String,
        dark_hex: String,
    }
    let rows = sqlx::query_as::<_, PRow>(
        "SELECT name, light_hex, dark_hex FROM community.palettes WHERE removed_at IS NULL",
    )
    .fetch_all(pool)
    .await;

    let items: Vec<PaletteRow> = match rows {
        Ok(list) => list
            .into_iter()
            .filter_map(|r| {
                let pr = PaletteRow {
                    name: r.name,
                    light: r.light_hex,
                    dark: r.dark_hex,
                };
                if palette::row_ok(&pr) {
                    Some(pr)
                } else {
                    None
                }
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    palette::version(&items)
}

/// Fetches a board (`kind = 'board'`) space row by numeric id.
pub async fn community_board_row(
    pool: &PgPool,
    board_id: i64,
) -> Result<Option<SpaceRow>, sqlx::Error> {
    sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
         FROM community.spaces \
         WHERE id = $1 AND kind = 'board'",
    )
    .bind(board_id)
    .fetch_optional(pool)
    .await
}

/// Builds a JSON summary for a board matching `community_board_summary` in `src/community/routes.php`.
pub async fn community_board_summary(
    pool: &PgPool,
    board_id: i64,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Option<Value>, sqlx::Error> {
    #[derive(FromRow)]
    struct BoardMetaRow {
        id: i64,
        name: String,
        description: String,
        access_level: String,
        team_id: Option<i64>,
        team_name: Option<String>,
        board_kind: String,
        area: String,
        is_active: bool,
        post_count: i32,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    let row = sqlx::query_as::<_, BoardMetaRow>(
        "SELECT s.id, s.name, s.description, s.access_level, s.team_id, \
                t.name AS team_name, COALESCE(s.board_kind, 'discussion') AS board_kind, \
                s.area, s.is_active, s.post_count, s.created_at, s.updated_at \
         FROM community.spaces s \
         LEFT JOIN public.teams t ON t.id = s.team_id \
         WHERE s.id = $1 AND s.kind = 'board'",
    )
    .bind(board_id)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };

    let auth_user = to_auth_user(viewer);
    let auth_board = BoardRow {
        id: Some(r.id),
        kind: "board".to_string(),
        access_level: r.access_level.clone(),
        team_id: r.team_id,
        is_active: r.is_active,
        board_kind: r.board_kind.clone(),
        area: r.area.clone(),
    };
    let (can_read, _) = decide_board_read(&auth_user, &auth_board, perms);
    if !can_read {
        return Ok(None);
    }
    let (can_write, _) = decide_board_write(&auth_user, &auth_board, perms);
    let (can_moderate, _) = decide_board_moderate(&auth_user, &auth_board);

    Ok(Some(json!({
        "id": r.id,
        "name": r.name,
        "description": r.description,
        "access_level": r.access_level,
        "read_level": r.access_level,
        "team_id": r.team_id,
        "owner_team_id": r.team_id,
        "team_name": r.team_name,
        "owner_team_name": r.team_name,
        "board_kind": r.board_kind,
        "area": r.area,
        "is_active": r.is_active,
        "post_count": r.post_count,
        "can_write": can_write,
        "can_moderate": can_moderate,
        "created_at": r.created_at.to_rfc3339(),
        "updated_at": r.updated_at.to_rfc3339(),
    })))
}

/// Parameters for creating a board (`boards_create` and `board_request_decide`).
pub struct CreateBoardInput {
    pub name: String,
    pub description: String,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub board_kind: String,
    pub area: String,
}

/// Validates and creates a board row inside `community.spaces`, writing an audit entry.
pub async fn community_board_create(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &UserRow,
    perms: &[PermissionSpec],
    input: CreateBoardInput,
    audit_source: Option<&str>,
) -> Result<Value, Response> {
    let name = clean_single_line_text(&input.name, MAX_BOARD_NAME_LEN);
    if name.is_empty() {
        return Err(bad_req("게시판 이름이 필요합니다."));
    }
    let description = clean_plain_text(&input.description, MAX_BOARD_DESC_LEN);
    let access_level = input.access_level.trim().to_string();
    if !matches!(
        access_level.as_str(),
        "public" | "internal" | "team" | "admin-only"
    ) {
        return Err(bad_req("잘못된 열람 등급입니다."));
    }
    let board_kind = input.board_kind.trim().to_string();
    if !matches!(
        board_kind.as_str(),
        "notice" | "discussion" | "qa" | "anonymous"
    ) {
        return Err(bad_req("잘못된 게시판 유형입니다."));
    }
    let area = input.area.trim().to_string();
    if !matches!(area.as_str(), "work" | "cafe") {
        return Err(bad_req("잘못된 영역입니다."));
    }
    if board_kind == "anonymous" && area != "cafe" {
        return Err(bad_req("익명게시판은 카페 영역에만 만들 수 있습니다."));
    }

    let pool = state.db.pool();
    let team_id = if access_level == "team" {
        let Some(tid) = input.team_id.filter(|&v| v > 0) else {
            return Err(bad_req("팀 게시판은 팀을 선택해야 합니다."));
        };
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.teams WHERE id = $1 AND is_active = true)")
                .bind(tid)
                .fetch_one(pool)
                .await
                .map_err(|_| {
                    json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "게시판을 만들지 못했습니다.",
                    )
                })?;
        if !exists {
            return Err(bad_req("존재하지 않는 팀입니다."));
        }
        Some(tid)
    } else {
        if input.team_id.is_some() {
            return Err(bad_req("팀 전용 게시판만 팀을 지정할 수 있습니다."));
        }
        None
    };

    let inserted_id: Result<i64, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO community.spaces \
             (kind, team_id, name, description, access_level, notice, board_kind, area, is_active, created_by) \
         VALUES ('board', $1, $2, $3, $4, false, $5, $6, true, $7) \
         RETURNING id",
    )
    .bind(team_id)
    .bind(&name)
    .bind(&description)
    .bind(&access_level)
    .bind(&board_kind)
    .bind(&area)
    .bind(actor.id)
    .fetch_one(pool)
    .await;

    let board_id = match inserted_id {
        Ok(id) => id,
        Err(err) => {
            if sql_error_code(&err).as_deref() == Some("23505") {
                return Err(json_err(
                    StatusCode::CONFLICT,
                    "같은 이름의 게시판이 이미 있습니다.",
                ));
            }
            return Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "게시판을 만들지 못했습니다.",
            ));
        }
    };

    let mut detail = Map::new();
    detail.insert("access_level".to_string(), json!(access_level));
    detail.insert("board_kind".to_string(), json!(board_kind));
    detail.insert("area".to_string(), json!(area));
    if let Some(tid) = team_id {
        detail.insert("team_id".to_string(), json!(tid));
    }
    if let Some(src) = audit_source {
        detail.insert("source".to_string(), json!(src));
    }

    audit_community(
        state,
        ctx,
        Some(actor),
        "board.create",
        Some("board"),
        Some(board_id),
        Some(&name),
        "allow",
        None,
        Some(&Value::Object(detail)),
        "게시판 생성",
    )
    .await;

    let summary = community_board_summary(pool, board_id, actor, perms)
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"))?
        .unwrap_or_else(|| json!({ "id": board_id, "name": name }));
    Ok(summary)
}

/// Shared shell renderer for Community pages expecting `shell_top.php` + `shell_bottom.php`
/// DOM IDs (`#sidebar`, `#msg`, `#notify-dialog`, `#app-script`, `#palette-css`, `data-page`,
/// `data-area`, `data-base`, `data-community-base`). Zero inline `<script>` or `style=`.
pub struct CafeShellParams<'a> {
    pub title: &'a str,
    pub page_key: &'a str,
    pub area: &'a str,
    pub help_key: &'a str,
    pub active_nav: &'a str,
    pub board_title: Option<(i64, &'a str)>,
    pub extra_css: &'a [&'a str],
    pub extra_scripts_defer: &'a [&'a str],
    pub extra_scripts_module: &'a [&'a str],
    pub body_html: &'a str,
}

pub async fn render_cafe_or_board_shell(
    state: &CommunityState,
    headers: &HeaderMap,
    session: &SessionUser,
    params: CafeShellParams<'_>,
) -> String {
    let prefs = parse_design_prefs(headers, true);
    let collapsed = sidebar_collapsed(headers);
    let page_user = to_page_user(&session.user);
    let csrf = csrf_token(&session.session_id, &state.config.app_secret);

    let app_css = asset_url(&state.config.public_assets_dir, "app.css");
    let comm_css = asset_url(&state.config.public_assets_dir, "community/community.css");
    let palette_ver = palette_version_from_db(state.db.pool()).await;
    let palette_href = format!("/community/palette.css?v={}", escape_html(&palette_ver));

    let mut extra_css_links = String::new();
    for rel in params.extra_css {
        if *rel == "community/community.css" {
            continue;
        }
        let u = asset_url(&state.config.public_assets_dir, rel);
        let _ = writeln!(extra_css_links, r#"  <link rel="stylesheet" href="{u}">"#);
    }

    let search_js = asset_url(&state.config.public_assets_dir, "search.js");
    let passkey_js = asset_url(&state.config.public_assets_dir, "passkey.js");
    let app_js = asset_url(&state.config.public_assets_dir, "app.js");

    let mut extra_script_tags = String::new();
    for rel in params.extra_scripts_defer {
        let u = asset_url(&state.config.public_assets_dir, rel);
        let _ = writeln!(extra_script_tags, r#"  <script defer src="{u}"></script>"#);
    }
    for rel in params.extra_scripts_module {
        let u = asset_url(&state.config.public_assets_dir, rel);
        let _ = writeln!(
            extra_script_tags,
            r#"  <script type="module" src="{u}"></script>"#
        );
    }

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
        params.active_nav,
        "community",
        session.acting,
        &state.config.repo_root,
    );
    let design_dialog = render_design_dialog(&prefs);
    let help_dialog = render_help_dialog(Some(params.help_key));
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

    let nav_board_row = match params.board_title {
        Some((bid, bname)) => format!(
            r#"<a class="nav__item nav__item--sub" href="/community/b/{bid}" aria-current="page"><span id="nav-community-board-title">{}</span></a>"#,
            escape_html(bname)
        ),
        None => String::new(),
    };
    let act_cafe = if params.active_nav == "cafe" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_boards = if params.active_nav == "boards" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_reports = if params.active_nav == "community-reports" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_requests = if params.active_nav == "community-board-requests" {
        r#" aria-current="page""#
    } else {
        ""
    };

    let admin_nav = if can_admin(&session.user.role) {
        format!(
            r#"<div id="nav-cafe-admin" class="sidebar__section">
          <div class="sidebar__label">카페 운영</div>
          <nav class="nav" aria-label="카페 운영 메뉴">
            <a class="nav__item" href="/community/reports"{act_reports}><span>신고 처리</span></a>
            <a class="nav__item" href="/community/board-requests"{act_requests}><span>게시판 요청</span></a>
          </nav>
        </div>"#
        )
    } else {
        String::new()
    };

    let home_href = if params.area == "cafe" {
        "/community/cafe"
    } else {
        "/community/"
    };

    format!(
        r##"<!doctype html>
<html lang="ko" data-theme="{theme}" data-theme-explicit="{theme_exp}" data-contrast="{contrast}" data-wordmark="{wordmark}" data-motion="{motion}"{collapsed_attr}>
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title} — 모아 커뮤니티</title>
  <meta name="csrf-token" content="{csrf}">
  <link rel="stylesheet" href="{app_css}">
  <link id="palette-css" rel="stylesheet" href="{palette_href}">
  <link rel="stylesheet" href="{comm_css}">
{extra_css_links}
  <script defer src="{search_js}"></script>
  <script defer src="{passkey_js}"></script>
  <script id="app-script" defer src="{app_js}" data-csrf="{csrf}" data-user-id="{uid}" data-role="{role}" data-username="{uname}" data-base="/tbox"></script>
{extra_script_tags}
</head>
<body class="community-body" data-service="work" data-app="community" data-page="{page_key}" data-area="{area}" data-help-key="{help_key}" data-base="/tbox" data-community-base="/community" data-can-write="{can_write_attr}" data-user-id="{uid}" data-user-role="{role}">
  <a class="skip-link" href="#main-content">본문으로 건너뛰기</a>
  <div class="shell">
    <nav class="app-rail" aria-label="모아 앱">{rail_links}</nav>
    <header class="topbar">
      <div class="topbar__left">
        <button id="sidebar-toggle" class="btn btn--icon btn--quiet" type="button" aria-label="사이드바 접기/펼치기" aria-expanded="true"><span class="icon" data-icon="menu"></span></button>
        <a class="brand" href="{home_href}" aria-label="모아 커뮤니티 홈">{wordmark_html}</a>
        <div class="mobile-app-switcher">
          <button id="mobile-app-menu-btn" class="btn btn--quiet btn--small" type="button" aria-haspopup="menu" aria-expanded="false">모아 커뮤니티 ▾</button>
          <div id="mobile-app-menu" class="mobile-app-menu" role="menu" hidden>{mobile_links}</div>
        </div>
      </div>
      <div class="topbar__right">
        <button id="comm-search-btn" class="btn btn--quiet btn--small" type="button" aria-keyshortcuts="Control+k Meta+k"><span class="icon" data-icon="search"></span><span>검색</span></button>
        <button id="nav-community-bell" class="btn btn--icon btn--quiet" type="button" aria-label="받은 알림" aria-haspopup="dialog" aria-controls="notify-dialog"><span class="icon" data-icon="bell"></span><span id="nav-community-bell-count" class="badge badge--internal" hidden></span></button>
        {shell_tools}
      </div>
    </header>
    <aside id="sidebar" class="sidebar" aria-label="커뮤니티 탐색">
      <div class="sidebar__section">
        <nav class="nav" aria-label="주요 메뉴">
          <a class="nav__item" href="/community/cafe"{act_cafe}><span>우리 공간 · 카페</span></a>
          <a class="nav__item" href="/community/boards"{act_boards}><span>전체 게시판</span></a>
          <a class="nav__item" href="/community/"><span>업무 홈</span></a>
        </nav>
      </div>
      <div id="nav-community-boards" class="sidebar__section">
        <div class="sidebar__label">게시판</div>
        {nav_board_row}
      </div>
      {admin_nav}
    </aside>
    <main id="main-content" class="main" tabindex="-1">
      {body}
    </main>
  </div>
  <dialog id="notify-dialog" class="modal modal--form" aria-labelledby="notify-dialog-title">
    <div class="modal__head">
      <h2 id="notify-dialog-title" class="modal__title">받은 알림</h2>
      <button type="button" class="btn btn--quiet btn--small" id="notify-read-all">모두 읽음</button>
      <button type="button" class="btn btn--icon btn--plain" data-dialog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
    </div>
    <div id="notify-list" class="modal__body"></div>
  </dialog>
  {design_dialog}
  {help_dialog}
  {changelog_dialog}
  {icon_templates}
</body>
</html>"##,
        theme = escape_html(prefs.theme.as_deref().unwrap_or("")),
        theme_exp = if prefs.theme.is_some() { "1" } else { "0" },
        contrast = if prefs.high_contrast { "high" } else { "normal" },
        wordmark = escape_html(&prefs.wordmark),
        motion = escape_html(&prefs.motion),
        title = escape_html(params.title),
        csrf = escape_html(&csrf),
        uid = session.user.id,
        role = escape_html(&session.user.role),
        uname = escape_html(&session.user.username),
        page_key = escape_html(params.page_key),
        area = escape_html(params.area),
        help_key = escape_html(params.help_key),
        wordmark_html = render_moa_wordmark(),
        body = params.body_html,
    )
}

/// Builds a parameter-free, SQL-injection-safe visibility WHERE clause matching
/// `push_visible_pages_where` for use inside `build_board_cursor_sql` (`LATERAL` without `sr`).
pub fn build_visible_pages_where_literal(
    user: &UserRow,
    perms: &[PermissionSpec],
    include_admin: bool,
) -> String {
    let is_adm = include_admin && can_admin(&user.role);
    let can_write = can_community_write(&user.role);
    let viewer_active = user.is_active;
    let uid = user.id;
    let eff_uid = if viewer_active { uid } else { -1 };
    let tid_expr = match user.team_id {
        Some(t) => format!("{t}::bigint"),
        None => "NULL::bigint".to_string(),
    };

    let board_read_sql = |alias: &str| -> String {
        let mut simple: Vec<&str> = Vec::new();
        for lvl in ["public", "internal", "admin-only"] {
            if perms.iter().any(|p| p.access_level == lvl && p.can_read) {
                simple.push(lvl);
            }
        }
        let team_allowed = perms
            .iter()
            .any(|p| p.access_level == "team" && p.can_read)
            && (can_admin(&user.role) || user.team_id.is_some());

        let mut parts: Vec<String> = Vec::new();
        if !simple.is_empty() {
            let quoted: Vec<String> = simple.iter().map(|s| format!("'{s}'")).collect();
            parts.push(format!("{alias}.access_level IN ({})", quoted.join(",")));
        }
        if team_allowed {
            if can_admin(&user.role) {
                parts.push(format!("{alias}.access_level = 'team'"));
            } else if let Some(t) = user.team_id {
                parts.push(format!("({alias}.access_level = 'team' AND {alias}.team_id = {t})"));
            }
        }
        if parts.is_empty() {
            "(false)".to_string()
        } else {
            format!("({})", parts.join(" OR "))
        }
    };

    let board_mod_sql = |alias: &str| -> String {
        if is_adm {
            "true".to_string()
        } else if user.role == ROLE_MANAGER {
            if let Some(t) = user.team_id {
                format!("({alias}.access_level = 'team' AND {alias}.team_id = {t})")
            } else {
                "false".to_string()
            }
        } else {
            "false".to_string()
        }
    };

    let has_share_exists = format!(
        "(EXISTS ( \
            WITH RECURSIVE anc AS ( \
                SELECT p.id AS pid, 0 AS depth \
                UNION ALL \
                SELECT par.parent_page_id, anc.depth + 1 \
                  FROM anc JOIN community.pages par ON par.id = anc.pid \
                 WHERE par.parent_page_id IS NOT NULL AND anc.depth < 16 AND par.deleted_at IS NULL \
            ) \
            SELECT 1 FROM anc JOIN community.page_shares ps ON ps.page_id = anc.pid \
             WHERE ps.user_id = {eff_uid} AND ps.level IN ('edit','view') \
            UNION ALL \
            SELECT 1 FROM anc \
              JOIN community.page_shares ps ON ps.page_id = anc.pid \
              JOIN community.share_group_members gm ON gm.group_id = ps.group_id \
              JOIN community.share_groups g ON g.id = gm.group_id \
             WHERE gm.user_id = {eff_uid} AND ps.level IN ('edit','view') \
               AND g.deleted_at IS NULL AND (anc.depth = 0 OR p.form_view_id IS NULL) \
        ))"
    );
    let has_direct_share = format!(
        "EXISTS (SELECT 1 FROM community.page_shares ps WHERE ps.page_id = p.id AND ps.user_id = {eff_uid} AND ps.level IN ('edit','view'))"
    );

    let adm_or = if is_adm { " OR true" } else { "" };
    let adm_lead = if is_adm { "true OR " } else { "" };
    let cw = if can_write { "true" } else { "false" };
    let va = if viewer_active { "true" } else { "false" };
    let pb_read = board_read_sql("pb");
    let pb_mod = board_mod_sql("pb");
    let s_read = board_read_sql("s");
    let s_mod = board_mod_sql("s");

    format!(
        "((s.kind = 'personal' AND (s.owner_user_id = {uid}{adm_or} \
          OR (p.visibility IN ('private','team','internal') AND ( \
              (p.visibility = 'team' AND {tid_expr} IS NOT NULL AND owner.team_id = {tid_expr}) \
              OR (p.visibility = 'internal' AND {cw}) \
              OR ({has_share_exists} AND {va}))) \
          OR (p.visibility = 'published' AND ( \
              (p.published_from = 'team' AND {tid_expr} IS NOT NULL AND owner.team_id = {tid_expr}) \
              OR (p.published_from = 'internal' AND {cw}) \
              OR ({has_share_exists} AND {va}) \
              OR (p.hidden_at IS NULL AND pb.id IS NOT NULL AND pb.kind = 'board' AND {pb_read}) \
              OR (p.hidden_at IS NOT NULL AND pb.id IS NOT NULL AND pb.kind = 'board' AND {pb_mod}))))) \
         OR (s.kind = 'team' AND ({adm_lead} \
             ({tid_expr} IS NOT NULL AND s.team_id = {tid_expr}) \
             OR ({has_share_exists} AND {va}))) \
         OR (s.kind = 'board' AND ( \
             (p.hidden_at IS NULL AND ({s_read} OR p.author_id = {uid})) \
             OR (p.hidden_at IS NOT NULL AND (p.author_id = {uid} OR {s_mod}))))) \
         AND (p.form_view_id IS NULL{adm_or} \
              OR (s.kind = 'team' AND {tid_expr} IS NOT NULL AND s.team_id = {tid_expr}) \
              OR (s.kind = 'personal' AND s.owner_user_id = {uid}) \
              OR ({has_share_exists} AND {va} AND {has_direct_share}) \
              OR (COALESCE(p.form_anonymous, false) = false AND p.public_form_response = false AND p.author_id = {uid}))"
    )
}

/// Applies `pages.hidden_at` / `hidden_by` change and notifies the author if hidden by a moderator.
/// Shared by `pages_hide` and `report_resolve`.
pub async fn community_page_hide_write(
    state: &CommunityState,
    ctx: &RequestContext,
    actor: &UserRow,
    page: &PageRow,
    hide: bool,
    reason: &str,
    from_report_id: Option<i64>,
) -> Result<Value, Response> {
    let auth_user = to_auth_user(actor);
    let auth_page = to_auth_page_row(page);
    let (ok, deny_reason) = decide_hide(&auth_user, &auth_page);
    if !ok {
        audit_community(
            state,
            ctx,
            Some(actor),
            if hide { "page.hide" } else { "page.unhide" },
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(deny_reason),
            Some(&json!({ "public_id": page.public_id.to_string() })),
            if hide { "게시글 가리기 거부" } else { "게시글 가리기 해제 거부" },
        )
        .await;
        return Err(json_err(
            StatusCode::FORBIDDEN,
            authz_error_message(deny_reason),
        ));
    }

    let pool = state.db.pool();
    if hide {
        sqlx::query(
            "UPDATE community.pages \
                SET hidden_at = COALESCE(hidden_at, now()), \
                    hidden_by = COALESCE(hidden_by, $2), \
                    updated_at = now() \
              WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(page.id)
        .bind(actor.id)
        .execute(pool)
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시글 상태를 변경하지 못했습니다."))?;
    } else {
        sqlx::query(
            "UPDATE community.pages \
                SET hidden_at = NULL, \
                    hidden_by = NULL, \
                    updated_at = now() \
              WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(page.id)
        .execute(pool)
        .await
        .map_err(|_| json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시글 상태를 변경하지 못했습니다."))?;
    }

    let target_author = if page.space_kind == "board" {
        page.author_id
    } else {
        page.space_owner_user_id.or(page.author_id)
    };
    if hide {
        if let Some(recipient_id) = target_author {
            if recipient_id != actor.id {
                let mut extra = Map::new();
                if let Some(rid) = from_report_id {
                    extra.insert("report_id".to_string(), json!(rid));
                }
                if !reason.is_empty() {
                    extra.insert("reason".to_string(), json!(reason));
                }
                let _ = community_notify(
                    pool,
                    recipient_id,
                    "moderated",
                    Some(actor.id),
                    Some(page.id),
                    None,
                    from_report_id,
                    if extra.is_empty() {
                        None
                    } else {
                        Some(Value::Object(extra))
                    },
                )
                .await;
            }
        }
    }

    let mut detail = Map::new();
    detail.insert("public_id".to_string(), json!(page.public_id.to_string()));
    if !reason.is_empty() {
        detail.insert("reason".to_string(), json!(reason));
    }
    if let Some(rid) = from_report_id {
        detail.insert("report_id".to_string(), json!(rid));
    }
    audit_community(
        state,
        ctx,
        Some(actor),
        if hide { "page.hide" } else { "page.unhide" },
        Some("page"),
        Some(page.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&Value::Object(detail)),
        if hide { "게시글 가리기" } else { "게시글 가리기 해제" },
    )
    .await;

    Ok(json!({
        "ok": true,
        "hidden": hide,
    }))
}

fn board_level_label(level: &str) -> &'static str {
    match level {
        "public" => "전체 공개",
        "internal" => "사내 전체",
        "team" => "팀 전용",
        "admin-only" => "관리자 전용",
        _ => "비공개",
    }
}

fn board_level_badge_class(level: &str) -> &'static str {
    match level {
        "public" => "badge badge--public",
        "internal" => "badge badge--internal",
        "team" => "badge badge--team",
        "admin-only" => "badge badge--admin",
        _ => "badge",
    }
}

/// `GET /community/b/{id}` — Renders a single board HTML page.
pub async fn board_view(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /b/{id}",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(board_id) = parse_pos_num(&id_str) else {
        return no_store_html(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.".to_string());
    };

    let pool = state.db.pool();
    let board = match community_board_row(pool, board_id).await {
        Ok(Some(b)) => b,
        Ok(None) => {
            return no_store_html(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.".to_string());
        }
        Err(_) => {
            return no_store_html(
                StatusCode::INTERNAL_SERVER_ERROR,
                "게시판을 불러오지 못했습니다.".to_string(),
            );
        }
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => {
            return no_store_html(
                StatusCode::INTERNAL_SERVER_ERROR,
                "권한을 확인하지 못했습니다.".to_string(),
            );
        }
    };

    let auth_user = to_auth_user(&session.user);
    let auth_board = to_auth_board_row(&board);
    let (ok, reason) = decide_board_read(&auth_user, &auth_board, &perms);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "board.view",
            Some("board"),
            Some(board.id),
            Some(&board.name),
            "deny",
            Some(reason),
            None,
            "게시판 열람 거부",
        )
        .await;
        return no_store_html(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.".to_string());
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "board.view",
        Some("board"),
        Some(board.id),
        Some(&board.name),
        "allow",
        None,
        Some(&json!({ "granted_by": reason })),
        "게시판 열람",
    )
    .await;

    let shell_area = if board.area == "cafe" { "cafe" } else { "work" };
    let inactive_attr = if board.is_active { " hidden" } else { "" };
    let kind_attr = if board.board_kind.as_deref() == Some("anonymous") {
        ""
    } else {
        " hidden"
    };
    let lvl_label = board_level_label(&board.access_level);
    let lvl_cls = board_level_badge_class(&board.access_level);

    let body_html = format!(
        r##"<section class="comm-board-head">
  <div class="comm-board-head__top">
    <div>
      <h1 id="board-title">{name}</h1>
      <p id="board-sub" class="muted">{desc}</p>
    </div>
    <div class="comm-board-head__actions">
      <span id="board-level" class="{lvl_cls}">{lvl_label}</span>
      <span id="board-kind" class="badge badge--public"{kind_attr}>익명</span>
      <span id="board-inactive" class="badge badge--archived"{inactive_attr}>운영 중지</span>
      <button type="button" id="board-manage" class="btn btn--quiet" hidden>게시판 관리</button>
      <button type="button" id="board-new" class="btn" hidden>+ 새 글</button>
    </div>
  </div>
</section>
<div id="msg" class="msg" hidden></div>
<div class="comm-board-controls">
  <input type="search" id="board-search" placeholder="제목·본문 검색 (2글자 이상)" aria-label="게시판 내 검색" maxlength="100">
  <input type="text" id="board-tag" list="board-tag-options" placeholder="태그 필터" aria-label="태그 필터" maxlength="40">
  <datalist id="board-tag-options"></datalist>
  <select id="board-sort" aria-label="정렬 기준">
    <option value="new">최신 글</option>
    <option value="updated">최근 수정</option>
    <option value="views">조회순</option>
  </select>
</div>
<div id="board-tags" class="comm-board-tags" hidden></div>
<div class="table-wrap">
  <table class="table">
    <thead>
      <tr>
        <th scope="col">제목</th>
        <th scope="col">작성자</th>
        <th scope="col">작성일</th>
        <th scope="col">태그</th>
        <th scope="col">조회</th>
      </tr>
    </thead>
    <tbody id="board-body" aria-live="polite"></tbody>
  </table>
</div>
<p id="board-empty" class="muted" hidden>조건에 맞는 글이 없습니다.</p>
<nav class="comm-board-pager" aria-label="게시판 페이지 이동">
  <span id="board-page-info" class="muted"></span>
  <div>
    <button type="button" id="board-prev" class="btn btn--quiet" disabled>이전</button>
    <button type="button" id="board-next" class="btn btn--quiet" disabled>다음</button>
  </div>
</nav>
<dialog id="board-new-dialog" class="modal modal--form" aria-labelledby="board-new-title">
  <div class="modal__head">
    <h2 id="board-new-title" class="modal__title">새 글 쓰기</h2>
    <button type="button" class="btn btn--icon btn--plain" data-board-new-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">
    <div id="board-new-msg" class="msg" hidden></div>
    <label class="field">
      <span class="field__label">제목</span>
      <input type="text" id="board-new-input" maxlength="120" placeholder="제목을 입력하세요">
    </label>
    <label class="field">
      <span class="field__label">태그 (쉼표로 구분, 최대 10개)</span>
      <input type="text" id="board-new-tags" maxlength="200" placeholder="공지, 질문">
    </label>
  </div>
  <div class="modal__foot">
    <button type="button" class="btn btn--quiet" data-board-new-close>취소</button>
    <button type="button" id="board-new-save" class="btn">만들기</button>
  </div>
</dialog>
<dialog id="board-manage-dialog" class="modal modal--form" aria-labelledby="board-manage-title">
  <div class="modal__head">
    <h2 id="board-manage-title" class="modal__title">게시판 관리</h2>
    <button type="button" class="btn btn--icon btn--plain" data-board-manage-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">
    <div id="board-manage-msg" class="msg" hidden></div>
    <div id="board-manage-list" class="board-manage-list"></div>
    <input type="hidden" id="board-manage-mode" value="create">
    <label class="field">
      <span class="field__label">게시판 이름</span>
      <input type="text" id="board-manage-name" maxlength="80">
    </label>
    <label class="field">
      <span class="field__label">설명</span>
      <textarea id="board-manage-desc" rows="2" maxlength="500"></textarea>
    </label>
    <label id="board-manage-level-field" class="field">
      <span class="field__label">열람 등급</span>
      <select id="board-manage-level">
        <option value="internal">사내 전체</option>
        <option value="public">전체 공개</option>
        <option value="team">팀 전용</option>
        <option value="admin-only">관리자 전용</option>
      </select>
    </label>
    <label id="board-manage-team-field" class="field" hidden>
      <span class="field__label">팀</span>
      <select id="board-manage-team"></select>
    </label>
    <label id="board-manage-kind-field" class="field">
      <span class="field__label">게시판 유형</span>
      <select id="board-manage-kind">
        <option value="discussion">토론</option>
        <option value="notice">공지</option>
        <option value="qa">질문·답변</option>
        <option value="anonymous">익명</option>
      </select>
    </label>
    <label id="board-manage-active-field" class="field" hidden>
      <input type="checkbox" id="board-manage-active" checked>
      <span>운영 중</span>
    </label>
  </div>
  <div class="modal__foot">
    <button type="button" id="board-manage-reset" class="btn btn--quiet">새 게시판</button>
    <button type="button" class="btn btn--quiet" data-board-manage-close>닫기</button>
    <button type="button" id="board-manage-save" class="btn">저장</button>
  </div>
</dialog>
<span id="board-meta" hidden data-board-id="{board_id}"></span>"##,
        name = escape_html(&board.name),
        desc = escape_html(&board.description),
        lvl_cls = lvl_cls,
        lvl_label = lvl_label,
        kind_attr = kind_attr,
        inactive_attr = inactive_attr,
        board_id = board.id,
    );

    let title = format!("{} — 게시판", board.name);
    let html = render_cafe_or_board_shell(
        &state,
        &headers,
        &session,
        CafeShellParams {
            title: &title,
            page_key: "community-board",
            area: shell_area,
            help_key: "community-board",
            active_nav: "boards",
            board_title: Some((board.id, &board.name)),
            extra_css: &[],
            extra_scripts_defer: &[],
            extra_scripts_module: &["community/editor.js"],
            body_html: &body_html,
        },
    )
    .await;

    no_store_html(StatusCode::OK, html)
}

#[derive(Deserialize)]
pub struct BoardsListQuery {
    pub include_inactive: Option<String>,
    pub area: Option<String>,
}

/// `GET /community/api/boards` — Lists readable boards with `post_count` and capabilities.
pub async fn boards_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<BoardsListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/boards",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let include_inactive = matches!(
        query.include_inactive.as_deref().map(str::trim),
        Some("1") | Some("true")
    );
    let area_filter = query
        .area
        .as_deref()
        .map(str::trim)
        .filter(|a| matches!(*a, "work" | "cafe"));

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시판 목록을 불러오지 못했습니다."),
    };

    #[derive(FromRow)]
    struct Row {
        id: i64,
        name: String,
        description: String,
        access_level: String,
        team_id: Option<i64>,
        team_name: Option<String>,
        board_kind: String,
        area: String,
        is_active: bool,
        post_count: i32,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT s.id, s.name, s.description, s.access_level, s.team_id, \
                t.name AS team_name, COALESCE(s.board_kind, 'discussion') AS board_kind, \
                s.area, s.is_active, s.post_count, s.created_at, s.updated_at \
           FROM community.spaces s \
           LEFT JOIN public.teams t ON t.id = s.team_id \
          WHERE s.kind = 'board' AND ",
    );
    crate::shared_sql::push_board_read_sql(&mut qb, "s", &session.user, &perms);
    if !include_inactive {
        qb.push(" AND s.is_active = true");
    }
    if let Some(area) = area_filter {
        qb.push(" AND s.area = ");
        qb.push_bind(area);
    }
    qb.push(" ORDER BY s.is_active DESC, s.id ASC");

    let rows = match qb.build_query_as::<Row>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "게시판 목록을 불러오지 못했습니다.",
            );
        }
    };

    let auth_user = to_auth_user(&session.user);
    let boards: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let auth_board = BoardRow {
                id: Some(r.id),
                kind: "board".to_string(),
                access_level: r.access_level.clone(),
                team_id: r.team_id,
                is_active: r.is_active,
                board_kind: r.board_kind.clone(),
                area: r.area.clone(),
            };
            let (can_write, _) = decide_board_write(&auth_user, &auth_board, &perms);
            let (can_moderate, _) = decide_board_moderate(&auth_user, &auth_board);
            json!({
                "id": r.id,
                "name": r.name,
                "description": r.description,
                "access_level": r.access_level,
                "read_level": r.access_level,
                "team_id": r.team_id,
                "owner_team_id": r.team_id,
                "team_name": r.team_name,
                "owner_team_name": r.team_name,
                "board_kind": r.board_kind,
                "area": r.area,
                "is_active": r.is_active,
                "post_count": r.post_count,
                "can_write": can_write,
                "can_moderate": can_moderate,
                "created_at": r.created_at.to_rfc3339(),
                "updated_at": r.updated_at.to_rfc3339(),
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "boards": boards,
            "can_create_board": can_admin(&session.user.role),
        })),
    )
        .into_response()
}

/// `POST /community/api/boards` — Admin creates a board (requires fresh reauth).
pub async fn boards_create(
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
        "POST /api/boards",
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
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };

    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let access_level = obj
        .get("access_level")
        .or_else(|| obj.get("read_level"))
        .and_then(Value::as_str)
        .unwrap_or("internal")
        .to_string();
    let team_id = obj
        .get("team_id")
        .or_else(|| obj.get("owner_team_id"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(parse_pos_num))
        });
    let board_kind = obj
        .get("board_kind")
        .and_then(Value::as_str)
        .unwrap_or("discussion")
        .to_string();
    let area = obj
        .get("area")
        .and_then(Value::as_str)
        .unwrap_or("work")
        .to_string();

    let perms = match load_user_permissions(state.db.pool(), &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    match community_board_create(
        &state,
        &ctx,
        &session.user,
        &perms,
        CreateBoardInput {
            name,
            description,
            access_level,
            team_id,
            board_kind,
            area,
        },
        None,
    )
    .await
    {
        Ok(summary) => (StatusCode::CREATED, Json(json!({ "board": summary }))).into_response(),
        Err(resp) => resp,
    }
}

/// `PATCH /community/api/boards/{id}` — Admin updates board metadata or active flag.
pub async fn boards_update(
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
        "PATCH /api/boards/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(board_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };

    let pool = state.db.pool();
    let existing = match community_board_row(pool, board_id).await {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut new_name = existing.name.clone();
    let mut new_desc = existing.description.clone();
    let mut new_active = existing.is_active;
    let mut changed = false;

    if let Some(v) = obj.get("name") {
        let Some(s) = v.as_str() else {
            return bad_req("게시판 이름이 잘못되었습니다.");
        };
        let cleaned = clean_single_line_text(s, MAX_BOARD_NAME_LEN);
        if cleaned.is_empty() {
            return bad_req("게시판 이름이 필요합니다.");
        }
        new_name = cleaned;
        changed = true;
    }
    if let Some(v) = obj.get("description") {
        let Some(s) = v.as_str() else {
            return bad_req("설명이 잘못되었습니다.");
        };
        new_desc = clean_plain_text(s, MAX_BOARD_DESC_LEN);
        changed = true;
    }
    if let Some(v) = obj.get("is_active") {
        let Some(b) = v.as_bool() else {
            return bad_req("운영 여부는 true/false여야 합니다.");
        };
        new_active = b;
        changed = true;
    }
    if !changed {
        return bad_req("변경할 내용이 없습니다.");
    }

    let res = sqlx::query(
        "UPDATE community.spaces \
            SET name = $1, description = $2, is_active = $3, updated_at = now() \
          WHERE id = $4 AND kind = 'board'",
    )
    .bind(&new_name)
    .bind(&new_desc)
    .bind(new_active)
    .bind(board_id)
    .execute(pool)
    .await;

    if let Err(err) = res {
        if sql_error_code(&err).as_deref() == Some("23505") {
            return json_err(StatusCode::CONFLICT, "같은 이름의 게시판이 이미 있습니다.");
        }
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "게시판을 수정하지 못했습니다.",
        );
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "board.update",
        Some("board"),
        Some(board_id),
        Some(&new_name),
        "allow",
        None,
        Some(&json!({ "is_active": new_active })),
        "게시판 수정",
    )
    .await;

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let summary = community_board_summary(pool, board_id, &session.user, &perms)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({ "id": board_id, "name": new_name, "is_active": new_active }));

    (StatusCode::OK, Json(json!({ "board": summary }))).into_response()
}

#[derive(Deserialize)]
pub struct BoardPagesQuery {
    pub q: Option<String>,
    pub tag: Option<String>,
    pub sort: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<i32>,
}

/// `GET /community/api/boards/{id}/pages` — Lists visible posts on a board with HMAC cursor paging.
pub async fn board_pages_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<BoardPagesQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/boards/{id}/pages",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(board_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let board = match community_board_row(pool, board_id).await {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_board = to_auth_board_row(&board);
    let (ok, reason) = decide_board_read(&auth_user, &auth_board, &perms);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "board.view",
            Some("board"),
            Some(board_id),
            Some(&board.name),
            "deny",
            Some(reason),
            None,
            "게시판 글 목록 열람 거부",
        )
        .await;
        return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    }

    let sort_raw = query.sort.as_deref().unwrap_or("new").trim();
    let sort = match BoardSort::from_str_opt(sort_raw) {
        Some(s) => s,
        None => return bad_req("잘못된 정렬 기준입니다."),
    };

    let q = query
        .q
        .as_deref()
        .map(|s| clean_single_line_text(s, 100))
        .unwrap_or_default();
    let tag = query
        .tag
        .as_deref()
        .and_then(normalize_tag)
        .unwrap_or_default();
    let limit = query.limit.unwrap_or(BOARD_PAGE_SIZE).clamp(1, BOARD_PAGE_SIZE);

    let decoded = match decode_cursor(
        &state.config.app_secret,
        query.cursor.as_deref(),
        board_id,
        sort,
        &q,
        &tag,
    ) {
        Ok(c) => c,
        Err(_) => return bad_req("잘못된 페이지 커서입니다."),
    };

    let board_summary = community_board_summary(pool, board_id, &session.user, &perms)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({ "id": board_id, "name": board.name }));

    if !q.is_empty() && !long_enough(&q) {
        return (
            StatusCode::OK,
            Json(json!({
                "board": board_summary,
                "pages": [],
                "next_cursor": null,
                "prev_cursor": null,
                "has_next": false,
                "has_prev": false,
                "notice": SEARCH_SHORT_MSG,
                "search_status": "short",
                "search_message": SEARCH_SHORT_MSG,
            })),
        )
            .into_response();
    }

    let visible_where = build_visible_pages_where_literal(&session.user, &perms, true);
    let (sql, params) = match build_board_cursor_sql(
        &visible_where,
        board_id,
        session.user.id,
        sort,
        &q,
        &tag,
        decoded.as_ref(),
        limit,
    ) {
        Ok(res) => res,
        Err(_) => return bad_req("잘못된 페이지 요청입니다."),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시글을 불러오지 못했습니다."),
    };

    if !q.is_empty() {
        let lock_key = format!("qaredi.search:{}", session.user.id);
        let acquired: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))",
        )
        .bind(&lock_key)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(false);
        if !acquired {
            let _ = tx.rollback().await;
            let mut resp = (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": SEARCH_BUSY_MSG,
                    "search_status": "busy",
                    "search_message": SEARCH_BUSY_MSG,
                })),
            )
                .into_response();
            resp.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                axum::http::HeaderValue::from_static("1"),
            );
            return resp;
        }
        let _ = sqlx::query("SET LOCAL statement_timeout = '3000ms'")
            .execute(&mut *tx)
            .await;
    }

    let mut q_exec = sqlx::query(&sql);
    for p in &params {
        q_exec = match p {
            SqlParam::BigInt(v) => q_exec.bind(*v),
            SqlParam::Int(v) => q_exec.bind(*v),
            SqlParam::Text(v) => q_exec.bind(v.as_str()),
            SqlParam::Bool(v) => q_exec.bind(*v),
            SqlParam::Timestamptz(v) => q_exec.bind(v.as_str()),
        };
    }

    let raw_rows = match q_exec.fetch_all(&mut *tx).await {
        Ok(rows) => rows,
        Err(err) => {
            let _ = tx.rollback().await;
            if !q.is_empty() && sql_error_code(&err).as_deref() == Some("57014") {
                return (
                    StatusCode::OK,
                    Json(json!({
                        "board": board_summary,
                        "pages": [],
                        "next_cursor": null,
                        "prev_cursor": null,
                        "has_next": false,
                        "has_prev": false,
                        "notice": SEARCH_TIMEOUT_MSG,
                        "search_status": "timeout",
                        "search_message": SEARCH_TIMEOUT_MSG,
                    })),
                )
                    .into_response();
            }
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "게시글을 불러오지 못했습니다.",
            );
        }
    };
    let _ = tx.commit().await;

    let is_prev = decoded
        .as_ref()
        .is_some_and(|c| c.direction == "prev");
    let has_more_in_dir = raw_rows.len() > limit as usize;
    let mut rows = raw_rows;
    if has_more_in_dir {
        rows.truncate(limit as usize);
    }
    if is_prev {
        rows.reverse();
    }

    let has_next = if is_prev { decoded.is_some() } else { has_more_in_dir };
    let has_prev = if is_prev { has_more_in_dir } else { decoded.is_some() };

    let mut next_cursor: Option<String> = None;
    let mut prev_cursor: Option<String> = None;

    let extract_cursor_row = |row: &sqlx::postgres::PgRow| -> Option<CursorRow> {
        let id: i64 = row.try_get("id").ok()?;
        let views: i32 = row.try_get("views").ok()?;
        let posted_at: DateTime<Utc> = row.try_get("posted_at").ok()?;
        let updated_at: DateTime<Utc> = row.try_get("updated_at").ok()?;
        Some(CursorRow {
            id,
            views,
            posted_at,
            updated_at,
        })
    };

    if has_prev {
        if let Some(first_row) = rows.first().and_then(extract_cursor_row) {
            prev_cursor = encode_cursor(
                &state.config.app_secret,
                board_id,
                sort,
                &q,
                &tag,
                CursorDirection::Prev,
                &first_row,
            )
            .ok();
        }
    }
    if has_next {
        if let Some(last_row) = rows.last().and_then(extract_cursor_row) {
            next_cursor = encode_cursor(
                &state.config.app_secret,
                board_id,
                sort,
                &q,
                &tag,
                CursorDirection::Next,
                &last_row,
            )
            .ok();
        }
    }

    let pages: Vec<Value> = rows
        .iter()
        .map(|row| {
            let public_id: Uuid = row.get("public_id");
            let title: String = row.get("title");
            let icon: Option<String> = row.get("icon");
            let visibility: String = row.get("visibility");
            let created_at: DateTime<Utc> = row.get("created_at");
            let posted_at: DateTime<Utc> = row.get("posted_at");
            let updated_at: DateTime<Utc> = row.get("updated_at");
            let views: i32 = row.get("views");
            let resolved: bool = row.get("resolved");
            let space_kind: String = row.get("space_kind");
            let space_board_kind: Option<String> = row.get("space_board_kind");
            let pub_kind: Option<String> = row.get("pub_kind");
            let pub_board_kind: Option<String> = row.get("pub_board_kind");
            let writer_is_me: bool = row.get("writer_is_me");
            let writer_name: Option<String> = row.get("writer_name");
            let writer_display_name: Option<String> = row.get("writer_display_name");
            let excerpt: Option<String> = row.get("excerpt");
            let tags_val: Option<Value> = row.try_get("tags").ok().flatten();
            let tags = tags_val.unwrap_or_else(|| json!([]));

            let is_anon = (space_kind == "board"
                && space_board_kind.as_deref() == Some("anonymous"))
                || (visibility == "published"
                    && pub_kind.as_deref() == Some("board")
                    && pub_board_kind.as_deref() == Some("anonymous"));

            let writer_obj = if is_anon {
                json!({
                    "username": Value::Null,
                    "display_name": "글쓴이",
                    "anon": true,
                    "is_me": writer_is_me,
                })
            } else {
                let u = writer_name.unwrap_or_else(|| "알 수 없음".to_string());
                let d = writer_display_name.unwrap_or_else(|| u.clone());
                json!({
                    "username": u,
                    "display_name": d,
                    "anon": false,
                    "is_me": writer_is_me,
                })
            };

            let item_kind = if space_kind == "personal" && visibility == "published" {
                "published"
            } else {
                "board"
            };

            json!({
                "id": public_id.to_string(),
                "public_id": public_id.to_string(),
                "title": title,
                "icon": icon,
                "kind": item_kind,
                "visibility": visibility,
                "created_at": created_at.to_rfc3339(),
                "posted_at": format_cursor_date(posted_at),
                "updated_at": updated_at.to_rfc3339(),
                "views": views,
                "resolved": resolved,
                "is_anon": is_anon,
                "writer": writer_obj,
                "excerpt": excerpt.unwrap_or_default(),
                "tags": tags,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "board": board_summary,
            "pages": pages,
            "next_cursor": next_cursor,
            "prev_cursor": prev_cursor,
            "has_next": has_next,
            "has_prev": has_prev,
            "search_status": if q.is_empty() { Value::Null } else { json!("ok") },
            "search_message": Value::Null,
        })),
    )
        .into_response()
}

/// `POST /community/api/boards/{id}/pages` — Creates a new post inside a board.
pub async fn board_pages_create(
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
        "community.write",
        "POST /api/boards/{id}/pages",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(board_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };

    let pool = state.db.pool();
    let board = match community_board_row(pool, board_id).await {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_board = to_auth_board_row(&board);
    let (ok, reason) = decide_board_write(&auth_user, &auth_board, &perms);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.create",
            Some("board"),
            Some(board_id),
            Some(&board.name),
            "deny",
            Some(reason),
            None,
            "게시판 글 작성 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    let raw_title = obj.get("title").and_then(Value::as_str).unwrap_or("");
    let title = clean_single_line_text(raw_title, 120);
    let final_title = if title.is_empty() {
        "제목 없음".to_string()
    } else {
        title
    };

    let tags = match obj.get("tags") {
        Some(tv) => match parse_tags(tv) {
            Ok(t) => t,
            Err(msg) => return bad_req(msg),
        },
        None => Vec::new(),
    };

    let initial_doc = json!({
        "version": 1,
        "blocks": [{
            "id": doc::uuid4(),
            "type": "paragraph",
            "text": []
        }]
    });
    let mut parts: Vec<&str> = Vec::with_capacity(1 + tags.len());
    parts.push(&final_title);
    for t in &tags {
        parts.push(t);
    }
    let (search_text, _) = moa_core::search_text::index_text(&parts);
    let extracted = extract_doc(&initial_doc);

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "글을 만들지 못했습니다."),
    };

    #[derive(FromRow)]
    struct CreatedRow {
        id: i64,
        public_id: Uuid,
    }

    let created = match sqlx::query_as::<_, CreatedRow>(
        "INSERT INTO community.pages \
             (space_id, title, visibility, doc, doc_version, plain_text, search_text, block_count, author_id, last_edited_by) \
         VALUES ($1, $2, 'private', $3, 1, '', $4, 1, $5, $5) \
         RETURNING id, public_id",
    )
    .bind(board_id)
    .bind(&final_title)
    .bind(&initial_doc)
    .bind(&search_text)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "글을 만들지 못했습니다.");
        }
    };

    for tag in &tags {
        if sqlx::query(
            "INSERT INTO community.page_tags (page_id, tag) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(created.id)
        .bind(tag)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "태그를 저장하지 못했습니다.");
        }
    }

    if community_rewrite_derived(
        &mut tx,
        created.id,
        &extracted.block_rows,
        &extracted.link_refs,
    )
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "글을 만들지 못했습니다.");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "글을 만들지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.create",
        Some("page"),
        Some(created.id),
        Some(&target_title_30(&final_title)),
        "allow",
        None,
        Some(&json!({
            "public_id": created.public_id.to_string(),
            "board_id": board_id,
            "is_anon": board.board_kind.as_deref() == Some("anonymous"),
        })),
        "게시판 글 생성",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "page": {
                "id": created.public_id.to_string(),
                "public_id": created.public_id.to_string(),
                "title": final_title,
                "board_id": board_id,
                "tags": tags,
            }
        })),
    )
        .into_response()
}

/// `GET /community/api/boards/{id}/tags` — Lists top 50 visible tags and counts on a board.
pub async fn board_tags(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/boards/{id}/tags",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(board_id) = parse_pos_num(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    };

    let pool = state.db.pool();
    let board = match community_board_row(pool, board_id).await {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_board = to_auth_board_row(&board);
    let (ok, reason) = decide_board_read(&auth_user, &auth_board, &perms);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "board.view",
            Some("board"),
            Some(board_id),
            Some(&board.name),
            "deny",
            Some(reason),
            None,
            "게시판 태그 열람 거부",
        )
        .await;
        return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다.");
    }

    #[derive(FromRow)]
    struct TagRow {
        tag: String,
        cnt: i64,
    }

    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT MIN(t.tag) AS tag, COUNT(DISTINCT p.id)::bigint AS cnt \
           FROM community.page_tags t \
           JOIN community.pages p ON p.id = t.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id ",
    );
    crate::shared_sql::push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE p.deleted_at IS NULL AND p.hidden_at IS NULL AND (p.space_id = ");
    qb.push_bind(board_id);
    qb.push(" OR (p.published_board_id = ");
    qb.push_bind(board_id);
    qb.push(" AND p.visibility = 'published')) AND ");
    crate::shared_sql::community_visible_pages_where(&mut qb, &session.user, &perms);
    qb.push(" GROUP BY t.tag_norm ORDER BY cnt DESC, tag ASC LIMIT 50");

    let rows = match qb.build_query_as::<TagRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "태그 목록을 불러오지 못했습니다.",
            );
        }
    };

    let tags: Vec<Value> = rows
        .into_iter()
        .map(|r| json!({ "tag": r.tag, "count": r.cnt }))
        .collect();

    (StatusCode::OK, Json(json!({ "tags": tags }))).into_response()
}

/// `POST /community/api/pages/{id}/publish` — Publishes a personal space page to a board.
pub async fn pages_publish(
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
        "community.write",
        "POST /api/pages/{id}/publish",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(board_id) = val
        .as_object()
        .and_then(|o| o.get("board_id"))
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(parse_pos_num)))
    else {
        return bad_req("게시판이 필요합니다.");
    };

    let pool = state.db.pool();
    let page = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let board = match community_board_row(pool, board_id).await {
        Ok(Some(b)) => b,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "게시판을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    let auth_board = to_auth_board_row(&board);
    let (ok, reason) = decide_publish(&auth_user, &auth_page, Some(&auth_board));
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.publish",
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string(), "board_id": board_id })),
            "페이지 게시판 게시 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    // Sensitive attachments / wide file refs check before publishing
    if matches!(board.access_level.as_str(), "public" | "internal" | "team") {
        match community_attachments_sensitive(pool, page.id).await {
            Ok(true) => {
                audit_community(
                    &state,
                    &ctx,
                    Some(&session.user),
                    "page.publish",
                    Some("page"),
                    Some(page.id),
                    Some(&target_title_30(&page.title)),
                    "deny",
                    Some("sensitive_attachment"),
                    Some(&json!({ "board_id": board_id })),
                    "민감 첨부파일 포함 페이지 게시 거부",
                )
                .await;
                return json_err(
                    StatusCode::FORBIDDEN,
                    "민감 정보가 포함된 첨부파일이 있는 페이지는 게시판에 게시할 수 없습니다.",
                );
            }
            Ok(false) => {}
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    if let Some(doc_val) = &page.doc {
        let extracted = extract_doc(doc_val);
        match community_file_refs_ok(
            pool,
            &extracted.tbox_file_refs,
            "published",
            page.owner_team_id,
            Some(&board),
        )
        .await
        {
            Ok((true, _)) => {}
            Ok((false, _)) => {
                audit_community(
                    &state,
                    &ctx,
                    Some(&session.user),
                    "page.publish",
                    Some("page"),
                    Some(page.id),
                    Some(&target_title_30(&page.title)),
                    "deny",
                    Some("file_scope_mismatch"),
                    Some(&json!({ "board_id": board_id })),
                    "문서함 파일 권한 불일치로 게시 거부",
                )
                .await;
                return json_err(
                    StatusCode::FORBIDDEN,
                    "게시판 열람 범위와 맞지 않는 문서함 파일 링크가 포함되어 있습니다.",
                );
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시하지 못했습니다."),
    };
    let locked = match community_page_row_by_id(
        &mut *tx,
        page.id,
        &session.user,
        false,
        false,
        true,
    )
    .await
    {
        Ok(Some(r)) => r,
        _ => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
        }
    };

    let (ok2, reason2) = decide_publish(&auth_user, &to_auth_page_row(&locked), Some(&auth_board));
    if !ok2 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason2));
    }

    let pub_from = if locked.visibility == "published" {
        locked.published_from.unwrap_or_else(|| "private".to_string())
    } else {
        locked.visibility.clone()
    };

    if sqlx::query(
        "UPDATE community.pages \
            SET visibility = 'published', \
                published_from = $2, \
                published_board_id = $3, \
                published_at = now(), \
                published_by = $4, \
                updated_at = now() \
          WHERE id = $1",
    )
    .bind(locked.id)
    .bind(&pub_from)
    .bind(board_id)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시하지 못했습니다.");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시하지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.publish",
        Some("page"),
        Some(locked.id),
        Some(&target_title_30(&locked.title)),
        "allow",
        None,
        Some(&json!({
            "public_id": public_id.to_string(),
            "board_id": board_id,
            "published_from": pub_from,
        })),
        "페이지 게시판 게시",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "visibility": "published",
            "published_board_id": board_id,
            "published_from": pub_from,
        })),
    )
        .into_response()
}

/// `POST /community/api/pages/{id}/unpublish` — Withdraws a page from its published board.
pub async fn pages_unpublish(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/pages/{id}/unpublish",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };
    let pool = state.db.pool();

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시를 내리지 못했습니다."),
    };
    let page = match community_page_row(&pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
        }
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    };
    let locked = match community_page_row_by_id(
        &mut *tx,
        page.id,
        &session.user,
        false,
        false,
        true,
    )
    .await
    {
        Ok(Some(r)) => r,
        _ => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
        }
    };

    let auth_user = to_auth_user(&session.user);
    let (ok, reason) = decide_unpublish(&auth_user, &to_auth_page_row(&locked));
    if !ok {
        let _ = tx.rollback().await;
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.unpublish",
            Some("page"),
            Some(locked.id),
            Some(&target_title_30(&locked.title)),
            "deny",
            Some(reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "페이지 게시 내리기 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    let prev_board_id = locked.published_board_id;
    let restore_vis = match locked.published_from.as_deref() {
        Some(v @ ("private" | "team" | "internal")) => v.to_string(),
        _ => "private".to_string(),
    };

    if sqlx::query(
        "UPDATE community.pages \
            SET visibility = $2, \
                published_board_id = NULL, \
                published_from = NULL, \
                published_at = NULL, \
                published_by = NULL, \
                updated_at = now() \
          WHERE id = $1",
    )
    .bind(locked.id)
    .bind(&restore_vis)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시를 내리지 못했습니다.");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "게시를 내리지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.unpublish",
        Some("page"),
        Some(locked.id),
        Some(&target_title_30(&locked.title)),
        "allow",
        None,
        Some(&json!({
            "public_id": public_id.to_string(),
            "board_id": prev_board_id,
            "restored_visibility": restore_vis,
        })),
        "페이지 게시 내림",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "visibility": restore_vis,
        })),
    )
        .into_response()
}

/// `POST`/`DELETE /community/api/pages/{id}/hide` — Hides or unhides a board post.
pub async fn pages_hide(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    method: Method,
    AxumPath(id_str): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let hide = method == Method::POST;
    let route_pattern = if hide {
        "POST /api/pages/{id}/hide"
    } else {
        "DELETE /api/pages/{id}/hide"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        route_pattern,
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };

    let reason_text = body
        .as_ref()
        .and_then(|Json(v)| v.get("reason").and_then(Value::as_str))
        .map(|s| clean_single_line_text(s, 300))
        .unwrap_or_default();

    let pool = state.db.pool();
    let page = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    match community_page_hide_write(&state, &ctx, &session.user, &page, hide, &reason_text, None).await {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(resp) => resp,
    }
}

/// Convenience `POST` wrapper for `pages_hide`.
pub async fn pages_hide_post(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    pages_hide(state, ctx, headers, Method::POST, path, body).await
}

/// Convenience `DELETE` wrapper for `pages_hide`.
pub async fn pages_hide_delete(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
    path: AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    pages_hide(state, ctx, headers, Method::DELETE, path, body).await
}

/// `PUT /community/api/pages/{id}/tags` — Replaces the tags on a board post or personal page.
pub async fn pages_tags_put(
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
        "community.write",
        "PUT /api/pages/{id}/tags",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(public_id) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(tags_val) = val.as_object().and_then(|o| o.get("tags")) else {
        return bad_req("태그 배열이 필요합니다.");
    };
    let tags = match parse_tags(tags_val) {
        Ok(t) => t,
        Err(msg) => return bad_req(msg),
    };

    let pool = state.db.pool();
    let page = match community_page_row(pool, public_id, &session.user).await {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "페이지를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (can_edit, deny_reason) =
        crate::shared_sql::community_authz::decide_page_change(&session.user, &page);
    if !can_edit {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.tags",
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(deny_reason),
            Some(&json!({ "public_id": public_id.to_string() })),
            "페이지 태그 수정 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(deny_reason));
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "태그를 저장하지 못했습니다."),
    };
    if sqlx::query("DELETE FROM community.page_tags WHERE page_id = $1")
        .bind(page.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "태그를 저장하지 못했습니다.");
    }
    for tag in &tags {
        if sqlx::query(
            "INSERT INTO community.page_tags (page_id, tag) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(page.id)
        .bind(tag)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "태그를 저장하지 못했습니다.");
        }
    }
    let mut parts: Vec<&str> = Vec::with_capacity(2 + tags.len());
    parts.push(&page.title);
    parts.push(&page.plain_text);
    for t in &tags {
        parts.push(t);
    }
    let (search_text, _) = moa_core::search_text::index_text(&parts);
    if sqlx::query(
        "UPDATE community.pages SET search_text = $2, updated_at = now() WHERE id = $1",
    )
    .bind(page.id)
    .bind(&search_text)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "태그를 저장하지 못했습니다.");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "태그를 저장하지 못했습니다.");
    }

    let saved_tags = community_page_tags(pool, page.id).await.unwrap_or(tags);

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "page.tags",
        Some("page"),
        Some(page.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&json!({ "public_id": public_id.to_string(), "tags": saved_tags })),
        "페이지 태그 수정",
    )
    .await;

    (StatusCode::OK, Json(json!({ "tags": saved_tags }))).into_response()
}
