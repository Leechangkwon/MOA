use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, PermissionSpec};
use moa_core::security::csrf_token;
use moa_core::RequestContext;
use moa_db::models::UserRow;

use moa_web::shell::ShellModule;

use crate::anon::{community_anon_label, community_page_is_anon_fields};
use crate::authz::{decide_board_request, MSG_BAD_REQUEST, MSG_NOT_FOUND};
use crate::boards_handlers::to_auth_user;
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, require_community, CommunityState,
};
use crate::doc::plain_segments;
use crate::shared_sql::{
    community_run_without_jit, community_search_pages_where, effective_share_viewer_id,
    load_user_permissions, push_board_read_sql, push_share_rank_join,
};
use crate::shell_views::{render_community_app_shell, CommunityAppShellParams};

const KST_OFFSET_SECS: i32 = 9 * 3600;
const TRAVEL_CREATE_MAX_BYTES: usize = 250_000;
const TRAVEL_RECORD_MAX_BYTES: usize = 1_000;

fn kst_offset() -> FixedOffset {
    FixedOffset::east_opt(KST_OFFSET_SECS).expect("valid +09:00 offset")
}

fn no_store_json(status: StatusCode, body: Value) -> Response {
    let mut resp = (status, Json(body)).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp
}

fn is_lower_uuid_str(s: &str) -> bool {
    s.len() == 36 && Uuid::parse_str(s).is_ok() && s.bytes().all(|b| !b.is_ascii_uppercase())
}

fn parse_uuid_lower(s: &str) -> Option<Uuid> {
    if !is_lower_uuid_str(s) {
        return None;
    }
    Uuid::parse_str(s).ok()
}

fn json_depth_ok(v: &Value, max_depth: usize) -> bool {
    fn walk(val: &Value, depth: usize, max_depth: usize) -> bool {
        if depth > max_depth {
            return false;
        }
        match val {
            Value::Array(arr) => arr.iter().all(|item| walk(item, depth + 1, max_depth)),
            Value::Object(obj) => obj.values().all(|item| walk(item, depth + 1, max_depth)),
            _ => true,
        }
    }
    walk(v, 1, max_depth)
}

fn parse_json_object(
    bytes: &[u8],
    max_bytes: usize,
    max_depth: usize,
) -> Result<Map<String, Value>, Response> {
    if bytes.len() > max_bytes {
        return Err(bad_req(MSG_BAD_REQUEST));
    }
    let val: Value = serde_json::from_slice(bytes).map_err(|_| bad_req(MSG_BAD_REQUEST))?;
    if !json_depth_ok(&val, max_depth) {
        return Err(bad_req(MSG_BAD_REQUEST));
    }
    match val {
        Value::Object(map) => Ok(map),
        _ => Err(bad_req(MSG_BAD_REQUEST)),
    }
}

fn validate_control_free_text(raw: &str, max_chars: usize) -> Result<String, Response> {
    if raw.chars().count() > max_chars {
        return Err(bad_req("글의 길이와 입력 내용을 확인해 주세요."));
    }
    let bad_ctrl = raw.bytes().any(|b| {
        matches!(b, 0x00..=0x08 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f)
    });
    if bad_ctrl {
        return Err(bad_req("글의 길이와 입력 내용을 확인해 주세요."));
    }
    Ok(raw.trim().to_string())
}

fn parse_body_text(
    obj: &Map<String, Value>,
    key: &str,
    max_chars: usize,
) -> Result<String, Response> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => validate_control_free_text(s, max_chars),
        Some(_) => Err(bad_req("글의 길이와 입력 내용을 확인해 주세요.")),
    }
}

fn parse_optional_date(val: Option<&Value>) -> Result<Option<NaiveDate>, Response> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => {
            if s.len() != 10 {
                return Err(bad_req(
                    "날짜를 확인해 주세요. 아직 정하지 않았다면 비워 두세요.",
                ));
            }
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| {
                bad_req("날짜를 확인해 주세요. 아직 정하지 않았다면 비워 두세요.")
            })?;
            if d.year() < 1 || d.format("%Y-%m-%d").to_string() != *s {
                return Err(bad_req(
                    "날짜를 확인해 주세요. 아직 정하지 않았다면 비워 두세요.",
                ));
            }
            Ok(Some(d))
        }
        Some(_) => Err(bad_req(
            "날짜를 확인해 주세요. 아직 정하지 않았다면 비워 두세요.",
        )),
    }
}

fn pct_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

// ─── 1. GET /community/cafe ──────────────────────────────────────────────────

pub async fn cafe_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /cafe",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let body_html = r#"    <section class="cafe-home" id="cafe-home" aria-labelledby="cafe-home-title">
      <header><h1 id="cafe-home-title">우리 공간</h1><button type="button" class="btn btn--quiet" id="cafe-request" aria-haspopup="dialog" hidden>게시판 만들어 주세요</button></header>
      <p id="cafe-status" class="help" role="status" aria-live="polite">카페를 불러오는 중입니다.</p>
      <div id="cafe-boards" class="cafe-boards"></div>
      <div id="cafe-feed" class="cafe-feed" hidden>
        <section aria-labelledby="cafe-recent-title"><h2 id="cafe-recent-title">새 글</h2><ul id="cafe-recent"></ul><p id="cafe-recent-empty" class="help" hidden>아직 글이 없어요 — 첫 글을 써 보세요</p></section>
        <section aria-labelledby="cafe-popular-title"><h2 id="cafe-popular-title">인기 글</h2><ul id="cafe-popular"></ul><p id="cafe-popular-empty" class="help" hidden>아직 글이 없어요 — 첫 글을 써 보세요</p></section>
      </div>
    </section>"#;

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: true,
            title: "우리 공간",
            active_nav: "community-cafe",
            page_key: "community-cafe",
            help_key: Some("community-board"),
            msg_top: false,
            page_kind: None,
            body_html,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;

    no_store_html(StatusCode::OK, html)
}

// ─── 2. GET /community/api/cafe ──────────────────────────────────────────────

#[derive(Debug, FromRow)]
struct CafeBoardRow {
    id: i64,
    name: String,
    description: String,
    board_kind: String,
    is_active: bool,
    post_count: i32,
    new_count: i64,
}

#[derive(Debug, FromRow)]
struct CafePostRow {
    public_id: Uuid,
    title: String,
    icon: Option<String>,
    space_kind: String,
    space_board_kind: Option<String>,
    space_id: i64,
    space_name: String,
    visibility: String,
    published_board_id: Option<i64>,
    pub_kind: Option<String>,
    pub_board_kind: Option<String>,
    pub_name: Option<String>,
    posted_at: DateTime<Utc>,
    writer_name: Option<String>,
    writer_display_name: Option<String>,
    writer_is_me: bool,
    views7: i64,
}

fn cafe_post_item_json(row: &CafePostRow, include_views7: bool) -> Value {
    let anon = community_page_is_anon_fields(
        Some(row.space_kind.as_str()),
        row.space_board_kind.as_deref(),
        Some(row.visibility.as_str()),
        row.published_board_id,
        row.pub_kind.as_deref(),
        row.pub_board_kind.as_deref(),
    );
    let posted_here = row.space_kind == "board";
    let board_id = if posted_here {
        row.space_id
    } else {
        row.published_board_id.unwrap_or(row.space_id)
    };
    let board_name = if posted_here {
        row.space_name.as_str()
    } else {
        row.pub_name.as_deref().unwrap_or("")
    };
    let writer = if anon {
        json!({
            "username": Value::Null,
            "display_name": community_anon_label(true, None),
            "anon": true,
            "is_me": row.writer_is_me,
        })
    } else {
        match row.writer_name.as_deref() {
            None => Value::Null,
            Some(uname) => json!({
                "username": uname,
                "display_name": row.writer_display_name,
            }),
        }
    };
    let mut obj = Map::new();
    obj.insert("id".to_string(), json!(row.public_id.to_string()));
    obj.insert("title".to_string(), json!(row.title));
    obj.insert("icon".to_string(), json!(row.icon));
    obj.insert(
        "board".to_string(),
        json!({
            "id": board_id,
            "name": board_name,
            "anonymous": anon,
        }),
    );
    obj.insert("posted_at".to_string(), json!(row.posted_at.to_rfc3339()));
    obj.insert("writer".to_string(), writer);
    if include_views7 {
        obj.insert("views7".to_string(), json!(row.views7));
    }
    Value::Object(obj)
}

