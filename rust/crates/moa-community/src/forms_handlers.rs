use axum::body::Bytes;
use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use serde_json::{json, Value};
use sqlx::{Executor, Postgres};

use moa_core::authz::PermissionSpec;
use moa_core::RequestContext;
use moa_db::models::UserRow;
use moa_web::html::escape_html;
use moa_web::shell::ShellModule;

use crate::authz::{decide_form_submit, FormViewRow, MSG_NOT_FOUND};
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_uuid_str, require_community,
    CommunityState,
};
use crate::databases_handlers::community_target_title;
use crate::db_props::{
    community_db_row, community_db_schema_of, community_db_views_of, community_form_create_response,
    community_form_public_definition, community_form_values, is_view_id, to_auth_page_row,
    to_auth_user_from_row, DbRow, FormSubmitError, PropDef,
};
use crate::shared_sql::{community_page_row_by_id, load_user_permissions, PageRow};
use crate::shell_views::{render_community_app_shell, CommunityAppShellParams};

const MSG_BAD_REQUEST: &str = "입력한 내용을 다시 확인해 주세요";

struct FormGateResult {
    db_row: DbRow,
    page: PageRow,
    schema: Vec<PropDef>,
    view: Value,
    grant_code: &'static str,
}

fn form_view_row(view: &Value) -> FormViewRow {
    FormViewRow {
        view_type: view
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        open: view.get("open").and_then(Value::as_bool).unwrap_or(true),
        audience: view
            .get("audience")
            .and_then(Value::as_str)
            .unwrap_or("read")
            .to_string(),
    }
}

fn db_err_response(err: sqlx::Error, is_html: bool) -> Response {
    tracing::error!(error = %err, "form handler query failed");
    if is_html {
        no_store_html(
            StatusCode::INTERNAL_SERVER_ERROR,
            "<h1>500</h1><p>요청을 처리하지 못했습니다</p>".to_string(),
        )
    } else {
        json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "요청을 처리하지 못했습니다",
        )
    }
}

fn form_not_found(is_html: bool) -> Response {
    if is_html {
        no_store_html(
            StatusCode::NOT_FOUND,
            "<h1>404</h1><p>찾을 수 없습니다</p>".to_string(),
        )
    } else {
        json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND)
    }
}

/// Resolves database, owning page, schema, and `form` view, and enforces `decide_form_submit`.
/// All failure modes fail identically with `404` so internal forms do not disclose database existence.
async fn finish_form_gate(
    db_row: DbRow,
    page: crate::shared_sql::PageRow,
    user: &UserRow,
    perms: &[PermissionSpec],
    view_id: &str,
    is_html: bool,
) -> Result<FormGateResult, Response> {
    let schema = community_db_schema_of(Some(&db_row.schema));
    let view = community_db_views_of(Some(&db_row.views), &schema)
        .into_iter()
        .find(|candidate| {
            candidate.get("id").and_then(Value::as_str) == Some(view_id)
                && candidate.get("type").and_then(Value::as_str) == Some("form")
        })
        .ok_or_else(|| form_not_found(is_html))?;

    let auth_u = to_auth_user_from_row(user);
    let auth_p = to_auth_page_row(&page);
    let fv = form_view_row(&view);
    let (ok, grant_code) = decide_form_submit(&auth_u, &auth_p, &fv, perms);
    if !ok {
        return Err(form_not_found(is_html));
    }

    Ok(FormGateResult {
        db_row,
        page,
        schema,
        view,
        grant_code,
    })
}

async fn form_gate_with_executor<'e, E>(
    ex: E,
    user: &UserRow,
    perms: &[PermissionSpec],
    db_id_str: &str,
    view_id: &str,
    is_html: bool,
) -> Result<FormGateResult, Response>
where
    E: Executor<'e, Database = Postgres> + Copy,
{
    let Some(db_uuid) = parse_uuid_str(db_id_str) else {
        return Err(form_not_found(is_html));
    };
    if !is_view_id(view_id) {
        return Err(form_not_found(is_html));
    }

    let db_row = community_db_row(ex, db_uuid)
        .await
        .map_err(|e| db_err_response(e, is_html))?
        .ok_or_else(|| form_not_found(is_html))?;

    let page = community_page_row_by_id(ex, db_row.page_id, user, false, false, false)
        .await
        .map_err(|e| db_err_response(e, is_html))?
        .ok_or_else(|| form_not_found(is_html))?;

    finish_form_gate(db_row, page, user, perms, view_id, is_html).await
}

