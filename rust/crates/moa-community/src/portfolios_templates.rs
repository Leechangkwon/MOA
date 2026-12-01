use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, PermissionSpec};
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
    decide_page_change, decide_page_read, decide_portfolio_add, decide_portfolio_manage,
    decide_portfolio_read, decide_template_delete, decide_template_read, decide_template_save,
    PortfolioRow, TemplateRow, CODE_ADMIN_ALL, CODE_BOARD_MODERATOR, CODE_NOT_FOUND,
    CODE_NOT_MEMBER, CODE_NOT_OWNER, CODE_NOT_PROJECT, CODE_ROLE_NOT_PERMITTED, CODE_SAME_TEAM,
    CODE_TEAM_SCOPE, MSG_FORBIDDEN, MSG_NOT_FOUND, TEMPLATE_SCOPES,
};
use crate::boards_handlers::{target_title_30, to_auth_page_row, to_auth_user};
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_design_prefs, parse_pos_num,
    parse_uuid_str, require_community, sidebar_collapsed, to_page_user, CommunityState,
};
use crate::doc;
use crate::shared_sql::{
    community_embed_hosts_allowed, community_page_row, community_page_row_nodoc,
    community_palette_css_version, community_palette_names, community_search_pages_where,
    community_space_row, effective_share_viewer_id, load_user_permissions, push_share_rank_join,
    PageRow,
};

const COMMUNITY_DOC_STAGE: i32 = 10;

pub const PROJECT_STATUSES: [&str; 5] =
    ["on_track", "at_risk", "off_track", "on_hold", "complete"];
const PROJECT_NOTE_MAX: usize = 280;
const PORTFOLIO_MAX_PER_SPACE: i64 = 50;
const PORTFOLIO_MAX_ITEMS: i64 = 100;
const PORTFOLIO_NAME_MAX: usize = 80;
const PROJECT_COLORS: [&str; 4] = ["peach", "lilac", "mint", "sand"];

const TEMPLATE_LIMIT_PERSONAL: i64 = 50;
const TEMPLATE_LIMIT_TEAM: i64 = 100;
const TEMPLATE_LIMIT_SITE: i64 = 50;
const TEMPLATE_LIMIT_DATABASE: i64 = 20;
const TEMPLATE_NAME_MAX: usize = 60;
const TEMPLATE_PROP_TYPES: [&str; 9] = [
    "text",
    "number",
    "checkbox",
    "url",
    "email",
    "phone",
    "date",
    "select",
    "multi_select",
];

const ATTACHMENT_REF_REFUSED: &str = "이 문서에 올린 첨부만 본문에 넣을 수 있습니다. 다른 문서의 첨부는 그 문서에서 내려받아 이 문서에 다시 올리세요";
const EMBED_REFUSED: &str = "허용 목록에 없는 주소는 임베드할 수 없습니다. 관리자가 등록한 사이트(https)만 넣을 수 있습니다";
const PALETTE_REFUSED: &str = "등록되지 않은 회사 색이 들어 있습니다. 관리자가 팔레트에 등록한 색만 새로 쓸 수 있습니다";

// ─── Shared Helpers ──────────────────────────────────────────────────────────

fn template_limit_for(scope: &str) -> i64 {
    match scope {
        "personal" => TEMPLATE_LIMIT_PERSONAL,
        "team" => TEMPLATE_LIMIT_TEAM,
        "site" => TEMPLATE_LIMIT_SITE,
        "database" => TEMPLATE_LIMIT_DATABASE,
        _ => TEMPLATE_LIMIT_PERSONAL,
    }
}

fn clean_single_line_name(raw: Option<&Value>, max_chars: usize) -> Option<String> {
    let s = raw?.as_str()?;
    let trimmed = s.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || trimmed.chars().count() > max_chars
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn parse_pos_i64_value(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().filter(|&x| x > 0),
        Value::String(s) => {
            if s.is_empty()
                || s.len() > 18
                || !s.bytes().all(|b| b.is_ascii_digit())
                || s.starts_with('0')
            {
                return None;
            }
            s.parse::<i64>().ok().filter(|&x| x > 0)
        }
        _ => None,
    }
}

fn parse_json_object(
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Result<Map<String, Value>, Response> {
    let Ok(Json(val)) = body else {
        return Err(bad_req("잘못된 요청입니다"));
    };
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(bad_req("잘못된 요청입니다")),
    }
}

fn check_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    obj.keys().all(|k| allowed.contains(&k.as_str()))
}

// ─── HTML Shell for Portfolio Page ───────────────────────────────────────────

#[derive(Debug, FromRow)]
struct PickerProjectRow {
    public_id: Uuid,
    title: String,
}

async fn load_portfolio_picker_projects(
    pool: &PgPool,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Vec<PickerProjectRow>, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title \
           FROM community.databases d \
           JOIN community.pages p ON p.id = d.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
           LEFT JOIN community.page_favorites fav ON fav.page_id = p.id AND fav.user_id = ",
    );
    qb.push_bind(viewer.id);
    qb.push(" LEFT JOIN community.page_recent rec ON rec.page_id = p.id AND rec.user_id = ");
    qb.push_bind(viewer.id);
    qb.push(" ");
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    qb.push(" WHERE d.purpose = 'project' AND p.deleted_at IS NULL AND ");
    community_search_pages_where(&mut qb, viewer, perms);
    qb.push(
        " ORDER BY (fav.page_id IS NULL), fav.position, rec.last_viewed_at DESC NULLS LAST, \
                   p.updated_at DESC, p.id DESC \
          LIMIT 100",
    );
    qb.build_query_as::<PickerProjectRow>().fetch_all(pool).await
}

async fn render_work_portfolio_shell(
    state: &CommunityState,
    headers: &HeaderMap,
    session: &SessionUser,
    title: &str,
    body_html: &str,
) -> String {
    let prefs = parse_design_prefs(headers, session.user.high_contrast);
    let collapsed = sidebar_collapsed(headers);
    let page_user = to_page_user(&session.user);
    let csrf = csrf_token(&session.session_id, &state.config.app_secret);

    let app_css = asset_url(&state.config.public_assets_dir, "app.css");
    let comm_css = asset_url(&state.config.public_assets_dir, "community/community.css");
    let palette_ver = community_palette_css_version(state.db.pool())
        .await
        .unwrap_or_else(|_| "0".to_string());
    let palette_href = format!("/community/palette.css?v={}", escape_html(&palette_ver));

    let search_js = asset_url(&state.config.public_assets_dir, "search.js");
    let passkey_js = asset_url(&state.config.public_assets_dir, "passkey.js");
    let app_js = asset_url(&state.config.public_assets_dir, "app.js");
    let editor_js = asset_url(&state.config.public_assets_dir, "community/editor.js");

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
        "community-overview",
        "community",
        session.acting,
        &state.config.repo_root,
    );
    let design_dialog = render_design_dialog(&prefs);
    let help_dialog = render_help_dialog(Some("community-today"));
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
    let write_hidden = if can_community_write(&session.user.role) {
        ""
    } else {
        " hidden"
    };

    format!(
        r##"<!doctype html>
<html lang="ko" data-theme="{theme}" data-theme-explicit="{theme_exp}" data-contrast="{contrast}" data-wordmark="{wordmark}" data-motion="{motion}"{collapsed_attr}>
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="color-scheme" content="light dark">
  <title>{title} — 모아 업무</title>
  <meta name="csrf-token" content="{csrf}">
  <link rel="stylesheet" href="{app_css}">
  <link id="palette-css" rel="stylesheet" href="{palette_href}">
  <link rel="stylesheet" href="{comm_css}">
  <script type="module" src="{editor_js}"></script>
  <script defer src="{search_js}"></script>
  <script defer src="{passkey_js}"></script>
  <script id="app-script" defer src="{app_js}" data-csrf="{csrf}" data-user-id="{uid}" data-role="{role}" data-username="{uname}" data-base="/tbox"></script>
</head>
<body class="community-body" data-service="work" data-app="community" data-page="community-overview" data-area="work" data-help-key="community-today" data-base="/tbox" data-community-base="/community" data-can-write="{can_write_attr}" data-user-id="{uid}" data-user-role="{role}">
  <a class="skip-link" href="#main-content">본문으로 건너뛰기</a>
  <div class="shell">
    <nav class="app-rail" aria-label="모아 앱">{rail_links}</nav>
    <header class="topbar">
      <div class="topbar__left">
        <button id="sidebar-toggle" class="btn btn--icon btn--quiet" type="button" aria-label="사이드바 접기/펼치기" aria-expanded="true"><span class="icon" data-icon="menu"></span></button>
        <a class="brand" href="/community/" aria-label="모아 업무 홈">{wordmark_html}</a>
        <div class="mobile-app-switcher">
          <button id="mobile-app-menu-btn" class="btn btn--quiet btn--small" type="button" aria-haspopup="menu" aria-expanded="false">모아 업무 ▾</button>
          <div id="mobile-app-menu" class="mobile-app-menu" role="menu" hidden>{mobile_links}</div>
        </div>
      </div>
      <div class="topbar__right">
        <button id="comm-search-btn" class="btn btn--quiet btn--small" type="button" aria-keyshortcuts="Control+k Meta+k"><span class="icon" data-icon="search"></span><span>검색</span></button>
        <button id="nav-community-bell" class="btn btn--icon btn--quiet" type="button" aria-label="받은 알림" aria-haspopup="dialog" aria-controls="notify-dialog"><span class="icon" data-icon="bell"></span><span id="nav-community-bell-count" class="badge badge--internal" hidden></span></button>
        {shell_tools}
      </div>
    </header>
    <aside id="sidebar" class="sidebar" aria-label="업무 탐색">
      <div class="sidebar__section">
        <nav class="nav" aria-label="주요 메뉴">
          <a class="nav__item" href="/community/"><span>업무 홈</span></a>
          <a class="nav__item" href="/community/my-tasks"><span>내 작업</span></a>
          <a class="nav__item" href="/community/workspace"><span>문서 · 공간</span></a>
          <a class="nav__item" href="/community/cafe"><span>우리 공간 · 카페</span></a>
        </nav>
      </div>
      <details id="nav-community-fav-box" data-sidebar-group open hidden>
        <summary class="nav-title">즐겨찾기</summary>
        <nav id="nav-community-fav" class="nav" aria-label="즐겨찾기"></nav>
      </details>
      <details id="nav-community-recent-group" data-sidebar-group>
        <summary id="nav-community-recent-title" class="nav-title" hidden>최근</summary>
        <nav id="nav-community-recent" class="nav" aria-label="최근 본 페이지" hidden></nav>
      </details>
      <details id="nav-work-projects-group" data-sidebar-group>
        <summary id="nav-work-projects-title" class="nav-title" hidden>프로젝트</summary>
        <nav id="nav-work-projects" class="nav" aria-label="프로젝트" hidden></nav>
      </details>
      <details id="nav-work-portfolios-group" data-sidebar-group open>
        <summary id="nav-work-portfolios-title" class="nav-title" hidden>포트폴리오</summary>
        <nav id="nav-work-portfolios" class="nav" aria-label="포트폴리오" hidden></nav>
      </details>
      <details id="nav-community-teams-group" data-sidebar-group open>
        <summary id="nav-community-team-title" class="nav-title" hidden>팀</summary>
        <nav id="nav-community-teams" class="nav" aria-label="팀 공간" hidden></nav>
      </details>
      <details id="nav-community-documents-box" data-sidebar-group>
        <summary class="nav-title">문서</summary>
        <nav class="nav" aria-label="문서">
          <a id="nav-community-home" class="nav__item" href="/community/workspace"><span class="icon" data-icon="files"></span><span>내 문서</span></a>
          <div id="nav-community-tree" class="nav-tree-box"></div>
          <a class="nav__item" href="/community/procedures"><span class="icon" data-icon="log"></span><span>절차서</span></a>
        </nav>
      </details>
      <details id="nav-community-boards-group" data-sidebar-group open>
        <summary id="nav-community-board-title" class="nav-title" hidden>게시판</summary>
        <nav id="nav-community-boards" class="nav" aria-label="게시판" hidden></nav>
      </details>
      <details id="nav-community-shared-group" data-sidebar-group open>
        <summary id="nav-community-shared-title" class="nav-title" hidden>공유받은 페이지</summary>
        <nav id="nav-community-shared" class="nav" aria-label="공유받은 페이지" hidden></nav>
      </details>
      <details id="nav-community-more-box" data-sidebar-group>
        <summary class="nav-title">더보기</summary>
        <nav class="nav" aria-label="더보기">
          <a class="nav__item" href="/community/automations"><span class="icon" data-icon="log"></span><span>자동 작업</span></a>
          <a class="nav__item" href="/community/suggestions"{write_hidden}><span class="icon" data-icon="files"></span><span>내 제안</span></a>
          <a class="nav__item" href="/community/integrations"><span class="icon" data-icon="link"></span><span>공유·연동 설정</span></a>
          <a id="nav-community-trash" class="nav__item" href="/community/workspace?trash=1"{write_hidden}><span class="icon" data-icon="trash"></span><span>내 휴지통</span></a>
        </nav>
      </details>
    </aside>
    <main id="main-content" class="main" tabindex="-1">
      {body_html}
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
        title = escape_html(title),
        csrf = escape_html(&csrf),
        uid = session.user.id,
        role = escape_html(&session.user.role),
        uname = escape_html(&session.user.username),
        wordmark_html = render_moa_wordmark(),
    )
}