async fn query_cafe_posts(
    pool: &PgPool,
    user: &UserRow,
    perms: &[PermissionSpec],
    popular: bool,
) -> Result<Vec<CafePostRow>, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.public_id, p.title, p.icon, \
                s.kind AS space_kind, s.board_kind AS space_board_kind, s.id AS space_id, s.name AS space_name, \
                p.visibility, p.published_board_id, pb.kind AS pub_kind, pb.board_kind AS pub_board_kind, pb.name AS pub_name, \
                c.posted_at, \
                w.username AS writer_name, w.display_name AS writer_display_name, \
                COALESCE(w.id = ",
    );
    qb.push_bind(user.id);
    qb.push(", false) AS writer_is_me, c.views7 FROM ( SELECT c.id, c.posted_at, c.writer_id, ");
    if popular {
        qb.push("(SELECT count(*) FROM community.page_views v WHERE v.page_id = c.id AND v.day > current_date - 7)::bigint AS views7 ");
    } else {
        qb.push("0::bigint AS views7 ");
    }
    qb.push(
        "FROM ( \
         SELECT x.id, x.posted_at, x.writer_id \
           FROM community.spaces s \
           CROSS JOIN LATERAL ( \
             SELECT p.id, p.created_at AS posted_at, p.author_id AS writer_id \
               FROM community.pages p \
              WHERE p.space_id = s.id AND p.deleted_at IS NULL AND p.hidden_at IS NULL",
    );
    if popular {
        qb.push(" AND p.created_at > now() - interval '30 days'");
    }
    qb.push(" ORDER BY p.created_at DESC, p.id DESC");
    if !popular {
        qb.push(" LIMIT 10");
    }
    qb.push(" ) x WHERE s.kind = 'board' AND s.area = 'cafe' AND ");
    push_board_read_sql(&mut qb, "s", user, perms);
    qb.push(
        " UNION ALL \
          SELECT y.id, y.posted_at, y.writer_id \
            FROM community.spaces pb \
            CROSS JOIN LATERAL ( \
              SELECT p.id, p.published_at AS posted_at, ps.owner_user_id AS writer_id \
                FROM community.pages p \
                JOIN community.spaces ps ON ps.id = p.space_id AND ps.kind = 'personal' \
               WHERE p.published_board_id = pb.id AND p.visibility = 'published' \
                 AND p.deleted_at IS NULL AND p.hidden_at IS NULL",
    );
    if popular {
        qb.push(" AND p.published_at > now() - interval '30 days'");
    }
    qb.push(" ORDER BY p.published_at DESC, p.id DESC");
    if !popular {
        qb.push(" LIMIT 10");
    }
    qb.push(" ) y WHERE pb.kind = 'board' AND pb.area = 'cafe' AND ");
    push_board_read_sql(&mut qb, "pb", user, perms);
    qb.push(" ) c ORDER BY ");
    if popular {
        qb.push("views7 DESC, c.posted_at DESC, c.id DESC LIMIT 5");
    } else {
        qb.push("c.posted_at DESC, c.id DESC LIMIT 10");
    }
    qb.push(
        " ) c \
          JOIN community.pages p ON p.id = c.id \
          JOIN community.spaces s ON s.id = p.space_id \
          LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
          LEFT JOIN public.users w ON w.id = c.writer_id \
         ORDER BY ",
    );
    if popular {
        qb.push("views7 DESC, c.posted_at DESC, c.id DESC");
    } else {
        qb.push("c.posted_at DESC, c.id DESC");
    }
    qb.build_query_as::<CafePostRow>().fetch_all(pool).await
}

pub async fn cafe_home(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "authenticated",
        "GET /api/cafe",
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

    let mut qb_boards: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT b.id, b.name, b.description, b.board_kind, b.is_active, \
                b.post_count, \
                (SELECT count(*) FROM community.pages p \
                  WHERE p.space_id = b.id AND p.deleted_at IS NULL AND p.hidden_at IS NULL \
                    AND p.created_at > now() - interval '24 hours')::bigint \
              + (SELECT count(*) FROM community.pages p \
                  WHERE p.published_board_id = b.id AND p.visibility = 'published' \
                    AND p.deleted_at IS NULL AND p.hidden_at IS NULL \
                    AND p.published_at > now() - interval '24 hours' \
                    AND NOT (p.space_id = b.id AND p.created_at > now() - interval '24 hours'))::bigint AS new_count \
           FROM community.spaces b \
          WHERE b.kind = 'board' AND b.area = 'cafe' AND ",
    );
    push_board_read_sql(&mut qb_boards, "b", &session.user, &perms);
    qb_boards.push(" ORDER BY b.is_active DESC, b.id LIMIT 50");

    let board_rows = match qb_boards.build_query_as::<CafeBoardRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let boards: Vec<Value> = board_rows
        .into_iter()
        .map(|b| {
            json!({
                "id": b.id,
                "name": b.name,
                "description": b.description,
                "anonymous": b.board_kind == "anonymous",
                "board_kind": b.board_kind,
                "is_active": b.is_active,
                "post_count": b.post_count,
                "new_count": b.new_count,
            })
        })
        .collect();

    let recent_rows = match query_cafe_posts(pool, &session.user, &perms, false).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let recent: Vec<Value> = recent_rows
        .iter()
        .map(|r| cafe_post_item_json(r, false))
        .collect();

    let popular_rows = match query_cafe_posts(pool, &session.user, &perms, true).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let popular: Vec<Value> = popular_rows
        .iter()
        .map(|r| cafe_post_item_json(r, true))
        .collect();

    let auth_user = to_auth_user(&session.user);
    let can_request_board = decide_board_request(&auth_user).0;

    Json(json!({
        "boards": boards,
        "recent": recent,
        "popular": popular,
        "can_request_board": can_request_board,
    }))
    .into_response()
}

// ─── 3. Briefing (`Briefing.php` + `BriefingText.php` + `GET /community/api/briefing`) ─