async fn form_gate_conn(
    conn: &mut sqlx::PgConnection,
    user: &UserRow,
    perms: &[PermissionSpec],
    db_id_str: &str,
    view_id: &str,
    is_html: bool,
) -> Result<FormGateResult, Response> {
    let Some(db_uuid) = parse_uuid_str(db_id_str) else {
        return Err(form_not_found(is_html));
    };
    if !is_view_id(view_id) {
        return Err(form_not_found(is_html));
    }

    let db_row = community_db_row(&mut *conn, db_uuid)
        .await
        .map_err(|e| db_err_response(e, is_html))?
        .ok_or_else(|| form_not_found(is_html))?;

    let page = community_page_row_by_id(&mut *conn, db_row.page_id, user, false, false, false)
        .await
        .map_err(|e| db_err_response(e, is_html))?
        .ok_or_else(|| form_not_found(is_html))?;

    finish_form_gate(db_row, page, user, perms, view_id, is_html).await
}

fn validate_form_submit_body(body_bytes: &[u8]) -> Result<Value, Response> {
    let parsed: Value = serde_json::from_slice(body_bytes).map_err(|_| bad_req(MSG_BAD_REQUEST))?;
    let Some(obj) = parsed.as_object() else {
        return Err(bad_req(MSG_BAD_REQUEST));
    };
    if obj.len() != 1 {
        return Err(bad_req(MSG_BAD_REQUEST));
    }
    let Some(values) = obj.get("values") else {
        return Err(bad_req(MSG_BAD_REQUEST));
    };
    if !values.is_object() {
        return Err(bad_req(MSG_BAD_REQUEST));
    }
    Ok(values.clone())
}

// ─── GET /community/f/{id}/{view} ───────────────────────────────────────────

/// Renders the authenticated form submission HTML shell (`forms.js`).
/// Mirrors `src/community/handlers/form_view.php`.
pub async fn form_view(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, view_id)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /f/{id}/{view}",
        true,
        false,
        Some("community"),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e, true),
    };
    let gate = match form_gate_with_executor(pool, &sess.user, &perms, &id_str, &view_id, true)
        .await
    {
        Ok(g) => g,
        Err(resp) => return resp,
    };

    let page_title = gate
        .view
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("응답 폼");
    let title_esc = escape_html(page_title);
    let db_esc = escape_html(&gate.db_row.public_id.to_string());
    let view_esc = escape_html(&view_id);

    let body_html = format!(
        r#"<header class="page-head"><div class="page-head__text"><h1 class="page-head__title">{title_esc}</h1></div></header>
<section class="panel"><form id="community-response-form" class="form" data-database="{db_esc}" data-view="{view_esc}">
<p id="response-intro" class="muted"></p><p id="response-privacy" class="muted"></p>
<div id="response-questions"></div><p id="response-status" class="msg" role="status" aria-live="polite"></p>
<button id="response-submit" class="btn btn--primary" type="submit">응답 보내기</button>
</form></section>"#
    );

    let html = render_community_app_shell(
        &state,
        &headers,
        &sess,
        CommunityAppShellParams {
            module: ShellModule::Community,
            cafe_area: false,
            title: page_title,
            active_nav: "community",
            page_key: "community-form",
            help_key: Some("community-form"),
            msg_top: false,
            page_kind: None,
            body_html: &body_html,
            extra_defer_scripts: &["community/forms.js"],
            page_css: &["community/community.css"],
        },
    )
    .await;

    no_store_html(StatusCode::OK, html)
}

// ─── GET /community/api/forms/{id}/{view} ───────────────────────────────────

/// Returns the public definition (questions, intro, anonymity) for an open form view.
/// Mirrors `src/community/handlers/form_get.php`.
pub async fn form_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, view_id)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/forms/{id}/{view}",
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
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e, false),
    };
    let gate = match form_gate_with_executor(pool, &sess.user, &perms, &id_str, &view_id, false)
        .await
    {
        Ok(g) => g,
        Err(resp) => return resp,
    };

    let form_def = community_form_public_definition(&gate.view, &gate.schema);
    (StatusCode::OK, Json(json!({ "form": form_def }))).into_response()
}

// ─── POST /community/api/forms/{id}/{view}/submit ───────────────────────────