/// Renders the portfolio HTML skeleton (`GET /community/portfolios/{id}`).
/// Matches `src/community/handlers/portfolio_page.php`.
pub async fn portfolio_page(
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
        "GET /portfolios/{id}",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(portfolio_uuid) = parse_uuid_str(&id_str) else {
        let html = render_work_portfolio_shell(
            &state,
            &headers,
            &session,
            "포트폴리오",
            r##"<section class="empty-state"><h1>찾을 수 없습니다</h1><p class="muted">삭제되었거나 볼 수 있는 권한이 없습니다.</p><a class="btn" href="/community/">업무 홈으로</a></section>"##,
        )
        .await;
        return no_store_html(StatusCode::NOT_FOUND, html);
    };

    let pool = state.db.pool();
    let choices = if can_community_write(&session.user.role) {
        let perms = match load_user_permissions(pool, &session.user.role).await {
            Ok(p) => p,
            Err(_) => {
                return no_store_html(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류".to_string())
            }
        };
        load_portfolio_picker_projects(pool, &session.user, &perms)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut options_html = String::new();
    for ch in &choices {
        let _ = writeln!(
            options_html,
            r#"              <option value="{}">{}</option>"#,
            escape_html(&ch.public_id.to_string()),
            escape_html(&ch.title)
        );
    }
    let empty_choices_note = if choices.is_empty() {
        "\n          <p class=\"muted\">넣을 수 있는 프로젝트가 없어요. 먼저 프로젝트를 만들어 보세요.</p>"
    } else {
        ""
    };

    let pf_id_esc = escape_html(&portfolio_uuid.to_string());
    let body = format!(
        r##"    <div id="work-portfolio" class="work-stack" data-portfolio-id="{pf_id_esc}">
      <header class="page-head">
        <div class="page-head__text">
          <h1 id="portfolio-title" class="page-head__title">포트폴리오</h1>
          <p id="portfolio-sub" class="page-head__sub"></p>
        </div>
        <div class="page-head__actions">
          <button type="button" class="btn btn--quiet" data-help-open>
            <span class="icon" data-icon="help"></span><span>사용 방법</span>
          </button>
          <details id="portfolio-more" class="menu">
            <summary class="btn btn--quiet"><span class="icon" data-icon="chevron"></span>더보기</summary>
            <div class="menu__list">
              <button id="portfolio-rename" class="menu__item" type="button" aria-haspopup="dialog" hidden><span class="icon" data-icon="edit"></span>이름 바꾸기</button>
              <hr class="menu__sep">
              <button id="portfolio-delete" class="menu__item menu__item--danger" type="button" hidden><span class="icon" data-icon="trash"></span>포트폴리오 지우기</button>
            </div>
          </details>
          <button id="portfolio-add" class="btn" type="button" aria-haspopup="dialog" hidden>
            <span class="icon" data-icon="plus"></span><span>프로젝트 넣기</span>
          </button>
        </div>
      </header>

      <p id="msg" class="msg" role="alert" aria-live="polite"></p>

      <div class="notice notice--recommend" id="portfolio-info">
        <p>내가 볼 수 있는 프로젝트와 작업만 보여요. 진행률도 내가 볼 수 있는 작업만 세어서 사람마다 숫자가 다를 수 있어요.</p>
        <p id="portfolio-counts" class="toolbar" aria-label="상태별 프로젝트 수"></p>
      </div>

      <div class="table-wrap">
        <table id="portfolio-table" class="files">
          <thead>
            <tr><th scope="col">이름</th><th scope="col">상태</th><th scope="col">진행률</th><th scope="col">담당</th><th scope="col">마감</th><th scope="col">최근 상태 글</th><th scope="col" class="actions"><span class="narrow-hide">동작</span></th></tr>
          </thead>
          <tbody id="portfolio-rows"></tbody>
        </table>
      </div>
      <p id="portfolio-empty" class="muted" hidden>아직 넣은 프로젝트가 없어요.</p>
      <button id="portfolio-add-row" class="btn btn--quiet btn--small" type="button" aria-haspopup="dialog" hidden>
        <span class="icon" data-icon="plus"></span><span>프로젝트 넣기<span class="narrow-hide"> — 내가 볼 수 있는 프로젝트만 고를 수 있어요</span></span>
      </button>

      <dialog id="portfolio-add-dialog" class="modal modal--form" aria-labelledby="portfolio-add-title">
        <div class="modal__head">
          <h2 id="portfolio-add-title" class="modal__title">프로젝트 넣기</h2>
          <button class="btn btn--icon btn--plain" type="button" data-portfolio-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
        </div>
        <form id="portfolio-add-form" class="modal__body form" method="dialog">
          <p class="help">내가 볼 수 있는 프로젝트만 고를 수 있어요. 넣어도 그 프로젝트를 볼 수 있는 사람은 바뀌지 않아요.</p>
          <label class="field field--full">
            <span class="field__label">프로젝트</span>
            <select id="portfolio-add-pick" required>
{options_html}            </select>
          </label>{empty_choices_note}
        </form>
        <div class="form-actions">
          <p id="portfolio-add-msg" class="msg" role="alert" aria-live="polite"></p>
          <button class="btn btn--quiet" type="button" data-portfolio-close>닫기</button>
          <button class="btn" type="submit" form="portfolio-add-form">넣기</button>
        </div>
      </dialog>

      <dialog id="portfolio-rename-dialog" class="modal modal--form" aria-labelledby="portfolio-rename-title">
        <div class="modal__head">
          <h2 id="portfolio-rename-title" class="modal__title">이름 바꾸기</h2>
          <button class="btn btn--icon btn--plain" type="button" data-portfolio-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
        </div>
        <form id="portfolio-rename-form" class="modal__body form" method="dialog">
          <label class="field field--full">
            <span class="field__label">포트폴리오 이름</span>
            <input id="portfolio-rename-input" type="text" maxlength="80" autocomplete="off" required>
          </label>
        </form>
        <div class="form-actions">
          <p id="portfolio-rename-msg" class="msg" role="alert" aria-live="polite"></p>
          <button class="btn btn--quiet" type="button" data-portfolio-close>닫기</button>
          <button class="btn" type="submit" form="portfolio-rename-form">바꾸기</button>
        </div>
      </dialog>
    </div>"##
    );

    let html = render_work_portfolio_shell(&state, &headers, &session, "포트폴리오", &body).await;
    no_store_html(StatusCode::OK, html)
}

// ─── Portfolios API (portfolios.php) ─────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
struct DbPortfolioRow {
    id: i64,
    public_id: Uuid,
    space_id: i64,
    name: String,
    created_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    space_kind: String,
    space_team_id: Option<i64>,
    space_name: String,
}

impl DbPortfolioRow {
    fn to_auth(&self) -> PortfolioRow {
        PortfolioRow {
            id: self.id,
            deleted_at: self.deleted_at,
            space_kind: self.space_kind.clone(),
            space_team_id: self.space_team_id,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.public_id,
            "name": self.name,
            "space": {
                "id": self.space_id,
                "name": self.space_name,
            },
            "created_at": self.created_at,
        })
    }

    fn audit_detail(&self, extra: Option<Map<String, Value>>) -> Value {
        let mut d = Map::new();
        d.insert(
            "portfolio_name".to_string(),
            json!(target_title_30(&self.name)),
        );
        d.insert("space_id".to_string(), json!(self.space_id));
        if let Some(ex) = extra {
            for (k, v) in ex {
                d.insert(k, v);
            }
        }
        Value::Object(d)
    }
}

async fn fetch_portfolio_row<'e, E>(
    ex: E,
    public_id: Uuid,
    lock: bool,
) -> Result<Option<DbPortfolioRow>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let suffix = if lock { " FOR UPDATE OF pf" } else { "" };
    let sql = format!(
        "SELECT pf.id, pf.public_id, pf.space_id, pf.name, pf.created_at, pf.deleted_at, \
                s.kind AS space_kind, s.team_id AS space_team_id, s.name AS space_name \
           FROM community.portfolios pf \
           JOIN community.spaces s ON s.id = pf.space_id \
          WHERE pf.public_id = $1{suffix}"
    );
    sqlx::query_as::<_, DbPortfolioRow>(&sql)
        .bind(public_id)
        .fetch_optional(ex)
        .await
}

