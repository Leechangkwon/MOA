//! 경영통계(FP&A) 화면과 API. 관리자·팀장만 열 수 있다.
//!
//! - `GET /fpa/`              화면(모아 공통 셸 + fpa.js)
//! - `GET /fpa/api/summary`   사업장별 손익·자금·퍼널 집계(JSON, 캐시 안 함)
//! - `POST /fpa/api/refresh`  자료 폴더를 다시 읽어 최신 집계를 돌려줌(CSRF 필요)
//! - `GET /fpa/api/bundle/{site}` 6개월 추정손익 계산용 정제 배포본(급여 개인정보 제거, 합계만)
//!
//! 권한은 화면 숨김이 아니라 여기서 서버가 다시 검사한다. 급여대장의 개인 정보는
//! `fpa` 모듈이 읽는 즉시 버리므로 이 API 응답에도 들어가지 않는다.

use axum::extract::{Extension, Path, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use moa_core::authz::can_view_fpa;
use moa_db::audit::AuditInput;
use moa_db::auth::SessionUser;
use moa_web::html::escape_html;
use moa_web::shell::{render_module_shell, ModuleShellExtra, ShellModule, ShellOptions};
use serde_json::json;

use crate::fpa;
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_gated_api_session, resolve_session_with_ip, sidebar_collapsed_from_headers,
    RequestContext,
};
use crate::router::{no_store_html, to_page_user, AppState};

fn json_error(status: StatusCode, msg: &'static str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

async fn audit_fpa(
    state: &AppState,
    ctx: &RequestContext,
    sess: &SessionUser,
    action: &str,
    result: &str,
    reason: Option<&str>,
    summary: &str,
) {
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(sess.user.id),
                actor_name: Some(&sess.user.username),
                actor_role: Some(&sess.user.role),
                action,
                target_type: Some("system"),
                target_id: None,
                target_name: Some("fpa"),
                access_level: None,
                result,
                reason,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: None,
                summary,
            },
            &state.config.audit_log_file,
        )
        .await;
}

pub fn render_app_body(role: &str, csrf: &str) -> String {
    format!(
        r##"<header class="page-head"><div class="page-head__text"><h1 class="page-head__title">경영통계</h1>
<p class="page-head__sub">사업장별 손익 · 자금 · 퍼널과 목표 달성률을 한곳에서 봅니다. 숫자는 수집된 엑셀 값을 그대로 읽은 것입니다.</p></div></header>
<section id="fpa-app" class="fpa" data-api-base="/fpa/api" data-user-role="{role}" data-csrf="{csrf}" aria-live="polite">
<p class="help">경영통계를 불러오는 중입니다…</p>
</section>"##,
        role = escape_html(role),
        csrf = escape_html(csrf),
    )
}

pub fn render_denied_body() -> &'static str {
    r##"<header class="page-head"><div class="page-head__text"><h1 class="page-head__title">경영통계</h1>
<p class="page-head__sub">관리자와 팀장만 열 수 있는 화면입니다.</p></div></header>
<section class="card card--pad"><h2>열람 권한이 없습니다</h2>
<p>사업장 손익·자금 같은 경영 숫자는 관리자와 팀장에게만 보입니다. 필요하다면 관리자에게 역할 변경을 요청해 주세요.</p>
<p><a class="btn btn--quiet" href="/">모아 홈으로</a></p></section>"##
}

fn render_page(
    state: &AppState,
    headers: &HeaderMap,
    sess: &SessionUser,
    status: StatusCode,
    body: &str,
    with_script: bool,
) -> Response {
    let prefs = parse_design_prefs(headers, sess.user.high_contrast);
    let opts = ShellOptions {
        title: "경영통계",
        active_nav: "fpa-overview",
        page_key: "fpa",
        msg_top: false,
        help_key: Some("fpa"),
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: sidebar_collapsed_from_headers(headers),
    };
    let scripts: &[&str] = if with_script {
        &["fpa-calc.js", "fpa-sim.js", "fpa.js"]
    } else {
        &[]
    };
    let extra = ModuleShellExtra {
        module: ShellModule::Fpa,
        cafe_area: false,
        palette_ver: None,
        page_css: &["fpa.css"],
        extra_defer_scripts: scripts,
        page_kind: None,
        sidebar_projects: &[],
        sidebar_projects_more: false,
    };
    no_store_html(
        status,
        render_module_shell(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            &extra,
            body,
        ),
    )
}

