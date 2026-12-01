use std::collections::HashMap;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::FromRow;
use uuid::Uuid;

use moa_core::RequestContext;
use moa_web::shell::ShellModule;

use crate::anon::{
    community_anon_label_map, community_anon_person_from_map, community_page_is_anon_fields,
};
use crate::authz::{
    authz_error_message, decide_anon_reveal, decide_board_request, decide_report_create,
    decide_report_manage, AuthUser,
};
use crate::boards_handlers::{
    clean_plain_text, clean_single_line_text, community_board_create, community_page_hide_write,
    sql_error_code, target_title_30, to_auth_page_row, to_auth_user, CreateBoardInput,
};
use crate::comments_notify::{
    community_comment_hide_write, community_comment_row, community_comment_row_by_public_id,
    community_notify, to_auth_comment_row,
};
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_pos_num, parse_uuid_str,
    require_community, CommunityState,
};
use crate::shared_sql::{
    community_page_is_anon, community_page_row, community_page_row_by_id, load_user_permissions,
};
use crate::shell_views::{render_community_app_shell, CommunityAppShellParams};

/// Maximum open reports allowed per user.
const MAX_OPEN_REPORTS: i64 = 10;
/// Maximum reports created per user in 24 hours.
const MAX_DAILY_REPORTS: i64 = 20;
/// Maximum open board requests allowed per user.
const MAX_OPEN_BOARD_REQUESTS: i64 = 5;
/// Maximum board requests created per user in 24 hours.
const MAX_DAILY_BOARD_REQUESTS: i64 = 10;

/// `POST /community/api/reports` — Creates a moderation report on a cafe post or comment.
pub async fn reports_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "authenticated",
        "POST /api/reports",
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

    let Some(page_uuid) = obj
        .get("page_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("신고할 글 ID가 필요합니다.");
    };
    let comment_uuid = match obj.get("comment_id") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().and_then(parse_uuid_str) {
            Some(u) => Some(u),
            None => return bad_req("잘못된 댓글 ID입니다."),
        },
    };
    let reason_kind = obj
        .get("reason_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !matches!(
        reason_kind,
        "abuse" | "defamation" | "privacy" | "spam" | "other"
    ) {
        return bad_req("잘못된 신고 사유입니다.");
    }
    let detail_raw = obj.get("detail").and_then(Value::as_str).unwrap_or("");
    let detail_text = clean_plain_text(detail_raw, 500);
    if reason_kind == "other" && detail_text.is_empty() {
        return bad_req("기타 사유는 상세 설명을 적어주세요.");
    }
    let detail_opt = if detail_text.is_empty() {
        None
    } else {
        Some(detail_text)
    };

    let pool = state.db.pool();
    let page = match community_page_row(pool, page_uuid, &session.user).await {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "대상을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let comment = if let Some(cuuid) = comment_uuid {
        match community_comment_row_by_public_id(pool, cuuid).await {
            Ok(Some(c)) => Some(c),
            Ok(None) => return json_err(StatusCode::NOT_FOUND, "댓글을 찾을 수 없습니다."),
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        }
    } else {
        None
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    let auth_comment = comment.as_ref().map(to_auth_comment_row);
    let (ok, reason) = decide_report_create(&auth_user, &auth_page, auth_comment.as_ref(), &perms);
    if !ok {
        if reason == "not_found" {
            return json_err(StatusCode::NOT_FOUND, "대상을 찾을 수 없습니다.");
        }
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "report.create",
            Some("page"),
            Some(page.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(reason),
            Some(&json!({ "page_public_id": page.public_id.to_string() })),
            "신고 접수 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "신고를 접수하지 못했습니다."),
    };
    if sqlx::query("SELECT pg_advisory_xact_lock(25005, $1)")
        .bind(session.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "신고를 접수하지 못했습니다.");
    }

    let open_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.reports \
          WHERE reporter_id = $1 AND status = 'open'",
    )
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);
    if open_cnt >= MAX_OPEN_REPORTS {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "처리 대기 중인 신고가 너무 많습니다.",
        );
    }

    let daily_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.reports \
          WHERE reporter_id = $1 AND created_at >= now() - interval '24 hours'",
    )
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);
    if daily_cnt >= MAX_DAILY_REPORTS {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "하루에 보낼 수 있는 신고 횟수를 넘었습니다.",
        );
    }

    #[derive(FromRow)]
    struct CreatedReport {
        id: i64,
        public_id: Uuid,
        created_at: DateTime<Utc>,
    }
    let created = match sqlx::query_as::<_, CreatedReport>(
        "INSERT INTO community.reports (page_id, comment_id, reporter_id, reason_kind, detail) \
         VALUES ($1, $2, $3, $4, $5) \
         RETURNING id, public_id, created_at",
    )
    .bind(page.id)
    .bind(comment.as_ref().map(|c| c.id))
    .bind(session.user.id)
    .bind(reason_kind)
    .bind(detail_opt.as_deref())
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(err) => {
            let _ = tx.rollback().await;
            if sql_error_code(&err).as_deref() == Some("23505") {
                return json_err(
                    StatusCode::CONFLICT,
                    "이미 같은 대상에 대한 신고가 접수되어 있습니다.",
                );
            }
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "신고를 접수하지 못했습니다.");
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "신고를 접수하지 못했습니다.");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "report.create",
        Some("report"),
        Some(created.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&json!({
            "report_public_id": created.public_id.to_string(),
            "page_public_id": page.public_id.to_string(),
            "comment_id": comment.as_ref().map(|c| c.public_id.to_string()),
            "reason_kind": reason_kind,
        })),
        "신고 접수",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "report": {
                "id": created.public_id.to_string(),
                "status": "open",
                "reason_kind": reason_kind,
                "created_at": created.created_at.to_rfc3339(),
            }
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct ReportsListQuery {
    pub status: Option<String>,
}