async fn insert_portfolio_event<'e, E>(
    ex: E,
    portfolio_id: i64,
    kind: &str,
    page_id: Option<i64>,
    from_value: Option<&str>,
    to_value: Option<&str>,
    by_user_id: i64,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    sqlx::query(
        "INSERT INTO community.portfolio_events \
             (portfolio_id, kind, page_id, from_value, to_value, by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(portfolio_id)
    .bind(kind)
    .bind(page_id)
    .bind(from_value)
    .bind(to_value)
    .bind(by_user_id)
    .execute(ex)
    .await?;
    Ok(())
}

#[derive(Debug, FromRow)]
struct PortfolioItemQueryRow {
    public_id: Uuid,
    title: String,
    icon: Option<String>,
    due_date: Option<NaiveDate>,
    space_kind: String,
    owner_name: Option<String>,
    owner_display_name: Option<String>,
    author_name: Option<String>,
    author_display_name: Option<String>,
    db_id: i64,
    db_color: Option<String>,
    st_status: Option<String>,
    st_note: Option<String>,
    st_at: Option<DateTime<Utc>>,
}

async fn load_portfolio_items(
    pool: &PgPool,
    portfolio_id: i64,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<(Vec<Value>, usize, Value), sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title, p.icon, p.due_date, s.kind AS space_kind, \
                owner.username AS owner_name, owner.display_name AS owner_display_name, \
                author.username AS author_name, author.display_name AS author_display_name, \
                d.id AS db_id, d.color AS db_color, \
                st.status AS st_status, st.note AS st_note, st.at AS st_at \
           FROM community.portfolio_items i \
           JOIN community.pages p ON p.id = i.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN public.users author ON author.id = p.author_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
           JOIN community.databases d ON d.page_id = p.id \
           LEFT JOIN LATERAL ( \
               SELECT u.status, u.note, u.at \
                 FROM community.project_status_updates u \
                WHERE u.page_id = p.id \
                ORDER BY u.at DESC, u.id DESC \
                LIMIT 1 \
           ) st ON true ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    qb.push(" WHERE i.portfolio_id = ");
    qb.push_bind(portfolio_id);
    qb.push(" AND p.deleted_at IS NULL AND ");
    community_search_pages_where(&mut qb, viewer, perms);
    qb.push(" ORDER BY i.position, i.added_at, p.id");

    let rows = qb
        .build_query_as::<PortfolioItemQueryRow>()
        .fetch_all(pool)
        .await?;

    let db_ids: Vec<i64> = rows.iter().map(|r| r.db_id).collect();
    let mut progress: HashMap<i64, (i64, i64)> = HashMap::new();
    if !db_ids.is_empty() {
        #[derive(FromRow)]
        struct ProgRow {
            database_id: i64,
            total: i64,
            done: i64,
        }
        let mut pqb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT p.database_id, \
                    count(*)::bigint AS total, \
                    count(*) FILTER (WHERE p.status = 'done')::bigint AS done \
               FROM community.pages p \
               JOIN community.spaces s ON s.id = p.space_id \
               LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
               LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
        );
        push_share_rank_join(&mut pqb, effective_share_viewer_id(viewer));
        pqb.push(" WHERE p.database_id = ANY(");
        pqb.push_bind(db_ids);
        pqb.push(") AND p.deleted_at IS NULL AND ");
        community_search_pages_where(&mut pqb, viewer, perms);
        pqb.push(" GROUP BY p.database_id");
        for g in pqb.build_query_as::<ProgRow>().fetch_all(pool).await? {
            progress.insert(g.database_id, (g.done, g.total));
        }
    }

    let mut by_status: HashMap<&str, i64> = HashMap::new();
    for k in PROJECT_STATUSES {
        by_status.insert(k, 0);
    }
    by_status.insert("none", 0);

    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let personal = r.space_kind == "personal";
        let owner_name = if personal {
            r.owner_name.as_deref()
        } else {
            r.author_name.as_deref()
        };
        let owner_display = if personal {
            r.owner_display_name.as_deref()
        } else {
            r.author_display_name.as_deref()
        };
        let st_key = r.st_status.as_deref().unwrap_or("none");
        if let Some(c) = by_status.get_mut(st_key) {
            *c += 1;
        }
        let status_json = match (&r.st_status, r.st_at) {
            (Some(st), Some(at)) => json!({
                "status": st,
                "note": r.st_note.as_deref().unwrap_or(""),
                "at": at,
            }),
            _ => Value::Null,
        };
        let (done, total) = progress.get(&r.db_id).copied().unwrap_or((0, 0));
        let owner_json = owner_name.map(|un| {
            json!({
                "username": un,
                "display_name": owner_display,
            })
        });
        items.push(json!({
            "project": {
                "id": r.public_id,
                "title": r.title,
                "icon": r.icon,
                "color": r.db_color.as_deref().filter(|c| PROJECT_COLORS.contains(c)),
            },
            "status": status_json,
            "progress": {
                "done": done,
                "total": total,
            },
            "owner": owner_json,
            "due": r.due_date.map(|d| d.to_string()),
        }));
    }

    let total = items.len();
    let by_status_json = json!({
        "on_track": by_status["on_track"],
        "at_risk": by_status["at_risk"],
        "off_track": by_status["off_track"],
        "on_hold": by_status["on_hold"],
        "complete": by_status["complete"],
        "none": by_status["none"],
    });
    Ok((items, total, by_status_json))
}

/// Lists portfolios in a team space (`GET /community/api/spaces/{num}/portfolios`).
pub async fn portfolios_space_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(num_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/spaces/{num}/portfolios",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(space_id) = parse_pos_num(&num_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let space = match community_space_row(pool, space_id).await {
        Ok(Some(s)) => s,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let as_pf = PortfolioRow {
        id: 0,
        deleted_at: None,
        space_kind: space.kind.clone(),
        space_team_id: space.team_id,
    };
    let (may_read, read_code) = decide_portfolio_read(&auth_user, &as_pf);
    let space_title = target_title_30(&space.name);
    if !may_read {
        if read_code == CODE_NOT_MEMBER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "portfolio.read",
                Some("space"),
                Some(space.id),
                Some(&space_title),
                "deny",
                Some(CODE_NOT_MEMBER),
                Some(&json!({ "space_id": space.id, "scope": "list" })),
                "포트폴리오 목록 조회 거부",
            )
            .await;
        }
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if read_code == CODE_ADMIN_ALL {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.read",
            Some("space"),
            Some(space.id),
            Some(&space_title),
            "allow",
            None,
            Some(&json!({ "space_id": space.id, "scope": "list", "granted_by": read_code })),
            "관리자 권한으로 포트폴리오 목록 조회",
        )
        .await;
    }

    #[derive(FromRow)]
    struct ListRow {
        public_id: Uuid,
        name: String,
        created_at: DateTime<Utc>,
    }
    let rows = match sqlx::query_as::<_, ListRow>(
        "SELECT pf.public_id, pf.name, pf.created_at \
           FROM community.portfolios pf \
          WHERE pf.space_id = $1 AND pf.deleted_at IS NULL \
          ORDER BY lower(pf.name), pf.id \
          LIMIT 50",
    )
    .bind(space.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.public_id,
                "name": r.name,
                "created_at": r.created_at,
            })
        })
        .collect();
    let can_create = decide_portfolio_manage(&auth_user, &as_pf).0;

    (
        StatusCode::OK,
        Json(json!({
            "space": {
                "id": space.id,
                "name": space.name,
                "kind": space.kind,
            },
            "portfolios": list,
            "can_create": can_create,
        })),
    )
        .into_response()
}