pub async fn fpa_root_redirect() -> Response {
    redirect_found("/fpa/")
}

pub async fn fpa_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=fpa");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /fpa/", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /fpa/", true, Some("/fpa/")).await
    {
        return blocked;
    }
    if !can_view_fpa(&sess.user.role) {
        audit_fpa(
            &state,
            &ctx,
            &sess,
            "authz.route",
            "deny",
            Some("role_not_permitted"),
            "경영통계 화면 열람 거부",
        )
        .await;
        return render_page(
            &state,
            &headers,
            &sess,
            StatusCode::FORBIDDEN,
            render_denied_body(),
            false,
        );
    }
    let csrf = moa_core::security::csrf_token(&sess.session_id, &state.config.app_secret);
    render_page(
        &state,
        &headers,
        &sess,
        StatusCode::OK,
        &render_app_body(&sess.user.role, &csrf),
        true,
    )
}

async fn api_gate(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route: &str,
    check_csrf: bool,
) -> Result<SessionUser, Response> {
    let sess = require_gated_api_session(state, ctx, headers, route, check_csrf).await?;
    if !can_view_fpa(&sess.user.role) {
        audit_fpa(
            state,
            ctx,
            &sess,
            "authz.route",
            "deny",
            Some("role_not_permitted"),
            "경영통계 API 열람 거부",
        )
        .await;
        return Err(json_error(StatusCode::FORBIDDEN, "권한이 없습니다"));
    }
    Ok(sess)
}

async fn snapshot_response(
    state: &AppState,
    ctx: &RequestContext,
    sess: &SessionUser,
    action: &str,
    summary: &str,
) -> Response {
    let dir = state.config.fpa_data_dir.clone();
    let Ok(snapshot) =
        tokio::task::spawn_blocking(move || fpa::load_executive_snapshot(dir.as_deref())).await
    else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    if snapshot.data_mode == "live" {
        audit_fpa(state, ctx, sess, action, "allow", None, summary).await;
    }
    let mut res = Json(snapshot).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn get_fpa_summary(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match api_gate(&state, &ctx, &headers, "GET /fpa/api/summary", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    snapshot_response(&state, &ctx, &sess, "fpa.view", "경영통계 열람").await
}

pub async fn post_fpa_refresh(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match api_gate(&state, &ctx, &headers, "POST /fpa/api/refresh", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    snapshot_response(&state, &ctx, &sess, "fpa.refresh", "경영통계 자료 새로 읽기").await
}

pub async fn get_fpa_bundle(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(site): Path<String>,
    headers: HeaderMap,
) -> Response {
    let sess = match api_gate(&state, &ctx, &headers, "GET /fpa/api/bundle", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let dir = state.config.fpa_data_dir.clone();
    let site_for_load = site.clone();
    let Ok(loaded) = tokio::task::spawn_blocking(move || {
        fpa::load_sanitized_bundle(dir.as_deref(), &site_for_load)
    })
    .await
    else {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    };
    let Some(bundle) = loaded else {
        return json_error(StatusCode::NOT_FOUND, "사업장을 찾을 수 없습니다");
    };
    if bundle.get("data_mode").and_then(|v| v.as_str()) == Some("live") {
        audit_fpa(&state, &ctx, &sess, "fpa.bundle", "allow", None, "6개월 추정손익 자료 열람").await;
    }
    let mut res = Json(bundle).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_body_has_mount_point_and_escapes_values() {
        let html = render_app_body("Admin\"><script>", "tok\"en");
        assert!(html.contains(r#"id="fpa-app""#));
        assert!(html.contains(r#"data-api-base="/fpa/api""#));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&quot;"));
        assert!(!html.contains("<script"), "no inline script allowed under CSP");
        assert!(!html.contains(" style="), "no inline style allowed under CSP");
    }

    #[test]
    fn denied_body_explains_who_can_open_the_page() {
        let html = render_denied_body();
        assert!(html.contains("관리자와 팀장"));
        assert!(!html.contains("id=\"fpa-app\""));
    }
}