/// `GET /community/api/reports` — Admin report queue with anonymous author redaction.
pub async fn reports_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<ReportsListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/reports",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let status_filter = match query.status.as_deref().map(str::trim) {
        None | Some("") | Some("open") => Some("open"),
        Some("done") | Some("closed") => Some("done"),
        Some("hidden") => Some("hidden"),
        Some("rejected") => Some("rejected"),
        Some("all") => None,
        Some(_) => return bad_req("잘못된 상태 필터입니다."),
    };

    #[derive(FromRow)]
    struct ReportItemRow {
        #[allow(dead_code)]
        id: i64,
        public_id: Uuid,
        reason_kind: String,
        detail: Option<String>,
        status: String,
        resolution_note: Option<String>,
        created_at: DateTime<Utc>,
        resolved_at: Option<DateTime<Utc>>,
        reporter_username: String,
        reporter_display_name: Option<String>,
        resolver_username: Option<String>,
        resolver_display_name: Option<String>,
        page_id: i64,
        page_public_id: Uuid,
        page_title: String,
        page_author_id: Option<i64>,
        page_visibility: String,
        published_board_id: Option<i64>,
        page_hidden_at: Option<DateTime<Utc>>,
        page_deleted_at: Option<DateTime<Utc>>,
        space_kind: String,
        space_board_kind: Option<String>,
        space_name: String,
        pub_kind: Option<String>,
        pub_board_kind: Option<String>,
        pub_name: Option<String>,
        page_author_username: Option<String>,
        page_author_display_name: Option<String>,
        comment_public_id: Option<Uuid>,
        comment_body: Option<String>,
        comment_author_id: Option<i64>,
        comment_hidden_at: Option<DateTime<Utc>>,
        comment_deleted_at: Option<DateTime<Utc>>,
        comment_author_username: Option<String>,
        comment_author_display_name: Option<String>,
    }

    let where_clause = match status_filter {
        Some("open") => "WHERE r.status = 'open'",
        Some("done") => "WHERE r.status IN ('hidden', 'rejected')",
        Some("hidden") => "WHERE r.status = 'hidden'",
        Some("rejected") => "WHERE r.status = 'rejected'",
        _ => "",
    };

    let sql = format!(
        "SELECT r.id, r.public_id, r.reason_kind, r.detail, r.status, r.resolution_note, \
                r.created_at, r.resolved_at, \
                rep.username AS reporter_username, rep.display_name AS reporter_display_name, \
                res.username AS resolver_username, res.display_name AS resolver_display_name, \
                p.id AS page_id, p.public_id AS page_public_id, p.title AS page_title, \
                p.author_id AS page_author_id, p.visibility AS page_visibility, \
                p.published_board_id, p.hidden_at AS page_hidden_at, p.deleted_at AS page_deleted_at, \
                s.kind AS space_kind, s.board_kind AS space_board_kind, s.name AS space_name, \
                pb.kind AS pub_kind, pb.board_kind AS pub_board_kind, pb.name AS pub_name, \
                pau.username AS page_author_username, pau.display_name AS page_author_display_name, \
                c.public_id AS comment_public_id, c.body AS comment_body, \
                c.author_id AS comment_author_id, c.hidden_at AS comment_hidden_at, \
                c.deleted_at AS comment_deleted_at, \
                cau.username AS comment_author_username, cau.display_name AS comment_author_display_name \
           FROM community.reports r \
           JOIN public.users rep ON rep.id = r.reporter_id \
           LEFT JOIN public.users res ON res.id = r.resolved_by \
           JOIN community.pages p ON p.id = r.page_id \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
           LEFT JOIN public.users pau ON pau.id = p.author_id \
           LEFT JOIN community.comments c ON c.id = r.comment_id \
           LEFT JOIN public.users cau ON cau.id = c.author_id \
          {where_clause} \
          ORDER BY (r.status = 'open') DESC, r.created_at DESC, r.id DESC \
          LIMIT 200"
    );

    let pool = state.db.pool();
    let rows = match sqlx::query_as::<_, ReportItemRow>(&sql).fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "신고 목록을 불러오지 못했습니다.",
            );
        }
    };

    // Preload anon label maps per anonymous page_id to avoid N+1 queries.
    let mut anon_uids_by_page: HashMap<i64, (i64, Vec<i64>)> = HashMap::new();
    for r in &rows {
        let is_anon = community_page_is_anon_fields(
            Some(&r.space_kind),
            r.space_board_kind.as_deref(),
            Some(&r.page_visibility),
            r.published_board_id,
            r.pub_kind.as_deref(),
            r.pub_board_kind.as_deref(),
        );
        if is_anon {
            let entry = anon_uids_by_page
                .entry(r.page_id)
                .or_insert_with(|| (r.page_author_id.unwrap_or(0), Vec::new()));
            if let Some(pa) = r.page_author_id {
                if !entry.1.contains(&pa) {
                    entry.1.push(pa);
                }
            }
            if let Some(ca) = r.comment_author_id {
                if !entry.1.contains(&ca) {
                    entry.1.push(ca);
                }
            }
        }
    }

    let mut label_maps: HashMap<i64, HashMap<i64, String>> = HashMap::new();
    for (pid, (writer_id, uids)) in anon_uids_by_page {
        if let Ok(m) = community_anon_label_map(pool, pid, writer_id, &uids).await {
            label_maps.insert(pid, m);
        }
    }

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let is_anon = community_page_is_anon_fields(
                Some(&r.space_kind),
                r.space_board_kind.as_deref(),
                Some(&r.page_visibility),
                r.published_board_id,
                r.pub_kind.as_deref(),
                r.pub_board_kind.as_deref(),
            );
            let lmap = label_maps.get(&r.page_id);

            let target_author = if r.comment_public_id.is_some() {
                if is_anon {
                    let person = lmap.and_then(|m| {
                        community_anon_person_from_map(
                            r.page_author_id.unwrap_or(0),
                            r.comment_author_id,
                            session.user.id,
                            m,
                        )
                    });
                    match person {
                        Some(p) => json!({
                            "username": p.username,
                            "display_name": p.display_name,
                            "anon": true,
                            "is_me": p.is_me,
                        }),
                        None => json!({
                            "username": Value::Null,
                            "display_name": "익명",
                            "anon": true,
                            "is_me": false,
                        }),
                    }
                } else {
                    json!({
                        "username": r.comment_author_username,
                        "display_name": r.comment_author_display_name,
                        "anon": false,
                    })
                }
            } else if is_anon {
                let person = lmap.and_then(|m| {
                    community_anon_person_from_map(
                        r.page_author_id.unwrap_or(0),
                        r.page_author_id,
                        session.user.id,
                        m,
                    )
                });
                match person {
                    Some(p) => json!({
                        "username": p.username,
                        "display_name": p.display_name,
                        "anon": true,
                        "is_me": p.is_me,
                    }),
                    None => json!({
                        "username": Value::Null,
                        "display_name": "글쓴이",
                        "anon": true,
                        "is_me": false,
                    }),
                }
            } else {
                json!({
                    "username": r.page_author_username,
                    "display_name": r.page_author_display_name,
                    "anon": false,
                })
            };

            let board_name = if r.space_kind == "board" {
                r.space_name
            } else {
                r.pub_name.unwrap_or(r.space_name)
            };

            json!({
                "id": r.public_id.to_string(),
                "reason_kind": r.reason_kind,
                "detail": r.detail,
                "status": r.status,
                "resolution_note": r.resolution_note,
                "created_at": r.created_at.to_rfc3339(),
                "resolved_at": r.resolved_at.map(|d| d.to_rfc3339()),
                "reporter": {
                    "username": r.reporter_username,
                    "display_name": r.reporter_display_name,
                },
                "resolver": r.resolver_username.map(|u| json!({
                    "username": u,
                    "display_name": r.resolver_display_name,
                })),
                "target_kind": if r.comment_public_id.is_some() { "comment" } else { "page" },
                "page_id": r.page_public_id.to_string(),
                "page_title": r.page_title,
                "board_name": board_name,
                "is_anon": is_anon,
                "target_author": target_author,
                "page_hidden": r.page_hidden_at.is_some(),
                "page_deleted": r.page_deleted_at.is_some(),
                "comment_id": r.comment_public_id.map(|u| u.to_string()),
                "comment_body": r.comment_body,
                "comment_hidden": r.comment_hidden_at.is_some(),
                "comment_deleted": r.comment_deleted_at.is_some(),
                "can_reveal": is_anon,
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "reports": items }))).into_response()
}