/// Creates a portfolio in a team space (`POST /community/api/portfolios`).
pub async fn portfolios_create(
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
        "POST /api/portfolios",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let obj = match parse_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    if !check_allowed_keys(&obj, &["space", "name"])
        || !obj.contains_key("space")
        || !obj.contains_key("name")
    {
        return bad_req("잘못된 요청입니다");
    }
    let Some(space_id) = obj.get("space").and_then(parse_pos_i64_value) else {
        return bad_req("잘못된 요청입니다");
    };
    let Some(name) = clean_single_line_name(obj.get("name"), PORTFOLIO_NAME_MAX) else {
        return bad_req("잘못된 요청입니다");
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let locked: Option<i64> =
        match sqlx::query_scalar("SELECT id FROM community.spaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(space_id)
            .fetch_optional(&mut *tx)
            .await
        {
            Ok(r) => r,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
    if locked.is_none() {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let space = match community_space_row(pool, space_id).await {
        Ok(Some(s)) => s,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let as_pf = PortfolioRow {
        id: 0,
        deleted_at: None,
        space_kind: space.kind.clone(),
        space_team_id: space.team_id,
    };
    let (may_manage, manage_code) = decide_portfolio_manage(&auth_user, &as_pf);
    if !may_manage {
        let visible = decide_portfolio_read(&auth_user, &as_pf).0;
        let _ = tx.rollback().await;
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.create",
            Some("portfolio"),
            None,
            Some(&target_title_30(&name)),
            "deny",
            Some(manage_code),
            Some(&json!({
                "portfolio_name": target_title_30(&name),
                "space_id": space_id,
                "space_name": target_title_30(&space.name),
            })),
            "포트폴리오 만들기 거부",
        )
        .await;
        return if visible {
            json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN)
        } else {
            json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND)
        };
    }

    let count: i64 = match sqlx::query_scalar(
        "SELECT count(*)::bigint FROM community.portfolios WHERE space_id = $1 AND deleted_at IS NULL",
    )
    .bind(space_id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if count >= PORTFOLIO_MAX_PER_SPACE {
        let _ = tx.rollback().await;
        return bad_req("팀 공간 하나에 포트폴리오는 50개까지 만들 수 있습니다");
    }

    let dup: Option<i32> = match sqlx::query_scalar(
        "SELECT 1 FROM community.portfolios \
          WHERE space_id = $1 AND deleted_at IS NULL AND lower(name) = lower($2)",
    )
    .bind(space_id)
    .bind(&name)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(d) => d,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if dup.is_some() {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "같은 이름의 포트폴리오가 이미 있습니다");
    }

    #[derive(FromRow)]
    struct CreatedPf {
        id: i64,
        public_id: Uuid,
        space_id: i64,
        name: String,
        created_at: DateTime<Utc>,
    }
    let pf = match sqlx::query_as::<_, CreatedPf>(
        "INSERT INTO community.portfolios (space_id, name, created_by) \
         VALUES ($1, $2, $3) \
         RETURNING id, public_id, space_id, name, created_at",
    )
    .bind(space_id)
    .bind(&name)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if insert_portfolio_event(&mut *tx, pf.id, "create", None, None, Some(&name), session.user.id)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "portfolio.create",
        Some("portfolio"),
        Some(pf.id),
        Some(&target_title_30(&pf.name)),
        "allow",
        None,
        Some(&json!({
            "portfolio_name": target_title_30(&pf.name),
            "space_id": pf.space_id,
            "granted_by": manage_code,
            "space_name": target_title_30(&space.name),
        })),
        "포트폴리오 만들기",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "portfolio": {
                "id": pf.public_id,
                "name": pf.name,
                "space": {
                    "id": space.id,
                    "name": space.name,
                },
                "created_at": pf.created_at,
            },
            "can_manage": true,
        })),
    )
        .into_response()
}

/// Gets a single portfolio with visible project items, counts, and progress (`GET /community/api/portfolios/{id}`).
pub async fn portfolios_get(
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
        "GET /api/portfolios/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(pf_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let Some(pf) = (match fetch_portfolio_row(pool, pf_uuid, false).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_user = to_auth_user(&session.user);
    let pf_auth = pf.to_auth();
    let (may_read, read_code) = decide_portfolio_read(&auth_user, &pf_auth);
    if !may_read {
        if read_code == CODE_NOT_MEMBER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "portfolio.read",
                Some("portfolio"),
                Some(pf.id),
                Some(&target_title_30(&pf.name)),
                "deny",
                Some(CODE_NOT_MEMBER),
                Some(&pf.audit_detail(None)),
                "포트폴리오 조회 거부",
            )
            .await;
        }
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if read_code == CODE_ADMIN_ALL {
        let mut ex = Map::new();
        ex.insert("scope".to_string(), json!("portfolio"));
        ex.insert("granted_by".to_string(), json!(read_code));
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.read",
            Some("portfolio"),
            Some(pf.id),
            Some(&target_title_30(&pf.name)),
            "allow",
            None,
            Some(&pf.audit_detail(Some(ex))),
            "관리자 권한으로 포트폴리오 조회",
        )
        .await;
    }

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let (items, total, by_status) = match load_portfolio_items(pool, pf.id, &session.user, &perms).await
    {
        Ok(d) => d,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let can_manage = decide_portfolio_manage(&auth_user, &pf_auth).0;

    (
        StatusCode::OK,
        Json(json!({
            "portfolio": pf.to_json(),
            "can_manage": can_manage,
            "total": total,
            "by_status": by_status,
            "items": items,
        })),
    )
        .into_response()
}