pub fn default_briefing_summary(kind: &str) -> &'static str {
    match kind {
        "overdue" => "기한이 지난 업무입니다.",
        "due_today" => "오늘까지 처리할 업무입니다.",
        "review" => "검토를 기다리는 업무입니다.",
        "mention" => "나를 부른 댓글에 아직 답하지 않았습니다.",
        "missed_comment" => "어제 받은 댓글에 아직 답하지 않았습니다.",
        "notice" => "아직 읽지 않은 공지입니다.",
        "verify_expired" => "문서의 검증 기한이 지났습니다.",
        "recurring" => "오늘 자동으로 만들어진 반복 업무입니다.",
        "unchecked" => "아직 끝내지 않은 체크 항목입니다.",
        "question" => "내 질문이 아직 해결되지 않았습니다.",
        "pending_file" => "올린 파일의 검사를 기다리고 있습니다.",
        "expiring_share" => "24시간 안에 공유 링크가 만료됩니다.",
        _ => "확인할 업무입니다.",
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BriefingCheckInfo {
    pub page_id: String,
    pub block_id: String,
    pub label: String,
    pub can_attempt: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BriefingReason {
    pub kind: String,
    pub summary: String,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Option<String>>,
    pub missed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<BriefingCheckInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BriefingItem {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Option<String>>,
    pub missed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<BriefingCheckInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub reasons: Vec<BriefingReason>,
    #[serde(skip)]
    sort_at_ts: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BriefingOutput {
    pub generated_at: String,
    pub top: Vec<BriefingItem>,
    pub missed: Vec<BriefingItem>,
    pub others: Vec<BriefingItem>,
    pub count: usize,
    pub total: usize,
}

#[derive(Debug, FromRow)]
struct BriefingPageRow {
    public_id: Uuid,
    title: String,
    updated_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    due_date: Option<NaiveDate>,
}

#[derive(Debug, FromRow)]
struct BriefingCommentRow {
    public_id: Uuid,
    title: String,
    due_date: Option<NaiveDate>,
    comment_public_id: Uuid,
    comment_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct BriefingTodoRow {
    public_id: Uuid,
    title: String,
    updated_at: DateTime<Utc>,
    due_date: Option<NaiveDate>,
    block_id: Option<String>,
    block_text: Option<Value>,
}

#[derive(Debug, FromRow)]
struct BriefingPendingFileRow {
    public_id: Uuid,
    original_name: String,
    created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct BriefingShareRow {
    public_id: Uuid,
    original_name: String,
    expires_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

fn briefing_kind_rank(kind: &str) -> u8 {
    match kind {
        "overdue" => 0,
        "due_today" => 1,
        "review" => 2,
        "mention" => 3,
        _ => 4,
    }
}

fn make_page_item(
    public_id: Uuid,
    title: String,
    at: DateTime<Utc>,
    due_date: Option<NaiveDate>,
    kind: &str,
) -> BriefingItem {
    let pid = public_id.to_string();
    BriefingItem {
        key: format!("page:{pid}"),
        page_id: Some(pid.clone()),
        kind: kind.to_string(),
        title,
        summary: default_briefing_summary(kind).to_string(),
        url: format!("/community/p/{pid}"),
        at: at.to_rfc3339(),
        due: Some(due_date.map(|d| d.format("%Y-%m-%d").to_string())),
        missed: false,
        check: None,
        expires_at: None,
        reasons: Vec::new(),
        sort_at_ts: at.timestamp(),
    }
}

#[derive(Clone, Copy)]
enum BriefingBranchMode {
    Mine,
    Notice,
}

fn push_briefing_branch_scope(
    qb: &mut QueryBuilder<'_, Postgres>,
    mode: BriefingBranchMode,
    branch_idx: usize,
    user: &UserRow,
    perms: &[PermissionSpec],
) {
    match (mode, branch_idx) {
        (BriefingBranchMode::Mine, 0) => {
            qb.push("TRUE");
        }
        (BriefingBranchMode::Mine, _) => {
            qb.push(
                "EXISTS (SELECT 1 FROM community.spaces s \
                  LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
                  LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
            );
            push_share_rank_join(qb, effective_share_viewer_id(user));
            qb.push(" WHERE s.id = p.space_id AND s.kind <> 'personal' AND ");
            community_search_pages_where(qb, user, perms);
            qb.push(")");
        }
        (BriefingBranchMode::Notice, 0) => {
            qb.push(
                "EXISTS (SELECT 1 FROM community.spaces s \
                  LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
                  LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
            );
            push_share_rank_join(qb, effective_share_viewer_id(user));
            qb.push(" WHERE s.id = p.space_id AND TRUE AND ");
            community_search_pages_where(qb, user, perms);
            qb.push(")");
        }
        (BriefingBranchMode::Notice, _) => {
            qb.push(
                "EXISTS (SELECT 1 FROM community.spaces s \
                  LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
                  LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
            );
            push_share_rank_join(qb, effective_share_viewer_id(user));
            qb.push(" WHERE s.id = p.space_id AND s.board_kind IS DISTINCT FROM 'notice' AND ");
            community_search_pages_where(qb, user, perms);
            qb.push(")");
        }
    }
}

fn push_visible_files_where(
    qb: &mut QueryBuilder<'_, Postgres>,
    user: &UserRow,
    perms: &[PermissionSpec],
) {
    qb.push("(f.deleted_at IS NULL AND (");
    let mut clauses_pushed = 0usize;

    let plain: Vec<String> = perms
        .iter()
        .filter(|p| p.can_read && p.access_level != "team")
        .map(|p| p.access_level.clone())
        .collect();
    if !plain.is_empty() {
        qb.push("f.access_level = ANY(");
        qb.push_bind(plain);
        qb.push(")");
        clauses_pushed += 1;
    }

    if perms.iter().any(|p| p.can_read && p.access_level == "team") {
        if can_admin(&user.role) {
            if clauses_pushed > 0 {
                qb.push(" OR ");
            }
            qb.push("f.access_level = 'team'");
            clauses_pushed += 1;
        } else if let Some(tid) = user.team_id {
            if clauses_pushed > 0 {
                qb.push(" OR ");
            }
            qb.push("(f.access_level = 'team' AND f.team_id = ");
            qb.push_bind(tid);
            qb.push(")");
            clauses_pushed += 1;
        }
    }

    if user.id > 0 {
        if clauses_pushed > 0 {
            qb.push(" OR ");
        }
        qb.push("(f.access_level = 'private' AND (f.uploaded_by = ");
        qb.push_bind(user.id);
        qb.push(
            " OR EXISTS (SELECT 1 FROM public.access_grants pv_g \
                          WHERE pv_g.user_id = ",
        );
        qb.push_bind(user.id);
        qb.push(
            " AND pv_g.file_id = f.id) \
              OR (f.folder_id IS NOT NULL AND f.folder_id IN (\
                  WITH RECURSIVE pv_r(id, hop) AS ( \
                      SELECT z.id, 0 FROM public.folders z \
                       WHERE z.access_level = 'private' \
                         AND (z.created_by = ",
        );
        qb.push_bind(user.id);
        qb.push(
            " OR EXISTS (SELECT 1 FROM public.access_grants zg \
                          WHERE zg.user_id = ",
        );
        qb.push_bind(user.id);
        qb.push(
            " AND zg.folder_id = z.id)) \
                      UNION ALL \
                      SELECT c.id, pv_r.hop + 1 FROM public.folders c JOIN pv_r ON c.parent_id = pv_r.id \
                       WHERE c.access_level = 'private' AND pv_r.hop < 4 \
                  ) SELECT pv_r.id FROM pv_r))))",
        );
        clauses_pushed += 1;
    }

    if clauses_pushed == 0 {
        qb.push("FALSE");
    }
    qb.push("))");
}

pub fn group_briefing_items(mut items: Vec<BriefingItem>, now: DateTime<Utc>) -> BriefingOutput {
    items.sort_by(|a, b| {
        briefing_kind_rank(&a.kind)
            .cmp(&briefing_kind_rank(&b.kind))
            .then_with(|| b.sort_at_ts.cmp(&a.sort_at_ts))
            .then_with(|| a.key.cmp(&b.key))
    });

    let mut unique: BTreeMap<String, BriefingItem> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for item in items {
        let reason = BriefingReason {
            kind: item.kind.clone(),
            summary: item.summary.clone(),
            at: item.at.clone(),
            due: item.due.clone(),
            missed: item.missed,
            check: item.check.clone(),
            expires_at: item.expires_at.clone(),
        };
        if let Some(existing) = unique.get_mut(&item.key) {
            existing.missed = existing.missed || item.missed;
            if let Some(ex_reason) = existing
                .reasons
                .iter_mut()
                .find(|r| r.kind == reason.kind)
            {
                ex_reason.missed = ex_reason.missed || reason.missed;
            } else {
                existing.reasons.push(reason);
            }
        } else {
            let key = item.key.clone();
            let mut first = item;
            first.reasons.push(reason);
            unique.insert(key.clone(), first);
            order.push(key);
        }
    }

    let total = order.len();
    let mut top = Vec::new();
    let mut missed = Vec::new();
    let mut others = Vec::new();

    for k in order {
        if let Some(item) = unique.remove(&k) {
            if item.kind == "notice" {
                others.push(item);
            } else if top.len() < 3 {
                top.push(item);
            } else if item.missed && missed.len() < 2 {
                missed.push(item);
            } else {
                others.push(item);
            }
        }
    }

    let count = top.len() + missed.len();
    let now_kst = now.with_timezone(&kst_offset());
    BriefingOutput {
        generated_at: now_kst.to_rfc3339(),
        top,
        missed,
        others,
        count,
        total,
    }
}

pub async fn collect_briefing(
    pool: &PgPool,
    user: &UserRow,
    perms: &[PermissionSpec],
) -> Result<BriefingOutput, sqlx::Error> {
    let now_utc = Utc::now();
    let kst = kst_offset();
    let now_kst = now_utc.with_timezone(&kst);
    let today = now_kst.date_naive();
    let yesterday = today - Duration::days(1);
    let start_naive = today.and_hms_opt(0, 0, 0).expect("valid midnight");
    let start_kst: DateTime<FixedOffset> = kst
        .from_local_datetime(&start_naive)
        .single()
        .expect("fixed offset unambiguous");
    let yesterday_start = start_kst - Duration::days(1);
    let end_kst = start_kst + Duration::days(1);

    let start_utc = start_kst.with_timezone(&Utc);
    let yesterday_utc = yesterday_start.with_timezone(&Utc);
    let end_utc = end_kst.with_timezone(&Utc);

    let user_c = user.clone();
    let perms_c = perms.to_vec();

    community_run_without_jit(pool, move |mut tx| async move {
        let mut items: Vec<BriefingItem> = Vec::new();

        // 1. Branched page categories (`MINE` / `NOTICE`)
        enum BranchCat {
            Overdue,
            MissedDue,
            DueToday,
            Review,
            VerifyExpired,
            Recurring,
            Notice,
        }

        let categories = [
            (BranchCat::Overdue, BriefingBranchMode::Mine, "overdue"),
            (BranchCat::MissedDue, BriefingBranchMode::Mine, "overdue"),
            (BranchCat::DueToday, BriefingBranchMode::Mine, "due_today"),
            (BranchCat::Review, BriefingBranchMode::Mine, "review"),
            (
                BranchCat::VerifyExpired,
                BriefingBranchMode::Mine,
                "verify_expired",
            ),
            (BranchCat::Recurring, BriefingBranchMode::Mine, "recurring"),
            (BranchCat::Notice, BriefingBranchMode::Notice, "notice"),
        ];

        for (cat, mode, emit_kind) in categories {
            let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
                "SELECT u.public_id, u.title, u.updated_at, u.created_at, u.due_date FROM (",
            );
            for b_idx in 0..2 {
                if b_idx > 0 {
                    qb.push(" UNION ALL ");
                }
                match (mode, b_idx) {
                    (BriefingBranchMode::Mine, 0) => {
                        qb.push(
                            "SELECT b.* FROM community.spaces bs CROSS JOIN LATERAL (",
                        );
                    }
                    (BriefingBranchMode::Mine, _) => {
                        qb.push("SELECT b.* FROM (");
                    }
                    (BriefingBranchMode::Notice, _) => {
                        qb.push(
                            "SELECT b.* FROM community.spaces nb CROSS JOIN LATERAL (",
                        );
                    }
                }

                qb.push(
                    "SELECT p.id AS bf_id, p.public_id, p.title, p.updated_at, p.created_at, p.due_date \
                       FROM community.pages p \
                      WHERE p.deleted_at IS NULL AND ",
                );
                match (mode, b_idx) {
                    (BriefingBranchMode::Mine, 0) => {
                        qb.push("p.space_id = bs.id");
                    }
                    (BriefingBranchMode::Mine, _) => {
                        qb.push("p.author_id = ").push_bind(user_c.id);
                    }
                    (BriefingBranchMode::Notice, 0) => {
                        qb.push("p.space_id = nb.id");
                    }
                    (BriefingBranchMode::Notice, _) => {
                        qb.push("p.published_board_id = nb.id");
                    }
                }
                qb.push(" AND (");
                match cat {
                    BranchCat::Overdue => {
                        qb.push("COALESCE(p.status, '') NOT IN ('done', 'hold') AND p.due_date < ");
                        qb.push_bind(today);
                    }
                    BranchCat::MissedDue => {
                        qb.push("COALESCE(p.status, '') NOT IN ('done', 'hold') AND p.due_date = ");
                        qb.push_bind(yesterday);
                    }
                    BranchCat::DueToday => {
                        qb.push("COALESCE(p.status, '') NOT IN ('done', 'hold') AND p.due_date = ");
                        qb.push_bind(today);
                    }
                    BranchCat::Review => {
                        qb.push("p.status = 'review'");
                    }
                    BranchCat::VerifyExpired => {
                        qb.push("p.verify_expires_at <= ");
                        qb.push_bind(now_utc);
                    }
                    BranchCat::Recurring => {
                        qb.push(
                            "p.id IN (SELECT unnest(ar.created_page_ids) \
                                        FROM community.automation_runs ar \
                                       WHERE NOT ar.dry_run AND ar.status IN ('ok','partial') \
                                         AND ar.started_at >= ",
                        );
                        qb.push_bind(start_utc);
                        qb.push(" AND ar.started_at < ");
                        qb.push_bind(end_utc);
                        qb.push(")");
                    }
                    BranchCat::Notice => {
                        qb.push(
                            "NOT EXISTS (SELECT 1 FROM community.page_reads pr \
                                          WHERE pr.page_id = p.id AND pr.user_id = ",
                        );
                        qb.push_bind(user_c.id);
                        qb.push(")");
                    }
                }
                qb.push(") AND ");
                push_briefing_branch_scope(&mut qb, mode, b_idx, &user_c, &perms_c);
                qb.push(" ORDER BY p.updated_at DESC, p.id DESC LIMIT 20");

                match (mode, b_idx) {
                    (BriefingBranchMode::Mine, 0) => {
                        qb.push(") b WHERE bs.kind = 'personal' AND bs.owner_user_id = ");
                        qb.push_bind(user_c.id);
                    }
                    (BriefingBranchMode::Mine, _) => {
                        qb.push(") b");
                    }
                    (BriefingBranchMode::Notice, _) => {
                        qb.push(") b WHERE nb.board_kind = 'notice'");
                    }
                }
            }
            qb.push(") u ORDER BY u.updated_at DESC, u.bf_id DESC LIMIT 20");

            let rows = qb.build_query_as::<BriefingPageRow>().fetch_all(&mut *tx).await?;
            for r in rows {
                let mut item = make_page_item(r.public_id, r.title, r.updated_at, r.due_date, emit_kind);
                let created_kst_date = r.created_at.with_timezone(&kst).date_naive();
                item.missed = match cat {
                    BranchCat::Overdue | BranchCat::MissedDue => r.due_date == Some(yesterday),
                    BranchCat::Notice => created_kst_date == yesterday,
                    _ => false,
                };
                items.push(item);
            }
        }

        // 2. Question category (single query)
        let mut qb_q: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT p.public_id, p.title, p.updated_at, p.created_at, p.due_date \
               FROM community.pages p \
               JOIN community.spaces s ON s.id = p.space_id \
               LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
               LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
        );
        push_share_rank_join(&mut qb_q, effective_share_viewer_id(&user_c));
        qb_q.push(" WHERE p.deleted_at IS NULL AND ");
        community_search_pages_where(&mut qb_q, &user_c, &perms_c);
        qb_q.push(" AND (p.author_id = ");
        qb_q.push_bind(user_c.id);
        qb_q.push(
            " AND NOT p.resolved AND (s.board_kind = 'qa' OR EXISTS (\
              SELECT 1 FROM community.spaces qb WHERE qb.id = p.published_board_id AND qb.board_kind = 'qa'))) \
              ORDER BY p.updated_at DESC, p.id DESC LIMIT 20",
        );
        for r in qb_q.build_query_as::<BriefingPageRow>().fetch_all(&mut *tx).await? {
            items.push(make_page_item(
                r.public_id,
                r.title,
                r.updated_at,
                r.due_date,
                "question",
            ));
        }

        // 3. Mention & missed_comment categories
        for (kind, is_missed_comment) in [("mention", false), ("missed_comment", true)] {
            let mut qb_c: QueryBuilder<'_, Postgres> = QueryBuilder::new(
                "SELECT p.public_id, p.title, p.due_date, \
                        c.public_id AS comment_public_id, c.created_at AS comment_at \
                   FROM community.pages p \
                   JOIN community.spaces s ON s.id = p.space_id \
                   LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
                   LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
            );
            push_share_rank_join(&mut qb_c, effective_share_viewer_id(&user_c));
            qb_c.push(
                " JOIN community.comments c ON c.page_id = p.id \
                  JOIN community.comments thread ON thread.id = COALESCE(c.parent_comment_id, c.id) \
                 WHERE p.deleted_at IS NULL AND ",
            );
            community_search_pages_where(&mut qb_c, &user_c, &perms_c);
            qb_c.push(" AND (c.deleted_at IS NULL AND c.hidden_at IS NULL AND c.author_id <> ");
            qb_c.push_bind(user_c.id);
            qb_c.push(
                " AND thread.deleted_at IS NULL AND thread.hidden_at IS NULL AND thread.resolved_at IS NULL \
                  AND NOT EXISTS (SELECT 1 FROM community.comments reply \
                    WHERE reply.parent_comment_id = thread.id AND reply.author_id = ",
            );
            qb_c.push_bind(user_c.id);
            qb_c.push(
                " AND reply.created_at > c.created_at AND reply.deleted_at IS NULL AND reply.hidden_at IS NULL) \
                  AND EXISTS (SELECT 1 FROM community.notifications n WHERE n.comment_id = c.id AND n.user_id = ",
            );
            qb_c.push_bind(user_c.id);
            if is_missed_comment {
                qb_c.push(
                    " AND n.kind IN ('mention','reply','comment_on_my_page') \
                      AND n.retracted_at IS NULL AND n.created_at >= ",
                );
                qb_c.push_bind(yesterday_utc);
                qb_c.push(" AND n.created_at < ");
                qb_c.push_bind(start_utc);
                qb_c.push("))");
            } else {
                qb_c.push(" AND n.kind = 'mention' AND n.retracted_at IS NULL))");
            }
            qb_c.push(" ORDER BY c.created_at DESC, c.id DESC LIMIT 20");

            for r in qb_c.build_query_as::<BriefingCommentRow>().fetch_all(&mut *tx).await? {
                let pid = r.public_id.to_string();
                let cid = r.comment_public_id.to_string();
                items.push(BriefingItem {
                    key: format!("comment:{cid}"),
                    page_id: Some(pid.clone()),
                    kind: kind.to_string(),
                    title: r.title,
                    summary: default_briefing_summary(kind).to_string(),
                    url: format!("/community/p/{pid}#comment-{cid}"),
                    at: r.comment_at.to_rfc3339(),
                    due: Some(r.due_date.map(|d| d.format("%Y-%m-%d").to_string())),
                    missed: is_missed_comment,
                    check: None,
                    expires_at: None,
                    reasons: Vec::new(),
                    sort_at_ts: r.comment_at.timestamp(),
                });
            }
        }

        // 4. Unchecked to_do items (MINE branches)
        let mut qb_todo: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT u.public_id, u.title, u.updated_at, u.due_date, u.block_id, u.block_text FROM (",
        );
        for b_idx in 0..2 {
            if b_idx > 0 {
                qb_todo.push(" UNION ALL ");
            }
            if b_idx == 0 {
                qb_todo.push("SELECT b.* FROM community.spaces bs CROSS JOIN LATERAL (");
            } else {
                qb_todo.push("SELECT b.* FROM (");
            }
            qb_todo.push(
                "SELECT p.id AS bf_id, p.public_id, p.title, p.updated_at, p.due_date, \
                        todo.block->>'id' AS block_id, todo.block->'text' AS block_text \
                   FROM community.pages p \
                   CROSS JOIN LATERAL ( \
                     SELECT DISTINCT value AS block FROM jsonb_path_query(p.doc, \
                       '$.blocks.** ? (@.type == \"to_do\" && @.checked == false)') AS candidate(value) \
                   ) todo \
                  WHERE p.deleted_at IS NULL AND ",
            );
            if b_idx == 0 {
                qb_todo.push("p.space_id = bs.id");
            } else {
                qb_todo.push("p.author_id = ");
                qb_todo.push_bind(user_c.id);
            }
            qb_todo.push(" AND (TRUE) AND ");
            push_briefing_branch_scope(&mut qb_todo, BriefingBranchMode::Mine, b_idx, &user_c, &perms_c);
            qb_todo.push(" ORDER BY p.updated_at DESC, p.id DESC LIMIT 20");
            if b_idx == 0 {
                qb_todo.push(") b WHERE bs.kind = 'personal' AND bs.owner_user_id = ");
                qb_todo.push_bind(user_c.id);
            } else {
                qb_todo.push(") b");
            }
        }
        qb_todo.push(") u ORDER BY u.updated_at DESC, u.bf_id DESC LIMIT 20");

        let can_attempt = can_community_write(&user_c.role);
        for r in qb_todo.build_query_as::<BriefingTodoRow>().fetch_all(&mut *tx).await? {
            let Some(ref bid) = r.block_id else {
                continue;
            };
            if !is_lower_uuid_str(bid) {
                continue;
            }
            let pid = r.public_id.to_string();
            let segments = match r.block_text {
                Some(Value::Array(arr)) => arr,
                _ => Vec::new(),
            };
            let label: String = plain_segments(&segments).chars().take(180).collect();
            items.push(BriefingItem {
                key: format!("check:{pid}:{bid}"),
                page_id: Some(pid.clone()),
                kind: "unchecked".to_string(),
                title: r.title,
                summary: default_briefing_summary("unchecked").to_string(),
                url: format!("/community/p/{pid}#block-{bid}"),
                at: r.updated_at.to_rfc3339(),
                due: Some(r.due_date.map(|d| d.format("%Y-%m-%d").to_string())),
                missed: false,
                check: Some(BriefingCheckInfo {
                    page_id: pid,
                    block_id: bid.clone(),
                    label,
                    can_attempt,
                }),
                expires_at: None,
                reasons: Vec::new(),
                sort_at_ts: r.updated_at.timestamp(),
            });
        }

        // 5. Pending uploaded files
        let mut qb_pf: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT f.public_id, f.original_name, f.created_at FROM public.files f WHERE ",
        );
        push_visible_files_where(&mut qb_pf, &user_c, &perms_c);
        qb_pf.push(" AND f.uploaded_by = ");
        qb_pf.push_bind(user_c.id);
        qb_pf.push(" AND f.scan_status = 'pending' ORDER BY f.created_at DESC, f.id DESC LIMIT 20");

        for r in qb_pf
            .build_query_as::<BriefingPendingFileRow>()
            .fetch_all(&mut *tx)
            .await?
        {
            let fid = r.public_id.to_string();
            let q = pct_encode(&r.original_name);
            items.push(BriefingItem {
                key: format!("file:{fid}"),
                page_id: None,
                kind: "pending_file".to_string(),
                title: r.original_name,
                summary: default_briefing_summary("pending_file").to_string(),
                url: format!("/tbox/?q={q}"),
                at: r.created_at.to_rfc3339(),
                due: None,
                missed: false,
                check: None,
                expires_at: None,
                reasons: Vec::new(),
                sort_at_ts: r.created_at.timestamp(),
            });
        }

        // 6. Expiring share links (next 24h)
        let mut qb_sl: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT f.public_id, f.original_name, min(sl.expires_at) AS expires_at, max(sl.created_at) AS created_at \
               FROM public.share_links sl JOIN public.files f ON f.id = sl.file_id WHERE ",
        );
        push_visible_files_where(&mut qb_sl, &user_c, &perms_c);
        qb_sl.push(" AND sl.created_by = ");
        qb_sl.push_bind(user_c.id);
        qb_sl.push(
            " AND sl.revoked_at IS NULL AND sl.download_count < sl.max_downloads \
              AND sl.expires_at > ",
        );
        qb_sl.push_bind(now_utc);
        qb_sl.push(" AND sl.expires_at <= ");
        qb_sl.push_bind(now_utc + Duration::hours(24));
        qb_sl.push(" GROUP BY f.public_id, f.original_name ORDER BY min(sl.expires_at), f.public_id LIMIT 20");

        for r in qb_sl
            .build_query_as::<BriefingShareRow>()
            .fetch_all(&mut *tx)
            .await?
        {
            let fid = r.public_id.to_string();
            items.push(BriefingItem {
                key: format!("share:{fid}"),
                page_id: None,
                kind: "expiring_share".to_string(),
                title: r.original_name,
                summary: default_briefing_summary("expiring_share").to_string(),
                url: "/tbox/settings#shares-body".to_string(),
                at: r.created_at.to_rfc3339(),
                due: None,
                missed: false,
                check: None,
                expires_at: Some(r.expires_at.to_rfc3339()),
                reasons: Vec::new(),
                sort_at_ts: r.created_at.timestamp(),
            });
        }

        Ok((group_briefing_items(items, now_utc), tx))
    })
    .await
}

pub async fn briefing_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "authenticated",
        "GET /api/briefing",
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

    match collect_briefing(pool, &session.user, &perms).await {
        Ok(out) => Json(out).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

// ─── 4. Travel Plans (`/community/api/travel-plans/**`) ──────────────────────

#[derive(Debug, FromRow)]
struct TravelPlanRow {
    id: Uuid,
    title: String,
    destination: String,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
    notes: String,
    steps: Value,
    revision: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct TravelPlanSummaryRow {
    id: Uuid,
    title: String,
    destination: String,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
    revision: i32,
    updated_at: DateTime<Utc>,
    step_count: i64,
    done_count: i64,
}

#[derive(Debug, FromRow)]
struct TravelPlanRecordRow {
    post_id: Uuid,
    step_id: Option<Uuid>,
    caption: String,
    taken_on: NaiveDate,
    location: String,
}

async fn require_travel_ready(pool: &PgPool) -> Result<(), Response> {
    let ready = sqlx::query_scalar::<_, bool>(
        "SELECT to_regclass('community.travel_plan_records') IS NOT NULL",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(false);
    if !ready {
        return Err(json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "여행 계획 업데이트를 준비하고 있어요. 잠시 뒤 다시 열어 주세요.",
        ));
    }
    Ok(())
}

async fn format_travel_plan_output(
    pool: &PgPool,
    row: &TravelPlanRow,
    owner_id: i64,
) -> Result<Value, sqlx::Error> {
    let recs = sqlx::query_as::<_, TravelPlanRecordRow>(
        "SELECT r.post_id, r.step_id, left(p.caption, 240) AS caption, p.taken_on, p.location \
           FROM community.travel_plan_records r \
           JOIN community.memory_posts p ON p.id = r.post_id \
          WHERE r.plan_id = $1 AND p.owner_user_id = $2 AND p.deleted_at IS NULL \
          ORDER BY p.taken_on, r.created_at, r.post_id",
    )
    .bind(row.id)
    .bind(owner_id)
    .fetch_all(pool)
    .await?;

    let records_json: Vec<Value> = recs
        .into_iter()
        .map(|r| {
            json!({
                "post_id": r.post_id.to_string(),
                "step_id": r.step_id.map(|u| u.to_string()),
                "caption": r.caption,
                "taken_on": r.taken_on.format("%Y-%m-%d").to_string(),
                "location": r.location,
            })
        })
        .collect();

    Ok(json!({
        "id": row.id.to_string(),
        "title": row.title,
        "destination": row.destination,
        "starts_on": row.starts_on.map(|d| d.format("%Y-%m-%d").to_string()),
        "ends_on": row.ends_on.map(|d| d.format("%Y-%m-%d").to_string()),
        "notes": row.notes,
        "created_at": row.created_at.to_rfc3339(),
        "updated_at": row.updated_at.to_rfc3339(),
        "revision": row.revision,
        "steps": row.steps,
        "visibility": "private",
        "records": records_json,
    }))
}

#[derive(Debug)]
struct ValidatedPlanBody {
    title: String,
    destination: String,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
    notes: String,
    steps: Vec<Value>,
}

fn validate_travel_plan_body(obj: &Map<String, Value>) -> Result<ValidatedPlanBody, Response> {
    const ALLOWED: [&str; 8] = [
        "title",
        "destination",
        "starts_on",
        "ends_on",
        "notes",
        "steps",
        "revision",
        "request_id",
    ];
    for key in obj.keys() {
        if !ALLOWED.contains(&key.as_str()) {
            return Err(bad_req(MSG_BAD_REQUEST));
        }
    }
    let title = parse_body_text(obj, "title", 120)?;
    let destination = parse_body_text(obj, "destination", 160)?;
    let notes = parse_body_text(obj, "notes", 5000)?;
    if title.is_empty() {
        return Err(bad_req("여행 이름을 적어 주세요."));
    }
    let starts_on = parse_optional_date(obj.get("starts_on"))?;
    let ends_on = parse_optional_date(obj.get("ends_on"))?;
    if let (Some(s), Some(e)) = (starts_on, ends_on) {
        if s.cmp(&e) == Ordering::Greater {
            return Err(bad_req("여행 마지막 날은 첫날보다 앞설 수 없어요."));
        }
    }

    let raw_steps = match obj.get("steps") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => arr.clone(),
        Some(_) => return Err(bad_req("일정은 최대 100개까지 넣을 수 있어요.")),
    };
    if raw_steps.len() > 100 {
        return Err(bad_req("일정은 최대 100개까지 넣을 수 있어요."));
    }

    let mut seen: HashSet<String> = HashSet::with_capacity(raw_steps.len());
    let mut steps = Vec::with_capacity(raw_steps.len());
    for item in &raw_steps {
        let Some(step_obj) = item.as_object() else {
            return Err(bad_req(MSG_BAD_REQUEST));
        };
        for key in step_obj.keys() {
            if !matches!(key.as_str(), "id" | "title" | "date" | "status" | "notes") {
                return Err(bad_req(MSG_BAD_REQUEST));
            }
        }
        let sid = match step_obj.get("id").and_then(|v| v.as_str()) {
            Some(s) if is_lower_uuid_str(s) && !seen.contains(s) => {
                seen.insert(s.to_string());
                s.to_string()
            }
            _ => return Err(bad_req("일정 번호를 확인해 주세요.")),
        };
        let stitle = parse_body_text(step_obj, "title", 160)?;
        let status = match step_obj.get("status") {
            None | Some(Value::Null) => "planned",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err(bad_req(MSG_BAD_REQUEST)),
        };
        if stitle.is_empty() || !matches!(status, "planned" | "done" | "skipped") {
            return Err(bad_req(MSG_BAD_REQUEST));
        }
        let sdate = parse_optional_date(step_obj.get("date"))?;
        let snotes = parse_body_text(step_obj, "notes", 2000)?;
        steps.push(json!({
            "id": sid,
            "title": stitle,
            "date": sdate.map(|d| d.format("%Y-%m-%d").to_string()),
            "status": status,
            "notes": snotes,
        }));
    }

    Ok(ValidatedPlanBody {
        title,
        destination,
        starts_on,
        ends_on,
        notes,
        steps,
    })
}

pub async fn travel_plans_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "travel.read",
        "GET /api/travel-plans",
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
    if let Err(resp) = require_travel_ready(pool).await {
        return resp;
    }

    let rows = match sqlx::query_as::<_, TravelPlanSummaryRow>(
        "SELECT id, title, destination, starts_on, ends_on, revision, updated_at, \
                jsonb_array_length(steps)::bigint AS step_count, \
                (SELECT count(*) FROM jsonb_array_elements(steps) s WHERE s->>'status' = 'done')::bigint AS done_count \
           FROM community.travel_plans \
          WHERE owner_user_id = $1 AND deleted_at IS NULL \
          ORDER BY updated_at DESC, id DESC LIMIT 200",
    )
    .bind(session.user.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let plans: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id.to_string(),
                "title": r.title,
                "destination": r.destination,
                "starts_on": r.starts_on.map(|d| d.format("%Y-%m-%d").to_string()),
                "ends_on": r.ends_on.map(|d| d.format("%Y-%m-%d").to_string()),
                "revision": r.revision,
                "updated_at": r.updated_at.to_rfc3339(),
                "step_count": r.step_count,
                "done_count": r.done_count,
            })
        })
        .collect();

    let mut out = Map::new();
    out.insert("plans".to_string(), Value::Array(plans));
    if session.origin != "api_token" {
        out.insert(
            "csrf_token".to_string(),
            json!(csrf_token(&session.session_id, &state.config.app_secret)),
        );
    }
    no_store_json(StatusCode::OK, Value::Object(out))
}