/// `GET /community/reports` — Admin HTML page for moderation reports.
pub async fn reports_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /reports",
        true,
        false,
        Some("community/reports"),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let body_html = r##"    <header class="page-head">
      <div class="page-head__text">
        <h1 class="page-head__title">신고함</h1>
        <p class="page-head__sub">카페 글 · 댓글에 들어온 신고를 처리해요. 익명게시판의 쓴 사람은 이름표로만 보이고, 「작성자 확인」은 감사 기록에 남아요.</p>
      </div>
    </header>

    <p id="msg" class="msg" role="alert" aria-live="polite"></p>

    <div id="reports-tabs"></div>

    <div class="table-wrap">
      <table class="files">
        <thead>
          <tr><th>대상</th><th>사유</th><th>신고자</th><th>신고 수</th><th>시각</th><th>상태</th></tr>
        </thead>
        <tbody id="reports-body"></tbody>
      </table>
    </div>
    <p id="reports-empty" class="muted" hidden>열린 신고가 없습니다.</p>

    <aside id="report-pane" class="task-pane" aria-label="신고 처리" hidden></aside>"##;

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: true,
            title: "신고함",
            active_nav: "community-reports",
            page_key: "community-reports",
            help_key: Some("community-board"),
            msg_top: true,
            page_kind: None,
            body_html,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;

    no_store_html(StatusCode::OK, html)
}