/// Renames a portfolio (`PATCH /community/api/portfolios/{id}`).
pub async fn portfolios_update(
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
        "PATCH /api/portfolios/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let obj = match parse_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    if obj.len() != 1 || !obj.contains_key("name") {
        return bad_req("잘못된 요청입니다");
    }
    let Some(name) = clean_single_line_name(obj.get("name"), PORTFOLIO_NAME_MAX) else {
        return bad_req("잘못된 요청입니다");
    };
    let Some(pf_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(mut pf) = (match fetch_portfolio_row(&mut *tx, pf_uuid, true).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_user = to_auth_user(&session.user);
    let pf_auth = pf.to_auth();
    let (may_read, read_code) = decide_portfolio_read(&auth_user, &pf_auth);
    if !may_read {
        let _ = tx.rollback().await;
        if read_code == CODE_NOT_MEMBER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "portfolio.rename",
                Some("portfolio"),
                Some(pf.id),
                Some(&target_title_30(&pf.name)),
                "deny",
                Some(CODE_NOT_MEMBER),
                Some(&pf.audit_detail(None)),
                "포트폴리오 이름 변경 거부",
            )
            .await;
        }
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let (may_manage, manage_code) = decide_portfolio_manage(&auth_user, &pf_auth);
    if !may_manage {
        let _ = tx.rollback().await;
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.rename",
            Some("portfolio"),
            Some(pf.id),
            Some(&target_title_30(&pf.name)),
            "deny",
            Some(manage_code),
            Some(&pf.audit_detail(None)),
            "포트폴리오 이름 변경 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if name == pf.name {
        let _ = tx.rollback().await;
        return (
            StatusCode::OK,
            Json(json!({ "portfolio": pf.to_json(), "changed": false })),
        )
            .into_response();
    }

    if sqlx::query("SELECT id FROM community.spaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(pf.space_id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let dup: Option<i32> = match sqlx::query_scalar(
        "SELECT 1 FROM community.portfolios \
          WHERE space_id = $1 AND deleted_at IS NULL AND lower(name) = lower($2) AND id <> $3",
    )
    .bind(pf.space_id)
    .bind(&name)
    .bind(pf.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(d) => d,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if dup.is_some() {
        let _ = tx.rollback().await;
        return json_err(StatusCode::CONFLICT, "같은 이름의 포트폴리오가 이미 있습니다");
    }

    let old_name = pf.name.clone();
    if sqlx::query(
        "UPDATE community.portfolios SET name = $1 WHERE id = $2 AND deleted_at IS NULL",
    )
    .bind(&name)
    .bind(pf.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if insert_portfolio_event(
        &mut *tx,
        pf.id,
        "rename",
        None,
        Some(&old_name),
        Some(&name),
        session.user.id,
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    pf.name = name.clone();
    let mut ex = Map::new();
    ex.insert("granted_by".to_string(), json!(manage_code));
    ex.insert(
        "from_value".to_string(),
        json!(target_title_30(&old_name)),
    );
    ex.insert("to_value".to_string(), json!(target_title_30(&name)));
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "portfolio.rename",
        Some("portfolio"),
        Some(pf.id),
        Some(&target_title_30(&pf.name)),
        "allow",
        None,
        Some(&pf.audit_detail(Some(ex))),
        "포트폴리오 이름 변경",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({ "portfolio": pf.to_json(), "changed": true })),
    )
        .into_response()
}

/// Soft-deletes a portfolio (`DELETE /community/api/portfolios/{id}`).
/// Note: `tbox_app` has no `DELETE` privilege on `community.portfolios`, so this updates `deleted_at`.
pub async fn portfolios_delete(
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
        "DELETE /api/portfolios/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(pf_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(pf) = (match fetch_portfolio_row(&mut *tx, pf_uuid, true).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_user = to_auth_user(&session.user);
    let pf_auth = pf.to_auth();
    let (may_read, read_code) = decide_portfolio_read(&auth_user, &pf_auth);
    if !may_read {
        let _ = tx.rollback().await;
        if read_code == CODE_NOT_MEMBER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "portfolio.delete",
                Some("portfolio"),
                Some(pf.id),
                Some(&target_title_30(&pf.name)),
                "deny",
                Some(CODE_NOT_MEMBER),
                Some(&pf.audit_detail(None)),
                "포트폴리오 삭제 거부",
            )
            .await;
        }
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let (may_manage, manage_code) = decide_portfolio_manage(&auth_user, &pf_auth);
    if !may_manage {
        let _ = tx.rollback().await;
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.delete",
            Some("portfolio"),
            Some(pf.id),
            Some(&target_title_30(&pf.name)),
            "deny",
            Some(manage_code),
            Some(&pf.audit_detail(None)),
            "포트폴리오 삭제 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if sqlx::query(
        "UPDATE community.portfolios SET deleted_at = now() WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(pf.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if insert_portfolio_event(
        &mut *tx,
        pf.id,
        "delete",
        None,
        Some(&pf.name),
        None,
        session.user.id,
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let mut ex = Map::new();
    ex.insert("granted_by".to_string(), json!(manage_code));
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "portfolio.delete",
        Some("portfolio"),
        Some(pf.id),
        Some(&target_title_30(&pf.name)),
        "allow",
        None,
        Some(&pf.audit_detail(Some(ex))),
        "포트폴리오 삭제",
    )
    .await;

    (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
}

/// Adds a project to a portfolio (`POST /community/api/portfolios/{id}/items`).
pub async fn portfolio_item_add(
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
        "POST /api/portfolios/{id}/items",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let obj = match parse_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    if obj.len() != 1 {
        return bad_req("잘못된 요청입니다");
    }
    let Some(project_uuid) = obj
        .get("project")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("잘못된 요청입니다");
    };
    let Some(pf_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(pf) = (match fetch_portfolio_row(&mut *tx, pf_uuid, true).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_user = to_auth_user(&session.user);
    let pf_auth = pf.to_auth();
    let (may_read, read_code) = decide_portfolio_read(&auth_user, &pf_auth);
    if !may_read {
        let _ = tx.rollback().await;
        if read_code == CODE_NOT_MEMBER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "portfolio.add",
                Some("portfolio"),
                Some(pf.id),
                Some(&target_title_30(&pf.name)),
                "deny",
                Some(CODE_NOT_MEMBER),
                Some(&pf.audit_detail(None)),
                "포트폴리오 항목 추가 거부",
            )
            .await;
        }
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let Some(project) = (match community_page_row_nodoc(pool, project_uuid, &session.user).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let proj_auth = to_auth_page_row(&project);
    let (may_add, add_code) = decide_portfolio_add(&auth_user, &pf_auth, &proj_auth, &perms);
    if !may_add {
        let _ = tx.rollback().await;
        if add_code == CODE_NOT_PROJECT {
            return bad_req("프로젝트만 포트폴리오에 넣을 수 있습니다");
        }
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.add",
            Some("portfolio"),
            Some(pf.id),
            Some(&target_title_30(&pf.name)),
            "deny",
            Some(add_code),
            Some(&pf.audit_detail(None)),
            "포트폴리오 항목 추가 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let exists: Option<i32> = match sqlx::query_scalar(
        "SELECT 1 FROM community.portfolio_items WHERE portfolio_id = $1 AND page_id = $2",
    )
    .bind(pf.id)
    .bind(project.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(e) => e,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if exists.is_some() {
        let _ = tx.rollback().await;
        return (StatusCode::OK, Json(json!({ "added": false }))).into_response();
    }

    let count: i64 = match sqlx::query_scalar(
        "SELECT count(*)::bigint FROM community.portfolio_items WHERE portfolio_id = $1",
    )
    .bind(pf.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if count >= PORTFOLIO_MAX_ITEMS {
        let _ = tx.rollback().await;
        return bad_req("포트폴리오 하나에 프로젝트는 100개까지 넣을 수 있습니다");
    }

    if sqlx::query(
        "INSERT INTO community.portfolio_items (portfolio_id, page_id, position, added_by) \
         SELECT $1, $2, COALESCE(max(position), 0) + 1, $3 \
           FROM community.portfolio_items WHERE portfolio_id = $1",
    )
    .bind(pf.id)
    .bind(project.id)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if insert_portfolio_event(
        &mut *tx,
        pf.id,
        "add",
        Some(project.id),
        None,
        None,
        session.user.id,
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let mut ex = Map::new();
    ex.insert("granted_by".to_string(), json!(add_code));
    ex.insert(
        "page_title".to_string(),
        json!(target_title_30(&project.title)),
    );
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "portfolio.add",
        Some("portfolio"),
        Some(pf.id),
        Some(&target_title_30(&pf.name)),
        "allow",
        None,
        Some(&pf.audit_detail(Some(ex))),
        "포트폴리오 항목 추가",
    )
    .await;

    (StatusCode::CREATED, Json(json!({ "added": true }))).into_response()
}

/// Removes a project from a portfolio (`DELETE /community/api/portfolios/{id}/items/{project_id}`).
pub async fn portfolio_item_remove(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, project_id_str)): AxumPath<(String, String)>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/portfolios/{id}/items/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let (Some(pf_uuid), Some(proj_uuid)) = (
        parse_uuid_str(&id_str),
        parse_uuid_str(&project_id_str),
    ) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let Some(pf) = (match fetch_portfolio_row(&mut *tx, pf_uuid, true).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_user = to_auth_user(&session.user);
    let pf_auth = pf.to_auth();
    let (may_read, read_code) = decide_portfolio_read(&auth_user, &pf_auth);
    if !may_read {
        let _ = tx.rollback().await;
        if read_code == CODE_NOT_MEMBER {
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "portfolio.remove",
                Some("portfolio"),
                Some(pf.id),
                Some(&target_title_30(&pf.name)),
                "deny",
                Some(CODE_NOT_MEMBER),
                Some(&pf.audit_detail(None)),
                "포트폴리오 항목 제거 거부",
            )
            .await;
        }
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let (may_manage, manage_code) = decide_portfolio_manage(&auth_user, &pf_auth);
    if !may_manage {
        let _ = tx.rollback().await;
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "portfolio.remove",
            Some("portfolio"),
            Some(pf.id),
            Some(&target_title_30(&pf.name)),
            "deny",
            Some(manage_code),
            Some(&pf.audit_detail(None)),
            "포트폴리오 항목 제거 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    #[derive(FromRow)]
    struct FoundItem {
        id: i64,
        title: String,
    }
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.id, p.title \
           FROM community.portfolio_items i \
           JOIN community.pages p ON p.id = i.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE i.portfolio_id = ");
    qb.push_bind(pf.id);
    qb.push(" AND p.public_id = ");
    qb.push_bind(proj_uuid);
    qb.push(" AND p.deleted_at IS NULL AND ");
    community_search_pages_where(&mut qb, &session.user, &perms);

    let item = match qb.build_query_as::<FoundItem>().fetch_optional(&mut *tx).await {
        Ok(Some(it)) => it,
        Ok(None) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("DELETE FROM community.portfolio_items WHERE portfolio_id = $1 AND page_id = $2")
        .bind(pf.id)
        .bind(item.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if insert_portfolio_event(
        &mut *tx,
        pf.id,
        "remove",
        Some(item.id),
        None,
        None,
        session.user.id,
    )
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let mut ex = Map::new();
    ex.insert("granted_by".to_string(), json!(manage_code));
    ex.insert("page_title".to_string(), json!(target_title_30(&item.title)));
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "portfolio.remove",
        Some("portfolio"),
        Some(pf.id),
        Some(&target_title_30(&pf.name)),
        "allow",
        None,
        Some(&pf.audit_detail(Some(ex))),
        "포트폴리오 항목 제거",
    )
    .await;

    (StatusCode::OK, Json(json!({ "removed": true }))).into_response()
}

// ─── Project Status (project_status.php) ─────────────────────────────────────

async fn history_read_gate(
    state: &CommunityState,
    ctx: &RequestContext,
    viewer: &UserRow,
    public_id: Uuid,
    perms: &[PermissionSpec],
) -> Result<(PageRow, &'static str), Response> {
    let row = match community_page_row_nodoc(state.db.pool(), public_id, viewer).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND)),
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };

    let page_title = target_title_30(&row.title);
    let auth_user = to_auth_user(viewer);
    let auth_page = to_auth_page_row(&row);
    let (may_read, read_code) = decide_page_read(&auth_user, &auth_page, perms);
    if !may_read {
        if read_code == CODE_NOT_FOUND {
            return Err(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND));
        }
        if read_code == CODE_NOT_OWNER {
            audit_community(
                state,
                ctx,
                Some(viewer),
                "page.read",
                Some("page"),
                Some(row.id),
                Some(&page_title),
                "deny",
                Some(CODE_NOT_OWNER),
                Some(&json!({ "page_title": page_title })),
                "페이지 열기 거부",
            )
            .await;
        } else {
            tracing::warn!(
                request_id = %ctx.request_id,
                code = read_code,
                "community page.read deny (unmapped history gate code)"
            );
        }
        return Err(json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN));
    }

    if read_code == CODE_ADMIN_ALL
        || read_code == CODE_SAME_TEAM
        || (read_code == CODE_BOARD_MODERATOR && row.space_kind == "personal")
    {
        audit_community(
            state,
            ctx,
            Some(viewer),
            "page.read",
            Some("page"),
            Some(row.id),
            Some(&page_title),
            "allow",
            None,
            Some(&json!({ "granted_by": read_code, "page_title": page_title })),
            "페이지 이력 열람",
        )
        .await;
    }

    Ok((row, read_code))
}

#[derive(Debug, Deserialize)]
pub struct ProjectStatusQuery {
    pub limit: Option<String>,
}