pub async fn travel_plans_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "travel.read",
        "GET /api/travel-plans/{id}",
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
    if let Err(resp) = require_travel_ready(pool).await {
        return resp;
    }

    let Some(plan_id) = parse_uuid_lower(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let row = match sqlx::query_as::<_, TravelPlanRow>(
        "SELECT id, title, destination, starts_on, ends_on, notes, steps, revision, \
                created_at, updated_at, deleted_at \
           FROM community.travel_plans \
          WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL",
    )
    .bind(plan_id)
    .bind(session.user.id)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    match format_travel_plan_output(pool, &row, session.user.id).await {
        Ok(plan) => no_store_json(StatusCode::OK, json!({ "plan": plan })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

async fn save_travel_plan(
    state: &CommunityState,
    ctx: &RequestContext,
    session: &moa_db::auth::SessionUser,
    existing_id: Option<Uuid>,
    obj: Map<String, Value>,
) -> Response {
    let pool = state.db.pool();
    let data = match validate_travel_plan_body(&obj) {
        Ok(d) => d,
        Err(resp) => return resp,
    };

    let wanted_rev = if existing_id.is_some() {
        match obj.get("revision").and_then(|v| v.as_i64()) {
            Some(r) if r >= 1 => Some(r),
            _ => return bad_req("계획을 새로 열고 다시 저장해 주세요."),
        }
    } else {
        None
    };

    let req_uuid = if existing_id.is_none() {
        let Some(rid_str) = obj.get("request_id").and_then(|v| v.as_str()) else {
            return bad_req(MSG_BAD_REQUEST);
        };
        let Some(rid) = parse_uuid_lower(rid_str) else {
            return bad_req(MSG_BAD_REQUEST);
        };
        Some(rid)
    } else {
        None
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM public.users WHERE id = $1 FOR UPDATE")
        .bind(session.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if let Some(pid) = existing_id {
        let old = match sqlx::query_as::<_, TravelPlanRow>(
            "SELECT id, title, destination, starts_on, ends_on, notes, steps, revision, \
                    created_at, updated_at, deleted_at \
               FROM community.travel_plans \
              WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(pid)
        .bind(session.user.id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(Some(r)) => r,
            Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        if Some(old.revision as i64) != wanted_rev {
            return json_err(
                StatusCode::CONFLICT,
                "다른 곳에서 계획이 바뀌었어요. 현재 입력을 복사해 둔 뒤 계획을 새로 열어 주세요.",
            );
        }
    } else if let Some(rid) = req_uuid {
        let prior = match sqlx::query_as::<_, TravelPlanRow>(
            "SELECT id, title, destination, starts_on, ends_on, notes, steps, revision, \
                    created_at, updated_at, deleted_at \
               FROM community.travel_plans \
              WHERE owner_user_id = $1 AND request_id = $2",
        )
        .bind(session.user.id)
        .bind(rid)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(r) => r,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if let Some(prior_row) = prior {
            if prior_row.deleted_at.is_some() {
                return json_err(
                    StatusCode::CONFLICT,
                    "삭제한 계획이에요. 새로운 계획으로 만들어 주세요.",
                );
            }
            if tx.commit().await.is_err() {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
            }
            return match format_travel_plan_output(pool, &prior_row, session.user.id).await {
                Ok(plan) => no_store_json(StatusCode::CREATED, json!({ "plan": plan })),
                Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            };
        }

        let count: i64 = match sqlx::query_scalar(
            "SELECT count(*) FROM community.travel_plans WHERE owner_user_id = $1 AND deleted_at IS NULL",
        )
        .bind(session.user.id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(c) => c,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if count >= 200 {
            return json_err(
                StatusCode::CONFLICT,
                "진행 중인 계획은 200개까지 보관할 수 있어요.",
            );
        }
    }

    let steps_json = Value::Array(data.steps);
    let saved_row = if let Some(pid) = existing_id {
        sqlx::query_as::<_, TravelPlanRow>(
            "UPDATE community.travel_plans \
                SET title = $1, destination = $2, starts_on = $3, ends_on = $4, \
                    notes = $5, steps = $6, revision = revision + 1, updated_at = now() \
              WHERE id = $7 AND owner_user_id = $8 \
              RETURNING id, title, destination, starts_on, ends_on, notes, steps, revision, \
                        created_at, updated_at, deleted_at",
        )
        .bind(&data.title)
        .bind(&data.destination)
        .bind(data.starts_on)
        .bind(data.ends_on)
        .bind(&data.notes)
        .bind(&steps_json)
        .bind(pid)
        .bind(session.user.id)
        .fetch_one(&mut *tx)
        .await
    } else {
        let new_id = Uuid::new_v4();
        sqlx::query_as::<_, TravelPlanRow>(
            "INSERT INTO community.travel_plans \
                (id, owner_user_id, title, destination, starts_on, ends_on, notes, steps, request_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             RETURNING id, title, destination, starts_on, ends_on, notes, steps, revision, \
                       created_at, updated_at, deleted_at",
        )
        .bind(new_id)
        .bind(session.user.id)
        .bind(&data.title)
        .bind(&data.destination)
        .bind(data.starts_on)
        .bind(data.ends_on)
        .bind(&data.notes)
        .bind(&steps_json)
        .bind(req_uuid)
        .fetch_one(&mut *tx)
        .await
    };

    let saved = match saved_row {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query(
        "UPDATE community.travel_plan_records \
            SET step_id = NULL \
          WHERE plan_id = $1 AND step_id IS NOT NULL \
            AND step_id NOT IN (SELECT (value->>'id')::uuid FROM jsonb_array_elements($2))",
    )
    .bind(saved.id)
    .bind(&steps_json)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let op = if existing_id.is_none() {
        "travel_create"
    } else {
        "travel_update"
    };
    let det = json!({ "operation": op });
    audit_community(
        state,
        ctx,
        Some(&session.user),
        "memory.change",
        Some("system"),
        None,
        Some("여행 계획"),
        "allow",
        None,
        Some(&det),
        "여행 계획 변경",
    )
    .await;

    let status = if existing_id.is_none() {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    match format_travel_plan_output(pool, &saved, session.user.id).await {
        Ok(plan) => no_store_json(status, json!({ "plan": plan })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn travel_plans_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "travel.write",
        "POST /api/travel-plans",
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
    if let Err(resp) = require_travel_ready(pool).await {
        return resp;
    }

    let obj = match parse_json_object(&body, TRAVEL_CREATE_MAX_BYTES, 8) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    save_travel_plan(&state, &ctx, &session, None, obj).await
}

pub async fn travel_plans_update(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "travel.write",
        "PATCH /api/travel-plans/{id}",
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
    if let Err(resp) = require_travel_ready(pool).await {
        return resp;
    }

    let Some(plan_id) = parse_uuid_lower(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let obj = match parse_json_object(&body, TRAVEL_CREATE_MAX_BYTES, 8) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    save_travel_plan(&state, &ctx, &session, Some(plan_id), obj).await
}

pub async fn travel_plans_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "travel.write",
        "DELETE /api/travel-plans/{id}",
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
    if let Err(resp) = require_travel_ready(pool).await {
        return resp;
    }

    let Some(plan_id) = parse_uuid_lower(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM public.users WHERE id = $1 FOR UPDATE")
        .bind(session.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let res = match sqlx::query(
        "UPDATE community.travel_plans \
            SET deleted_at = now() \
          WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL",
    )
    .bind(plan_id)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if res.rows_affected() == 0 {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let det = json!({ "operation": "travel_delete" });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "memory.change",
        Some("system"),
        None,
        Some("여행 계획"),
        "allow",
        None,
        Some(&det),
        "여행 계획 삭제",
    )
    .await;

    no_store_json(StatusCode::OK, json!({ "ok": true }))
}

async fn travel_plans_record_common(
    state: CommunityState,
    ctx: RequestContext,
    headers: HeaderMap,
    id_str: String,
    body: Bytes,
    remove: bool,
) -> Response {
    let route_pattern = if remove {
        "DELETE /api/travel-plans/{id}/records"
    } else {
        "POST /api/travel-plans/{id}/records"
    };
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "travel.write",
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

    let pool = state.db.pool();
    if let Err(resp) = require_travel_ready(pool).await {
        return resp;
    }

    let Some(plan_id) = parse_uuid_lower(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let obj = match parse_json_object(&body, TRAVEL_RECORD_MAX_BYTES, 4) {
        Ok(m) => m,
        Err(resp) => return resp,
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "post_id" | "step_id") {
            return bad_req(MSG_BAD_REQUEST);
        }
    }
    let Some(post_id) = obj.get("post_id").and_then(|v| v.as_str()).and_then(parse_uuid_lower) else {
        return bad_req(MSG_BAD_REQUEST);
    };

    let step_id_opt: Option<Uuid> = match obj.get("step_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if remove {
                // Only parsed for linking, ignore invalid step_id on unlink? Keep strict check if string passed?
                // PHP: if (!$remove && $stepId !== null && (!Memories::uuid($stepId) || !in_array(...)))
                parse_uuid_lower(s)
            } else {
                match parse_uuid_lower(s) {
                    Some(u) => Some(u),
                    None => {
                        return bad_req(
                            "일정이 바뀌었어요. 여행 전체에 연결하거나 일정을 다시 골라 주세요.",
                        )
                    }
                }
            }
        }
        Some(_) => {
            if !remove {
                return bad_req(
                    "일정이 바뀌었어요. 여행 전체에 연결하거나 일정을 다시 골라 주세요.",
                );
            }
            None
        }
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT id FROM public.users WHERE id = $1 FOR UPDATE")
        .bind(session.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let plan = match sqlx::query_as::<_, TravelPlanRow>(
        "SELECT id, title, destination, starts_on, ends_on, notes, steps, revision, \
                created_at, updated_at, deleted_at \
           FROM community.travel_plans \
          WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(plan_id)
    .bind(session.user.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let post_exists: Option<Uuid> = match sqlx::query_scalar(
        "SELECT id FROM community.memory_posts \
          WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(post_id)
    .bind(session.user.id)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    if post_exists.is_none() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if !remove {
        if let Some(sid) = step_id_opt {
            let sid_str = sid.to_string();
            let valid_step = plan
                .steps
                .as_array()
                .is_some_and(|arr| {
                    arr.iter()
                        .any(|st| st.get("id").and_then(|v| v.as_str()) == Some(sid_str.as_str()))
                });
            if !valid_step {
                return bad_req(
                    "일정이 바뀌었어요. 여행 전체에 연결하거나 일정을 다시 골라 주세요.",
                );
            }
        }
        let count: i64 = match sqlx::query_scalar(
            "SELECT count(*) FROM community.travel_plan_records \
              WHERE plan_id = $1 AND post_id <> $2",
        )
        .bind(plan_id)
        .bind(post_id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(c) => c,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if count >= 1000 {
            return json_err(
                StatusCode::CONFLICT,
                "한 여행에는 기록을 1,000개까지 연결할 수 있어요.",
            );
        }

        if sqlx::query(
            "INSERT INTO community.travel_plan_records (plan_id, post_id, step_id) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (plan_id, post_id) DO UPDATE SET step_id = EXCLUDED.step_id",
        )
        .bind(plan_id)
        .bind(post_id)
        .bind(step_id_opt)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    } else if sqlx::query(
        "DELETE FROM community.travel_plan_records WHERE plan_id = $1 AND post_id = $2",
    )
    .bind(plan_id)
    .bind(post_id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let updated = match sqlx::query_as::<_, TravelPlanRow>(
        "UPDATE community.travel_plans \
            SET revision = revision + 1, updated_at = now() \
          WHERE id = $1 AND owner_user_id = $2 \
          RETURNING id, title, destination, starts_on, ends_on, notes, steps, revision, \
                    created_at, updated_at, deleted_at",
    )
    .bind(plan_id)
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

    let op = if remove {
        "travel_unlink"
    } else {
        "travel_link"
    };
    let det = json!({ "operation": op });
    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "memory.change",
        Some("system"),
        None,
        Some("여행 계획"),
        "allow",
        None,
        Some(&det),
        "여행 계획 기록 연결 변경",
    )
    .await;

    match format_travel_plan_output(pool, &updated, session.user.id).await {
        Ok(plan) => no_store_json(StatusCode::OK, json!({ "plan": plan })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

pub async fn travel_plans_records_post(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    travel_plans_record_common(state, ctx, headers, id_str, body, false).await
}

pub async fn travel_plans_records_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Bytes,
) -> Response {
    travel_plans_record_common(state, ctx, headers, id_str, body, true).await
}