#[derive(FromRow)]
struct DbReportRow {
    id: i64,
    public_id: Uuid,
    page_id: i64,
    comment_id: Option<i64>,
    status: String,
    reason_kind: String,
}

/// `POST /community/api/reports/{id}/resolve` — Resolves a report (`hide` or `reject`), respecting
/// `tbox_app` column-level UPDATE `(status, resolved_by, resolution_note, resolved_at)`.
pub async fn report_resolve(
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
        "POST /api/reports/{id}/resolve",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(report_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "신고를 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };

    let action_raw = obj
        .get("action")
        .or_else(|| obj.get("decision"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let next_status = match action_raw {
        "hide" | "hidden" => "hidden",
        "reject" | "rejected" | "dismiss" => "rejected",
        _ => return bad_req("잘못된 처리 방식입니다."),
    };

    let note_raw = obj
        .get("note")
        .or_else(|| obj.get("resolution_note"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let note_text = clean_plain_text(note_raw, 500);
    let note_opt = if note_text.is_empty() {
        None
    } else {
        Some(note_text.clone())
    };

    let pool = state.db.pool();
    let report = match sqlx::query_as::<_, DbReportRow>(
        "SELECT id, public_id, page_id, comment_id, status, reason_kind \
           FROM community.reports WHERE public_id = $1",
    )
    .bind(report_uuid)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "신고를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if report.status != "open" {
        return json_err(StatusCode::CONFLICT, "이미 처리된 신고입니다.");
    }

    let auth_user = AuthUser::from(&session);
    let (ok, deny_reason) = decide_report_manage(&auth_user);
    if !ok {
        return json_err(StatusCode::FORBIDDEN, authz_error_message(deny_reason));
    }

    let page = match community_page_row_by_id(pool, report.page_id, &session.user, false, true, false).await {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "대상 글을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    // Update report status first with column-level granted columns only (`status, resolved_by, resolution_note, resolved_at`),
    // enforcing `status = 'open'` atomically to guard against concurrent resolution.
    let resolved_at: Option<DateTime<Utc>> = match sqlx::query_scalar(
        "UPDATE community.reports \
            SET status = $2, \
                resolved_by = $3, \
                resolution_note = $4, \
                resolved_at = now() \
          WHERE id = $1 AND status = 'open' \
          RETURNING resolved_at",
    )
    .bind(report.id)
    .bind(next_status)
    .bind(session.user.id)
    .bind(note_opt.as_deref())
    .fetch_optional(pool)
    .await
    {
        Ok(ts) => ts,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "신고를 처리하지 못했습니다."),
    };

    let Some(resolved_ts) = resolved_at else {
        return json_err(StatusCode::CONFLICT, "이미 처리된 신고입니다.");
    };

    if next_status == "hidden" {
        if let Some(cid) = report.comment_id {
            if let Ok(Some(comment)) = community_comment_row(pool, cid).await {
                if comment.hidden_at.is_none() {
                    let _ = community_comment_hide_write(
                        &state,
                        &ctx,
                        &session.user,
                        &comment,
                        &page,
                        true,
                        &note_text,
                        Some(report.id),
                    )
                    .await;
                }
            }
        } else if page.deleted_at.is_none() && page.hidden_at.is_none() {
            let _ = community_page_hide_write(
                &state,
                &ctx,
                &session.user,
                &page,
                true,
                &note_text,
                Some(report.id),
            )
            .await;
        }
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "report.resolve",
        Some("report"),
        Some(report.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&json!({
            "report_public_id": report.public_id.to_string(),
            "status": next_status,
            "reason_kind": report.reason_kind,
            "has_note": note_opt.is_some(),
        })),
        "신고 처리",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "report": {
                "id": report.public_id.to_string(),
                "status": next_status,
                "resolution_note": note_opt,
                "resolved_at": resolved_ts.to_rfc3339(),
            }
        })),
    )
        .into_response()
}

/// `POST /community/api/reports/{id}/reveal` — Reveals anonymous author identity to a reauthenticated admin.
pub async fn report_reveal(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/reports/{id}/reveal",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(report_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "신고를 찾을 수 없습니다.");
    };

    let reason_note = body
        .as_ref()
        .and_then(|Json(v)| v.get("reason").and_then(Value::as_str))
        .map(|s| clean_single_line_text(s, 300))
        .unwrap_or_default();

    let pool = state.db.pool();
    let report = match sqlx::query_as::<_, DbReportRow>(
        "SELECT id, public_id, page_id, comment_id, status, reason_kind \
           FROM community.reports WHERE public_id = $1",
    )
    .bind(report_uuid)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "신고를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let page = match community_page_row_by_id(pool, report.page_id, &session.user, false, true, false).await {
        Ok(Some(p)) => p,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "대상 글을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = AuthUser::from(&session);
    let auth_page = to_auth_page_row(&page);
    let (ok, deny_reason) = decide_anon_reveal(&auth_user, &auth_page);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "report.reveal",
            Some("report"),
            Some(report.id),
            Some(&target_title_30(&page.title)),
            "deny",
            Some(deny_reason),
            Some(&json!({ "report_public_id": report.public_id.to_string() })),
            "익명 작성자 확인 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(deny_reason));
    }

    if !community_page_is_anon(&page) {
        return bad_req("익명게시판 대상만 확인할 수 있습니다.");
    }

    let target_user_id: Option<i64> = if let Some(cid) = report.comment_id {
        #[derive(FromRow)]
        struct CAuth {
            author_id: i64,
        }
        sqlx::query_as::<_, CAuth>("SELECT author_id FROM community.comments WHERE id = $1")
            .bind(cid)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .map(|r| r.author_id)
    } else {
        page.author_id
    };

    let Some(uid) = target_user_id else {
        return json_err(StatusCode::NOT_FOUND, "작성자 정보를 찾을 수 없습니다.");
    };

    #[derive(FromRow)]
    struct RevealedUser {
        id: i64,
        username: String,
        display_name: Option<String>,
        role: String,
        team_name: Option<String>,
    }
    let revealed = match sqlx::query_as::<_, RevealedUser>(
        "SELECT u.id, u.username, u.display_name, u.role, t.name AS team_name \
           FROM public.users u \
           LEFT JOIN public.teams t ON t.id = u.team_id \
          WHERE u.id = $1",
    )
    .bind(uid)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(u)) => u,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "작성자를 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut detail = Map::new();
    detail.insert(
        "report_public_id".to_string(),
        json!(report.public_id.to_string()),
    );
    detail.insert(
        "page_public_id".to_string(),
        json!(page.public_id.to_string()),
    );
    detail.insert("revealed_user_id".to_string(), json!(revealed.id));
    if let Some(cid) = report.comment_id {
        detail.insert("comment_id".to_string(), json!(cid));
    }
    if !reason_note.is_empty() {
        detail.insert("reason".to_string(), json!(reason_note));
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "report.reveal",
        Some("report"),
        Some(report.id),
        Some(&target_title_30(&page.title)),
        "allow",
        None,
        Some(&Value::Object(detail)),
        "익명 작성자 확인",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "author": {
                "id": revealed.id,
                "username": revealed.username,
                "display_name": revealed.display_name,
                "role": revealed.role,
                "team_name": revealed.team_name,
            }
        })),
    )
        .into_response()
}