/// Lists immutable project status updates (`GET /community/api/projects/{id}/status`).
pub async fn project_status_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    Query(query): Query<ProjectStatusQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/projects/{id}/status",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let limit: i64 = match query.limit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => 20,
        Some(raw) => match parse_pos_num(raw).filter(|&n| n <= 50) {
            Some(n) => n,
            None => return bad_req("잘못된 요청입니다"),
        },
    };

    let Some(page_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (row, _) = match history_read_gate(&state, &ctx, &session.user, page_uuid, &perms).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    if row.db_self_id.is_none() || row.db_self_purpose.as_deref() != Some("project") {
        return bad_req("프로젝트에서만 상태를 쓰고 볼 수 있습니다");
    }

    #[derive(FromRow)]
    struct StatusRow {
        status: String,
        note: String,
        at: DateTime<Utc>,
        by_name: Option<String>,
        by_display_name: Option<String>,
    }
    let rows = match sqlx::query_as::<_, StatusRow>(
        "SELECT u.status, u.note, u.at, b.username AS by_name, b.display_name AS by_display_name \
           FROM community.project_status_updates u \
           LEFT JOIN public.users b ON b.id = u.by_user_id \
          WHERE u.page_id = $1 \
          ORDER BY u.at DESC, u.id DESC \
          LIMIT $2",
    )
    .bind(row.id)
    .bind(limit)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let updates: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "status": r.status,
                "note": r.note,
                "at": r.at,
                "by": r.by_name.map(|un| json!({
                    "username": un,
                    "display_name": r.by_display_name,
                })),
            })
        })
        .collect();
    let current = updates.first().cloned().unwrap_or(Value::Null);

    (
        StatusCode::OK,
        Json(json!({
            "current": current,
            "updates": updates,
        })),
    )
        .into_response()
}

/// Appends an immutable project status update (`POST /community/api/projects/{id}/status`).
/// `tbox_app` only has `SELECT, INSERT` on `community.project_status_updates`.
pub async fn project_status_create(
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
        "POST /api/projects/{id}/status",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let obj = match parse_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    if !check_allowed_keys(&obj, &["status", "note"]) || !obj.contains_key("status") {
        return bad_req("잘못된 요청입니다");
    }
    let Some(want_status) = obj
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| PROJECT_STATUSES.contains(s))
    else {
        return bad_req("잘못된 요청입니다");
    };
    let want_note = match obj.get("note") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => {
            if s.chars().any(|c| c.is_control() && c != '\n')
                || s.chars().count() > PROJECT_NOTE_MAX
            {
                return bad_req("잘못된 요청입니다");
            }
            s.clone()
        }
        Some(_) => return bad_req("잘못된 요청입니다"),
    };

    let Some(page_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let (row, _) = match history_read_gate(&state, &ctx, &session.user, page_uuid, &perms).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    let page_title = target_title_30(&row.title);
    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&row);
    let (may_change, change_code) = decide_page_change(&auth_user, &auth_page, &perms);
    if !may_change {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "project.status",
            Some("page"),
            Some(row.id),
            Some(&page_title),
            "deny",
            Some(change_code),
            Some(&json!({ "page_title": page_title, "status": want_status })),
            "프로젝트 상태 변경 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    if row.db_self_id.is_none() || row.db_self_purpose.as_deref() != Some("project") {
        return bad_req("프로젝트에서만 상태를 쓰고 볼 수 있습니다");
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    #[derive(FromRow)]
    struct InsertedStatus {
        status: String,
        note: String,
        at: DateTime<Utc>,
    }
    let ins = match sqlx::query_as::<_, InsertedStatus>(
        "INSERT INTO community.project_status_updates (page_id, status, note, by_user_id) \
         VALUES ($1, $2, $3, $4) \
         RETURNING status, note, at",
    )
    .bind(row.id)
    .bind(want_status)
    .bind(&want_note)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "project.status",
        Some("page"),
        Some(row.id),
        Some(&page_title),
        "allow",
        None,
        Some(&json!({
            "granted_by": change_code,
            "page_title": page_title,
            "status": want_status,
        })),
        "프로젝트 상태 기록",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "status": {
                "status": ins.status,
                "note": ins.note,
                "at": ins.at,
                "by": {
                    "username": session.user.username,
                    "display_name": session.user.display_name,
                },
            }
        })),
    )
        .into_response()
}

// ─── Templates (templates_*.php) ─────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
pub struct DbTemplateRow {
    pub id: i64,
    pub public_id: Uuid,
    pub scope: String,
    pub owner_user_id: Option<i64>,
    pub team_id: Option<i64>,
    pub database_id: Option<i64>,
    pub name: String,
    pub title: String,
    pub icon: Option<String>,
    pub doc: Value,
    pub properties: Value,
    pub seed_key: Option<String>,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub created_by_name: Option<String>,
    pub created_by_display_name: Option<String>,
    pub team_name: Option<String>,
    pub db_public_id: Option<Uuid>,
    pub db_page_public_id: Option<Uuid>,
}

impl DbTemplateRow {
    pub fn to_auth(&self) -> TemplateRow {
        TemplateRow {
            id: self.id,
            scope: self.scope.clone(),
            owner_user_id: self.owner_user_id,
            team_id: self.team_id,
            created_by: self.created_by,
            deleted_at: self.deleted_at,
        }
    }
}

const TEMPLATE_SELECT_SQL: &str = "\
SELECT t.id, t.public_id, t.scope, t.owner_user_id, t.team_id, t.database_id, \
       t.name, t.title, t.icon, t.doc, t.properties, t.seed_key, \
       t.created_by, t.created_at, t.deleted_at, \
       u.username AS created_by_name, u.display_name AS created_by_display_name, \
       tm.name AS team_name, d.public_id AS db_public_id, dp.public_id AS db_page_public_id \
  FROM community.templates t \
  LEFT JOIN public.users u        ON u.id  = t.created_by \
  LEFT JOIN public.teams tm       ON tm.id = t.team_id \
  LEFT JOIN community.databases d ON d.id  = t.database_id \
  LEFT JOIN community.pages dp    ON dp.id = d.page_id";

pub async fn fetch_template_row(
    pool: &PgPool,
    public_id: Uuid,
) -> Result<Option<DbTemplateRow>, sqlx::Error> {
    let sql = format!("{TEMPLATE_SELECT_SQL} WHERE t.public_id = $1");
    sqlx::query_as::<_, DbTemplateRow>(&sql)
        .bind(public_id)
        .fetch_optional(pool)
        .await
}

async fn fetch_template_db_page(
    pool: &PgPool,
    tpl: &DbTemplateRow,
    viewer: &UserRow,
) -> Result<Option<PageRow>, sqlx::Error> {
    if tpl.scope != "database" {
        return Ok(None);
    }
    let Some(db_page_uuid) = tpl.db_page_public_id else {
        return Ok(None);
    };
    community_page_row_nodoc(pool, db_page_uuid, viewer).await
}

fn template_out(
    tpl: &DbTemplateRow,
    viewer: &UserRow,
    db_page: Option<&PageRow>,
    perms: &[PermissionSpec],
    with_body: bool,
) -> Value {
    let by = tpl.created_by_name.as_deref().map(|un| {
        json!({
            "username": un,
            "display_name": tpl.created_by_display_name,
        })
    });
    let auth_user = to_auth_user(viewer);
    let auth_tpl = tpl.to_auth();
    let auth_db_page = db_page.map(to_auth_page_row);
    let can_delete = can_community_write(&viewer.role)
        && decide_template_delete(&auth_user, &auth_tpl, auth_db_page.as_ref(), perms).0;

    let team_val = if tpl.scope == "team" {
        json!(tpl.team_name.as_deref().unwrap_or(""))
    } else {
        Value::Null
    };
    let db_val = if tpl.scope == "database" {
        json!(tpl
            .db_public_id
            .map(|u| u.to_string())
            .unwrap_or_default())
    } else {
        Value::Null
    };

    let mut out = Map::new();
    out.insert("id".to_string(), json!(tpl.public_id));
    out.insert("name".to_string(), json!(tpl.name));
    out.insert("title".to_string(), json!(tpl.title));
    out.insert("icon".to_string(), json!(tpl.icon));
    out.insert("scope".to_string(), json!(tpl.scope));
    out.insert("team".to_string(), team_val);
    out.insert("database".to_string(), db_val);
    out.insert("created_by".to_string(), json!(by));
    out.insert("created_at".to_string(), json!(tpl.created_at));
    out.insert("can_delete".to_string(), json!(can_delete));

    if with_body {
        let doc_val = if tpl.doc.is_object() {
            tpl.doc.clone()
        } else {
            doc::empty_doc()
        };
        let props_val = if tpl.properties.is_object() {
            tpl.properties.clone()
        } else {
            json!({})
        };
        out.insert("doc".to_string(), doc_val);
        out.insert("properties".to_string(), props_val);
    }
    Value::Object(out)
}

fn is_valid_calendar_date_str(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() == 10 {
        return NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok();
    }
    if bytes.len() == 16 && bytes[10] == b'T' {
        let Ok(_) = NaiveDate::parse_from_str(&s[..10], "%Y-%m-%d") else {
            return false;
        };
        let h_ok = s[11..13].parse::<u32>().is_ok_and(|h| h <= 23);
        let m_ok = bytes[13] == b':' && s[14..16].parse::<u32>().is_ok_and(|m| m <= 59);
        return h_ok && m_ok;
    }
    false
}

fn is_valid_email_basic(s: &str) -> bool {
    if s.is_empty() || s.len() > 254 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') || !domain.contains('.') {
        return false;
    }
    !domain.starts_with('.') && !domain.ends_with('.') && !domain.contains("..")
}