/// Validates and stores a form submission as a private database row.
/// Mirrors `src/community/handlers/form_submit.php`.
pub async fn form_submit(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((id_str, view_id)): AxumPath<(String, String)>,
    body_bytes: Bytes,
) -> Response {
    let sess = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "POST /api/forms/{id}/{view}/submit",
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
    let perms = match load_user_permissions(pool, &sess.user.role).await {
        Ok(p) => p,
        Err(e) => return db_err_response(e, false),
    };
    let pre_gate =
        match form_gate_with_executor(pool, &sess.user, &perms, &id_str, &view_id, false).await {
            Ok(g) => g,
            Err(resp) => return resp,
        };

    let raw_values = match validate_form_submit_body(&body_bytes) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(e) => return db_err_response(e, false),
    };

    if let Err(e) = sqlx::query("SELECT id FROM community.databases WHERE id = $1 FOR UPDATE")
        .bind(pre_gate.db_row.id)
        .fetch_optional(&mut *tx)
        .await
    {
        let _ = tx.rollback().await;
        return db_err_response(e, false);
    }

    let gate =
        match form_gate_conn(&mut *tx, &sess.user, &perms, &id_str, &view_id, false).await
        {
            Ok(g) => g,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };

    let (clean_title, clean_props) = match community_form_values(&gate.view, &gate.schema, &raw_values) {
        Ok(v) => v,
        Err(reason) => {
            let _ = tx.rollback().await;
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "답변의 형식을 확인해 주세요",
                    "reason": reason,
                })),
            )
                .into_response();
        }
    };

    let outcome = match community_form_create_response(
        &mut tx,
        &gate.db_row,
        &gate.page,
        &gate.view,
        &clean_title,
        &clean_props,
        Some(&sess.user),
    )
    .await
    {
        Ok(o) => o,
        Err(FormSubmitError::RateLimit) => {
            let _ = tx.rollback().await;
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({
                    "error": "응답 한도를 넘었습니다. 잠시 뒤 다시 시도하세요",
                    "reason": "form_rate_limit",
                })),
            )
                .into_response();
        }
        Err(FormSubmitError::TooManyRows) => {
            let _ = tx.rollback().await;
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "데이터베이스의 행 한도를 넘었습니다",
                    "reason": "too_many_rows",
                })),
            )
                .into_response();
        }
        Err(FormSubmitError::Db(e)) => {
            let _ = tx.rollback().await;
            return db_err_response(e, false);
        }
    };

    if let Err(e) = tx.commit().await {
        return db_err_response(e, false);
    }

    let target_title = community_target_title(&clean_title);
    let create_det = json!({
        "page_title": target_title,
        "space_id": gate.page.space_id,
        "visibility": "private",
        "block_count": outcome.block_count,
        "granted_by": gate.grant_code,
    });
    audit_community(
        &state,
        &ctx,
        Some(&sess.user),
        "page.create",
        Some("page"),
        Some(outcome.page_id),
        Some(&target_title),
        "allow",
        Some(gate.grant_code),
        Some(&create_det),
        "폼 응답 페이지 생성",
    )
    .await;

    if outcome.self_shared {
        let share_det = json!({
            "page_title": target_title,
            "user_name": sess.user.username,
            "permission": "view",
            "granted_by": gate.grant_code,
        });
        audit_community(
            &state,
            &ctx,
            Some(&sess.user),
            "page.share",
            Some("page"),
            Some(outcome.page_id),
            Some(&target_title),
            "allow",
            Some(gate.grant_code),
            Some(&share_det),
            "폼 응답 작성자 읽기 공유",
        )
        .await;
    }

    (StatusCode::CREATED, Json(outcome.response_json)).into_response()
}

// ─── Unit Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_form_submit_body_accepts_only_values_object() {
        assert!(validate_form_submit_body(r#"{"values":{"title":"안녕"}}"#.as_bytes()).is_ok());
        assert!(validate_form_submit_body(br#"{"values":{}}"#).is_ok());
        assert!(validate_form_submit_body(br#"{"values":[],"extra":1}"#).is_err());
        assert!(validate_form_submit_body(br#"{"values":"abc"}"#).is_err());
        assert!(validate_form_submit_body(br#"{"other":{}}"#).is_err());
        assert!(validate_form_submit_body(br#"{"values":{},"x":1}"#).is_err());
        assert!(validate_form_submit_body(br#"[1,2]"#).is_err());
        assert!(validate_form_submit_body(br#"{"#).is_err());
    }

    #[test]
    fn form_view_row_defaults_match_php_clean_view() {
        let v = json!({ "type": "form" });
        let fv = form_view_row(&v);
        assert_eq!(fv.view_type, "form");
        assert!(fv.open);
        assert_eq!(fv.audience, "read");

        let closed = json!({ "type": "form", "open": false, "audience": "internal" });
        let fv2 = form_view_row(&closed);
        assert!(!fv2.open);
        assert_eq!(fv2.audience, "internal");
    }
}