/// `POST /community/api/board-requests` — Submits a request for a new cafe board.
pub async fn board_requests_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "authenticated",
        "POST /api/board-requests",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let auth_user = to_auth_user(&session.user);
    let (ok, reason) = decide_board_request(&auth_user);
    if !ok {
        audit_community(
            &state,
            &ctx,
            Some(&session.user),
            "board_request.create",
            None,
            None,
            None,
            "deny",
            Some(reason),
            None,
            "게시판 요청 거부",
        )
        .await;
        return json_err(StatusCode::FORBIDDEN, authz_error_message(reason));
    }

    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };

    let name = clean_single_line_text(
        obj.get("name").and_then(Value::as_str).unwrap_or(""),
        40,
    );
    if name.is_empty() {
        return bad_req("게시판 이름(1~40자)이 필요합니다.");
    }
    let purpose = clean_plain_text(
        obj.get("purpose").and_then(Value::as_str).unwrap_or(""),
        500,
    );
    if purpose.is_empty() {
        return bad_req("요청 목적(1~500자)이 필요합니다.");
    }
    let anonymous = obj
        .get("anonymous")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "요청을 저장하지 못했습니다."),
    };
    if sqlx::query("SELECT pg_advisory_xact_lock(25007, $1)")
        .bind(session.user.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        let _ = tx.rollback().await;
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "요청을 저장하지 못했습니다.");
    }

    let open_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.board_requests \
          WHERE requester_id = $1 AND status = 'open'",
    )
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);
    if open_cnt >= MAX_OPEN_BOARD_REQUESTS {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "처리 대기 중인 게시판 요청이 너무 많습니다.",
        );
    }

    let daily_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM community.board_requests \
          WHERE requester_id = $1 AND created_at >= now() - interval '24 hours'",
    )
    .bind(session.user.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(0);
    if daily_cnt >= MAX_DAILY_BOARD_REQUESTS {
        let _ = tx.rollback().await;
        return json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "하루에 보낼 수 있는 게시판 요청 횟수를 넘었습니다.",
        );
    }

    #[derive(FromRow)]
    struct CreatedReq {
        id: i64,
        public_id: Uuid,
        created_at: DateTime<Utc>,
    }
    let created = match sqlx::query_as::<_, CreatedReq>(
        "INSERT INTO community.board_requests (requester_id, name, purpose, anonymous) \
         VALUES ($1, $2, $3, $4) \
         RETURNING id, public_id, created_at",
    )
    .bind(session.user.id)
    .bind(&name)
    .bind(&purpose)
    .bind(anonymous)
    .fetch_one(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => {
            let _ = tx.rollback().await;
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "요청을 저장하지 못했습니다.");
        }
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "요청을 저장하지 못했습니다.");
    }

    // Notify active admins (`kind = 'board_request'`).
    if let Ok(admin_ids) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM public.users WHERE role = 'Admin' AND is_active = true AND id <> $1",
    )
    .bind(session.user.id)
    .fetch_all(pool)
    .await
    {
        let meta = json!({
            "request_id": created.public_id.to_string(),
            "name": name,
            "anonymous": anonymous,
        });
        for aid in admin_ids {
            let _ = community_notify(
                pool,
                aid,
                "board_request",
                Some(session.user.id),
                None,
                None,
                None,
                Some(meta.clone()),
            )
            .await;
        }
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "board_request.create",
        Some("board_request"),
        Some(created.id),
        Some(&name),
        "allow",
        None,
        Some(&json!({
            "request_public_id": created.public_id.to_string(),
            "anonymous": anonymous,
        })),
        "게시판 만들기 요청",
    )
    .await;

    (
        StatusCode::CREATED,
        Json(json!({
            "request": {
                "id": created.public_id.to_string(),
                "name": name,
                "purpose": purpose,
                "anonymous": anonymous,
                "status": "open",
                "created_at": created.created_at.to_rfc3339(),
            }
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct BoardRequestsListQuery {
    pub status: Option<String>,
}

/// `GET /community/api/board-requests` — Admin list of board creation requests.
pub async fn board_requests_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<BoardRequestsListQuery>,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/board-requests",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let status_filter = match query.status.as_deref().map(str::trim) {
        None | Some("") | Some("open") => Some("open"),
        Some("done") | Some("closed") => Some("done"),
        Some("created") => Some("created"),
        Some("rejected") => Some("rejected"),
        Some("all") => None,
        Some(_) => return bad_req("잘못된 상태 필터입니다."),
    };

    let where_clause = match status_filter {
        Some("open") => "WHERE br.status = 'open'",
        Some("done") => "WHERE br.status IN ('created', 'rejected')",
        Some("created") => "WHERE br.status = 'created'",
        Some("rejected") => "WHERE br.status = 'rejected'",
        _ => "",
    };

    #[derive(FromRow)]
    struct ReqRow {
        public_id: Uuid,
        name: String,
        purpose: String,
        anonymous: bool,
        status: String,
        decision_note: Option<String>,
        board_id: Option<i64>,
        board_name: Option<String>,
        created_at: DateTime<Utc>,
        decided_at: Option<DateTime<Utc>>,
        requester_username: String,
        requester_display_name: Option<String>,
        decider_username: Option<String>,
        decider_display_name: Option<String>,
    }

    let sql = format!(
        "SELECT br.public_id, br.name, br.purpose, br.anonymous, br.status, br.decision_note, \
                br.board_id, s.name AS board_name, br.created_at, br.decided_at, \
                req.username AS requester_username, req.display_name AS requester_display_name, \
                dec.username AS decider_username, dec.display_name AS decider_display_name \
           FROM community.board_requests br \
           JOIN public.users req ON req.id = br.requester_id \
           LEFT JOIN public.users dec ON dec.id = br.decided_by \
           LEFT JOIN community.spaces s ON s.id = br.board_id \
          {where_clause} \
          ORDER BY (br.status = 'open') DESC, br.created_at DESC, br.id DESC \
          LIMIT 200"
    );

    let rows = match sqlx::query_as::<_, ReqRow>(&sql)
        .fetch_all(state.db.pool())
        .await
    {
        Ok(r) => r,
        Err(_) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "게시판 요청 목록을 불러오지 못했습니다.",
            );
        }
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.public_id.to_string(),
                "name": r.name,
                "purpose": r.purpose,
                "anonymous": r.anonymous,
                "status": r.status,
                "decision_note": r.decision_note,
                "board_id": r.board_id,
                "board_name": r.board_name,
                "created_at": r.created_at.to_rfc3339(),
                "decided_at": r.decided_at.map(|d| d.to_rfc3339()),
                "requester": {
                    "username": r.requester_username,
                    "display_name": r.requester_display_name,
                },
                "decider": r.decider_username.map(|u| json!({
                    "username": u,
                    "display_name": r.decider_display_name,
                })),
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "requests": items }))).into_response()
}