fn clean_template_prop_value(prop: &Map<String, Value>, val: &Value) -> Option<Value> {
    if val.is_null() {
        return None;
    }
    let ptype = prop.get("type").and_then(Value::as_str)?;
    match ptype {
        "text" => {
            let s = val.as_str()?;
            if s.chars().count() > 2000 || s.chars().any(|c| c.is_control() && c != '\n') {
                return None;
            }
            if s.trim().is_empty() {
                None
            } else {
                Some(Value::String(s.to_string()))
            }
        }
        "number" => {
            let n = val.as_f64()?;
            if !n.is_finite() || n.abs() > 1e15 {
                return None;
            }
            Some(val.clone())
        }
        "checkbox" => val.as_bool().map(Value::Bool),
        "url" => {
            let s = val.as_str()?;
            if s.len() > 2000 || s.bytes().any(|b| b < 0x20 || b == 0x7f) {
                return None;
            }
            let lower = s.to_ascii_lowercase();
            let rest = lower
                .strip_prefix("https://")
                .or_else(|| lower.strip_prefix("http://"))?;
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            if host.is_empty() || s.chars().any(char::is_whitespace) {
                return None;
            }
            Some(Value::String(s.to_string()))
        }
        "email" => {
            let s = val.as_str()?;
            if is_valid_email_basic(s) {
                Some(Value::String(s.to_string()))
            } else {
                None
            }
        }
        "phone" => {
            let s = val.as_str()?;
            if s.is_empty()
                || s.len() > 30
                || !s.chars().all(|c| {
                    c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | ' ' | '.')
                })
                || !s.chars().any(|c| c.is_ascii_digit())
            {
                return None;
            }
            Some(Value::String(s.to_string()))
        }
        "date" => {
            let obj = val.as_object()?;
            if obj.keys().any(|k| k != "start" && k != "end") {
                return None;
            }
            let start = obj.get("start").and_then(Value::as_str)?;
            if !is_valid_calendar_date_str(start) {
                return None;
            }
            match obj.get("end") {
                None | Some(Value::Null) => Some(json!({ "start": start })),
                Some(Value::String(end)) => {
                    if !is_valid_calendar_date_str(end) || end.as_str() < start {
                        return None;
                    }
                    Some(json!({ "start": start, "end": end }))
                }
                Some(_) => None,
            }
        }
        "select" => {
            let s = val.as_str()?;
            let opts = prop.get("options").and_then(Value::as_array)?;
            if opts.iter().any(|o| o.as_str() == Some(s)) {
                Some(Value::String(s.to_string()))
            } else {
                None
            }
        }
        "multi_select" => {
            let arr = val.as_array()?;
            if arr.len() > 20 {
                return None;
            }
            let opts = prop.get("options").and_then(Value::as_array)?;
            let mut out: Vec<Value> = Vec::new();
            let mut seen = HashSet::new();
            for item in arr {
                let s = item.as_str()?;
                if !opts.iter().any(|o| o.as_str() == Some(s)) || !seen.insert(s) {
                    return None;
                }
                out.push(Value::String(s.to_string()));
            }
            if out.is_empty() {
                None
            } else {
                Some(Value::Array(out))
            }
        }
        _ => None,
    }
}

/// Filters a database row's `properties` object to values safe for templates
/// (excluding `person`, `relation`, `file`, and stale schema keys).
pub fn filter_template_props(schema: &Value, props: Option<&Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(schema_arr) = schema.as_array() else {
        return out;
    };
    let Some(props_obj) = props.and_then(Value::as_object) else {
        return out;
    };
    for (k, v) in props_obj {
        let Some(prop_obj) = schema_arr.iter().find_map(|item| {
            let m = item.as_object()?;
            if m.get("key").and_then(Value::as_str) == Some(k.as_str()) {
                Some(m)
            } else {
                None
            }
        }) else {
            continue;
        };
        let Some(ptype) = prop_obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !TEMPLATE_PROP_TYPES.contains(&ptype) {
            continue;
        }
        if let Some(cleaned) = clean_template_prop_value(prop_obj, v) {
            out.insert(k.clone(), cleaned);
        }
    }
    out
}

async fn template_refuse(
    state: &CommunityState,
    ctx: &RequestContext,
    viewer: &UserRow,
    tpl: &DbTemplateRow,
    code: &str,
    action: &str,
) -> Response {
    let known = if action == "template.delete" {
        [CODE_NOT_OWNER, CODE_ROLE_NOT_PERMITTED].as_slice()
    } else {
        [CODE_NOT_OWNER, CODE_NOT_MEMBER, CODE_ROLE_NOT_PERMITTED].as_slice()
    };
    let mapped = if known.contains(&code) {
        code
    } else {
        CODE_NOT_OWNER
    };
    let name = target_title_30(&tpl.name);
    audit_community(
        state,
        ctx,
        Some(viewer),
        action,
        Some("template"),
        Some(tpl.id),
        Some(&name),
        "deny",
        Some(mapped),
        Some(&json!({ "template_name": name, "scope": tpl.scope })),
        "템플릿 접근 거부",
    )
    .await;
    json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN)
}

#[derive(Debug, Deserialize)]
pub struct TemplatesListQuery {
    pub database: Option<String>,
}