/// `GET /community/board-requests` — Admin HTML page for cafe board requests.
pub async fn board_requests_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /board-requests",
        true,
        false,
        Some("community/board-requests"),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let body_html = r##"    <header class="page-head">
      <div class="page-head__text">
        <h1 class="page-head__title">게시판 요청</h1>
        <p class="page-head__sub">직원이 보낸 「게시판 만들어 주세요」 요청이에요. 만들면 「우리 공간」 카페에 게시판이 생기고 요청한 사람에게 알림이 가요.</p>
      </div>
    </header>

    <p id="msg" class="msg" role="alert" aria-live="polite"></p>

    <div id="requests-tabs"></div>

    <div class="table-wrap">
      <table class="files">
        <thead>
          <tr><th>이름</th><th>쓰임</th><th>요청한 사람</th><th>시각</th><th>상태</th><th>동작</th></tr>
        </thead>
        <tbody id="requests-body"></tbody>
      </table>
    </div>
    <p id="requests-empty" class="muted" hidden>열린 요청이 없습니다.</p>"##;

    let html = render_community_app_shell(
        &state,
        &headers,
        &session,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: true,
            title: "게시판 요청",
            active_nav: "community-board-requests",
            page_key: "community-board-requests",
            help_key: Some("community-board"),
            msg_top: true,
            page_kind: None,
            body_html,
            extra_defer_scripts: &[],
            page_css: &["community/community.css"],
        },
    )
    .await;

    no_store_html(StatusCode::OK, html)
}

/// `POST /community/api/board-requests/{id}/decide` — Approves (creating a board) or rejects a request.
/// Strictly uses `tbox_app`'s column-level UPDATE `(status, decided_by, decision_note, board_id, decided_at)`.
pub async fn board_request_decide(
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
        "POST /api/board-requests/{id}/decide",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(req_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, "게시판 요청을 찾을 수 없습니다.");
    };
    let Ok(Json(val)) = body else {
        return bad_req("JSON 요청 본문이 필요합니다.");
    };
    let Some(obj) = val.as_object() else {
        return bad_req("JSON 객체가 필요합니다.");
    };

    let action_raw = obj
        .get("action")
        .or_else(|| obj.get("decision"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let approve = match action_raw {
        "create" | "created" | "approve" => true,
        "reject" | "rejected" => false,
        _ => return bad_req("잘못된 결정입니다."),
    };

    let note_raw = obj
        .get("note")
        .or_else(|| obj.get("decision_note"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let note_text = clean_plain_text(note_raw, 500);
    let note_opt = if note_text.is_empty() {
        None
    } else {
        Some(note_text)
    };

    #[derive(FromRow)]
    struct DbReq {
        id: i64,
        public_id: Uuid,
        requester_id: i64,
        name: String,
        purpose: String,
        anonymous: bool,
        status: String,
    }

    let pool = state.db.pool();
    let req_row = match sqlx::query_as::<_, DbReq>(
        "SELECT id, public_id, requester_id, name, purpose, anonymous, status \
           FROM community.board_requests WHERE public_id = $1",
    )
    .bind(req_uuid)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return json_err(StatusCode::NOT_FOUND, "게시판 요청을 찾을 수 없습니다."),
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if req_row.status != "open" {
        return json_err(StatusCode::CONFLICT, "이미 처리된 요청입니다.");
    }

    let mut created_board_val: Option<Value> = None;
    let mut created_board_id: Option<i64> = None;

    if approve {
        let perms = match load_user_permissions(pool, &session.user.role).await {
            Ok(p) => p,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };

        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| req_row.name.clone());
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| req_row.purpose.clone());
        let access_level = obj
            .get("access_level")
            .and_then(Value::as_str)
            .unwrap_or("internal")
            .to_string();
        let team_id = obj.get("team_id").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(parse_pos_num))
        });
        let board_kind = obj
            .get("board_kind")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                if req_row.anonymous {
                    "anonymous".to_string()
                } else {
                    "discussion".to_string()
                }
            });
        let area = obj
            .get("area")
            .and_then(Value::as_str)
            .unwrap_or("cafe")
            .to_string();

        let summary = match community_board_create(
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
            Some("board_request"),
        )
        .await
        {
            Ok(s) => s,
            Err(resp) => return resp,
        };
        created_board_id = summary.get("id").and_then(Value::as_i64);
        created_board_val = Some(summary);
    }

    let next_status = if approve { "created" } else { "rejected" };
    let decided_at: Option<DateTime<Utc>> = match sqlx::query_scalar(
        "UPDATE community.board_requests \
            SET status = $2, \
                decided_by = $3, \
                decided_at = now(), \
                decision_note = $4, \
                board_id = $5 \
          WHERE id = $1 AND status = 'open' \
          RETURNING decided_at",
    )
    .bind(req_row.id)
    .bind(next_status)
    .bind(session.user.id)
    .bind(note_opt.as_deref())
    .bind(created_board_id)
    .fetch_optional(pool)
    .await
    {
        Ok(ts) => ts,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "결정을 저장하지 못했습니다."),
    };

    let Some(decided_ts) = decided_at else {
        return json_err(StatusCode::CONFLICT, "이미 처리된 요청입니다.");
    };

    if req_row.requester_id != session.user.id {
        let meta = json!({
            "request_id": req_row.public_id.to_string(),
            "status": next_status,
            "name": req_row.name,
            "board_id": created_board_id,
            "note": note_opt,
        });
        let _ = community_notify(
            pool,
            req_row.requester_id,
            "board_request_done",
            Some(session.user.id),
            None,
            None,
            None,
            Some(meta),
        )
        .await;
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "board_request.decide",
        Some("board_request"),
        Some(req_row.id),
        Some(&req_row.name),
        "allow",
        None,
        Some(&json!({
            "request_public_id": req_row.public_id.to_string(),
            "status": next_status,
            "board_id": created_board_id,
        })),
        if approve {
            "게시판 요청 승인·생성"
        } else {
            "게시판 요청 반려"
        },
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "request": {
                "id": req_row.public_id.to_string(),
                "status": next_status,
                "decision_note": note_opt,
                "board_id": created_board_id,
                "decided_at": decided_ts.to_rfc3339(),
            },
            "board": created_board_val,
        })),
    )
        .into_response()
}