/// Lists readable templates (`GET /community/api/templates[?database=]`).
pub async fn templates_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<TemplatesListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/templates",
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
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let auth_user = to_auth_user(&session.user);

    let db_raw = query.database.as_deref().map(str::trim).unwrap_or("");
    let (rows, db_page): (Vec<DbTemplateRow>, Option<PageRow>) = if !db_raw.is_empty() {
        let Some(db_uuid) = parse_uuid_str(db_raw) else {
            return bad_req("잘못된 요청입니다");
        };
        #[derive(FromRow)]
        struct DbInfo {
            id: i64,
            page_public_id: Uuid,
        }
        let db_info = match sqlx::query_as::<_, DbInfo>(
            "SELECT d.id, p.public_id AS page_public_id \
               FROM community.databases d \
               JOIN community.pages p ON p.id = d.page_id \
              WHERE d.public_id = $1",
        )
        .bind(db_uuid)
        .fetch_optional(pool)
        .await
        {
            Ok(Some(d)) => d,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        let db_page = match community_page_row_nodoc(pool, db_info.page_public_id, &session.user).await
        {
            Ok(Some(p)) => p,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        let auth_db_page = to_auth_page_row(&db_page);
        if !decide_page_read(&auth_user, &auth_db_page, &perms).0 {
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        if !decide_page_change(&auth_user, &auth_db_page, &perms).0 {
            let db_title = target_title_30(&db_page.title);
            audit_community(
                &state,
                &ctx,
                Some(&session.user),
                "template.list",
                Some("page"),
                Some(db_page.id),
                Some(&db_title),
                "deny",
                Some(CODE_NOT_OWNER),
                Some(&json!({ "page_title": db_title, "scope": "database" })),
                "데이터베이스 템플릿 목록 조회 거부",
            )
            .await;
            return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
        }

        let sql = format!(
            "{TEMPLATE_SELECT_SQL} \
             WHERE t.deleted_at IS NULL AND t.scope = 'database' AND t.database_id = $1 \
             ORDER BY t.created_at DESC, t.id DESC \
             LIMIT 100"
        );
        let list = match sqlx::query_as::<_, DbTemplateRow>(&sql)
            .bind(db_info.id)
            .fetch_all(pool)
            .await
        {
            Ok(r) => r,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        (list, Some(db_page))
    } else {
        let sql = format!(
            "{TEMPLATE_SELECT_SQL} \
             WHERE t.deleted_at IS NULL \
               AND ((t.scope = 'personal' AND t.owner_user_id = $1) \
                 OR (t.scope = 'team' AND t.team_id = $2) \
                 OR (t.scope = 'site' AND $3)) \
             ORDER BY CASE t.scope WHEN 'site' THEN 0 WHEN 'team' THEN 1 ELSE 2 END, \
                      t.created_at DESC, t.id DESC \
             LIMIT 300"
        );
        let list = match sqlx::query_as::<_, DbTemplateRow>(&sql)
            .bind(session.user.id)
            .bind(session.user.team_id)
            .bind(can_community_write(&session.user.role))
            .fetch_all(pool)
            .await
        {
            Ok(r) => r,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        (list, None)
    };

    let auth_db_page = db_page.as_ref().map(to_auth_page_row);
    let mut out = Vec::new();
    for tpl in &rows {
        let auth_tpl = tpl.to_auth();
        if !decide_template_read(&auth_user, &auth_tpl, auth_db_page.as_ref(), &perms).0 {
            continue;
        }
        out.push(template_out(
            tpl,
            &session.user,
            db_page.as_ref(),
            &perms,
            false,
        ));
    }

    (
        StatusCode::OK,
        Json(json!({
            "templates": out,
            "limits": {
                "personal": TEMPLATE_LIMIT_PERSONAL,
                "team": TEMPLATE_LIMIT_TEAM,
                "site": TEMPLATE_LIMIT_SITE,
                "database": TEMPLATE_LIMIT_DATABASE,
            },
        })),
    )
        .into_response()
}

/// Saves a page (or database row) as a template (`POST /community/api/templates`).
pub async fn templates_create(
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
        "POST /api/templates",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let obj = match parse_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    if !check_allowed_keys(&obj, &["page_id", "name", "scope"]) {
        return bad_req("잘못된 요청입니다");
    }
    let Some(page_uuid) = obj
        .get("page_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("잘못된 요청입니다");
    };
    let Some(raw_name) = obj.get("name").and_then(Value::as_str) else {
        return bad_req("잘못된 요청입니다");
    };
    let name = raw_name.trim().to_string();
    if name.is_empty()
        || name.chars().count() > TEMPLATE_NAME_MAX
        || name.chars().any(char::is_control)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "템플릿 이름은 1~60자입니다",
                "reason": "bad_name",
            })),
        )
            .into_response();
    }
    let scope = match obj.get("scope") {
        None => "personal",
        Some(Value::String(s)) if TEMPLATE_SCOPES.contains(&s.as_str()) => s.as_str(),
        Some(_) => return bad_req("잘못된 요청입니다"),
    };

    let pool = state.db.pool();
    let Some(row) = (match community_page_row(pool, page_uuid, &session.user).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    if row.deleted_at.is_some() || row.purged_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&row);
    let page_title = target_title_30(&row.title);

    if !decide_page_read(&auth_user, &auth_page, &perms).0 {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "page.read",
            Some("page"),
            Some(row.id),
            Some(&page_title),
            "deny",
            Some(CODE_NOT_OWNER),
            Some(&json!({ "page_title": page_title })),
            "페이지 열기 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    let (db_page, db_schema) = if scope == "database" && row.database_id.is_some() {
        if let Some(db_page_uuid) = row.db_row_page_public_id {
            let p = match community_page_row_nodoc(pool, db_page_uuid, &session.user).await {
                Ok(r) => r,
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            };
            (p, row.db_row_schema.clone())
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };
    let auth_db_page = db_page.as_ref().map(to_auth_page_row);

    let (may_save, save_code) =
        decide_template_save(&auth_user, &auth_page, scope, auth_db_page.as_ref(), &perms);
    if !may_save {
        match save_code {
            "db_page" => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "데이터베이스 페이지는 템플릿으로 저장하지 않습니다 (행을 행 템플릿으로 저장합니다)",
                        "reason": "db_page",
                    })),
                )
                    .into_response();
            }
            CODE_TEAM_SCOPE => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "팀 공간의 페이지만 팀 템플릿이 됩니다",
                        "reason": CODE_TEAM_SCOPE,
                    })),
                )
                    .into_response();
            }
            "too_narrow" => {
                let msg = if scope == "site" {
                    "사내 전체에 열린 페이지만 사이트 기본 템플릿이 됩니다"
                } else {
                    "데이터베이스보다 좁게 닫힌 행은 행 템플릿이 되지 않습니다"
                };
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": msg, "reason": "too_narrow" })),
                )
                    .into_response();
            }
            "not_row" => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "데이터베이스의 행만 행 템플릿이 됩니다",
                        "reason": "not_row",
                    })),
                )
                    .into_response();
            }
            CODE_NOT_FOUND => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
            _ => {
                let deny_code = if matches!(save_code, CODE_NOT_MEMBER | CODE_ROLE_NOT_PERMITTED) {
                    save_code
                } else {
                    CODE_NOT_OWNER
                };
                audit_community(
                    &state,
                    &ctx,
                    Some(&session.user),
                    "template.create",
                    Some("page"),
                    Some(row.id),
                    Some(&page_title),
                    "deny",
                    Some(deny_code),
                    Some(&json!({ "page_title": page_title, "scope": scope })),
                    "템플릿 저장 거부",
                )
                .await;
                return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
            }
        }
    }

    let empty = doc::empty_doc();
    let src_doc = row.doc.as_ref().unwrap_or(&empty);
    let (tpl_doc, dropped) = doc::template_body(src_doc);
    let check = doc::validate_doc(&tpl_doc, COMMUNITY_DOC_STAGE);
    let extracted = doc::extract(&tpl_doc);
    if !check.ok || !extracted.files.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "이 페이지의 본문은 템플릿으로 담을 수 없습니다",
                "reason": "bad_doc",
            })),
        )
            .into_response();
    }
    if !extracted.atts.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": ATTACHMENT_REF_REFUSED,
                "reason": "bad_attachment_ref",
            })),
        )
            .into_response();
    }

    let allowed_embeds: HashSet<String> = match community_embed_hosts_allowed(pool).await {
        Ok(v) => v.into_iter().collect(),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if extracted
        .embeds
        .iter()
        .any(|h| !allowed_embeds.contains(&h.to_ascii_lowercase()))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": EMBED_REFUSED,
                "reason": "embed_not_allowed",
            })),
        )
            .into_response();
    }

    let allowed_palettes: HashSet<String> = match community_palette_names(pool).await {
        Ok(v) => v.into_iter().collect(),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if extracted
        .palette_names
        .iter()
        .any(|p| !allowed_palettes.contains(p))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": PALETTE_REFUSED,
                "reason": "palette_not_found",
            })),
        )
            .into_response();
    }

    let max_bytes = doc::limit("doc_bytes").unwrap_or(1_048_576);
    if serde_json::to_vec(&tpl_doc)
        .map(|b| b.len() > max_bytes)
        .unwrap_or(true)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "본문이 너무 커서 템플릿으로 담을 수 없습니다",
                "reason": "too_large",
            })),
        )
            .into_response();
    }

    let props_map = if scope == "database" {
        if let Some(ref schema_val) = db_schema {
            filter_template_props(schema_val, row.properties.as_ref())
        } else {
            Map::new()
        }
    } else {
        Map::new()
    };
    let props_count = props_map.len();
    let props_val = Value::Object(props_map);

    let owner_id = if scope == "personal" {
        Some(session.user.id)
    } else {
        None
    };
    let team_id = if scope == "team" {
        row.space_team_id
    } else {
        None
    };
    let db_id = if scope == "database" {
        row.database_id
    } else {
        None
    };
    let limit_key = owner_id.or(team_id).or(db_id).unwrap_or(0);
    let limit = template_limit_for(scope);
    let lock_key = format!("community.templates:{scope}:{limit_key}");

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(&lock_key)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let current_count: i64 = match scope {
        "site" => {
            sqlx::query_scalar(
                "SELECT count(*)::bigint FROM community.templates WHERE scope = 'site' AND deleted_at IS NULL",
            )
            .fetch_one(&mut *tx)
            .await
        }
        "personal" => {
            sqlx::query_scalar(
                "SELECT count(*)::bigint FROM community.templates WHERE scope = 'personal' AND deleted_at IS NULL AND owner_user_id = $1",
            )
            .bind(owner_id)
            .fetch_one(&mut *tx)
            .await
        }
        "team" => {
            sqlx::query_scalar(
                "SELECT count(*)::bigint FROM community.templates WHERE scope = 'team' AND deleted_at IS NULL AND team_id = $1",
            )
            .bind(team_id)
            .fetch_one(&mut *tx)
            .await
        }
        "database" => {
            sqlx::query_scalar(
                "SELECT count(*)::bigint FROM community.templates WHERE scope = 'database' AND deleted_at IS NULL AND database_id = $1",
            )
            .bind(db_id)
            .fetch_one(&mut *tx)
            .await
        }
        _ => Ok(0),
    }
    .unwrap_or(0);

    if current_count >= limit {
        let _ = tx.rollback().await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("이 범위에는 템플릿을 {limit}개까지 둡니다"),
                "reason": "too_many_templates",
            })),
        )
            .into_response();
    }

    let icon_opt = row.icon.as_deref().filter(|s| !s.is_empty());
    let new_public_id: Uuid = match sqlx::query_scalar(
        "INSERT INTO community.templates \
             (scope, owner_user_id, team_id, database_id, name, title, icon, doc, properties, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         RETURNING public_id",
    )
    .bind(scope)
    .bind(owner_id)
    .bind(team_id)
    .bind(db_id)
    .bind(&name)
    .bind(&row.title)
    .bind(icon_opt)
    .bind(&tpl_doc)
    .bind(&props_val)
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(id) => id,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "template.create",
        Some("page"),
        Some(row.id),
        Some(&page_title),
        "allow",
        None,
        Some(&json!({
            "page_title": page_title,
            "template_name": target_title_30(&name),
            "scope": scope,
            "granted_by": save_code,
            "dropped_blocks": dropped,
            "prop_count": props_count,
        })),
        "템플릿 저장",
    )
    .await;

    let tpl_json = match fetch_template_row(pool, new_public_id).await {
        Ok(Some(t)) => template_out(&t, &session.user, db_page.as_ref(), &perms, false),
        _ => Value::Null,
    };

    (
        StatusCode::CREATED,
        Json(json!({
            "template": tpl_json,
            "dropped_blocks": dropped,
        })),
    )
        .into_response()
}

/// Gets a single template with full `doc` and `properties` (`GET /community/api/templates/{id}`).
pub async fn templates_get(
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
        "GET /api/templates/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(tpl_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let Some(tpl) = (match fetch_template_row(pool, tpl_uuid).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    if tpl.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let db_page = match fetch_template_db_page(pool, &tpl, &session.user).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_tpl = tpl.to_auth();
    let auth_db_page = db_page.as_ref().map(to_auth_page_row);
    let (may, code) = decide_template_read(&auth_user, &auth_tpl, auth_db_page.as_ref(), &perms);
    if !may {
        if code == CODE_NOT_FOUND {
            return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
        }
        return template_refuse(&state, &ctx, &session.user, &tpl, code, "template.read").await;
    }

    (
        StatusCode::OK,
        Json(json!({
            "template": template_out(&tpl, &session.user, db_page.as_ref(), &perms, true),
        })),
    )
        .into_response()
}

/// Soft-deletes a template (`DELETE /community/api/templates/{id}`).
/// Note: `tbox_app` has no `DELETE` privilege on `community.templates`, so this sets `deleted_at` and `deleted_by`.
pub async fn templates_delete(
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
        "DELETE /api/templates/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(tpl_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let Some(tpl) = (match fetch_template_row(pool, tpl_uuid).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    if tpl.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    let db_page = match fetch_template_db_page(pool, &tpl, &session.user).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_tpl = tpl.to_auth();
    let auth_db_page = db_page.as_ref().map(to_auth_page_row);
    let (may_del, del_code) =
        decide_template_delete(&auth_user, &auth_tpl, auth_db_page.as_ref(), &perms);
    if !may_del {
        let (may_read, read_code) =
            decide_template_read(&auth_user, &auth_tpl, auth_db_page.as_ref(), &perms);
        if !may_read {
            if read_code == CODE_NOT_FOUND {
                return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
            }
            return template_refuse(&state, &ctx, &session.user, &tpl, read_code, "template.read")
                .await;
        }
        return template_refuse(&state, &ctx, &session.user, &tpl, del_code, "template.delete")
            .await;
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let affected = match sqlx::query(
        "UPDATE community.templates \
            SET deleted_at = now(), deleted_by = $1 \
          WHERE id = $2 AND deleted_at IS NULL",
    )
    .bind(session.user.id)
    .bind(tpl.id)
    .execute(&mut *tx)
    .await
    {
        Ok(res) => res.rows_affected(),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if affected != 1 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let tpl_name = target_title_30(&tpl.name);
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "template.delete",
        Some("template"),
        Some(tpl.id),
        Some(&tpl_name),
        "allow",
        None,
        Some(&json!({
            "template_name": tpl_name,
            "scope": tpl.scope,
            "granted_by": del_code,
        })),
        "템플릿 삭제",
    )
    .await;

    (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
}
