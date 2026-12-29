#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Redirect, Response};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::Utc;
use moa_core::atlas_collector::{compute_content_sha256, pseudonymize_speaker, scrub_inline_phi};
use moa_core::atlas_crypto::{decrypt_connector_secret, encrypt_connector_secret};
use moa_core::atlas_profiler::{classify_topics, extract_period_months, period_bounds};
use moa_core::atlas_rag::gemini_synthesize_dashboard_json;
use moa_core::authz::can_admin;
use moa_core::mhub::{
    build_mhub_http_client, epoch_to_kst_iso, extract_links_from_text, has_outbound_phi,
    is_allowed_iris_webhook_peer, mask_telegram_token, mock_pdf_bytes, mock_png_bytes,
    normalize_epoch_seconds, parse_kakao_attachments, parse_telegram_update, validate_iris_url,
    validate_kakao_cdn_url, validate_telegram_token, LiveIrisClient, TelegramBotClient,
    MAX_MEDIA_BYTES,
};
use moa_core::mhub_briefing::{
    analyze_message_for_copilot, apply_briefing_gemini_overlay,
    build_executive_briefing_deterministic, build_gemini_briefing_prompt_context,
    is_self_chat_room, BriefingMessageInput, BriefingRoomInput, GroundableAsset,
};
use moa_core::security::csrf_token;
use moa_core::sensitive::scan_text_sensitive;
use moa_core::RequestContext;
use moa_db::atlas::{AtlasViewer, UpsertAtlasAssetInput, UpsertAtlasBlockInput};
use moa_db::mhub::{InsertMhubMessageInput, UpsertMhubRoomInput};
use moa_web::shell::{render_module_shell, ModuleShellExtra, ShellModule, ShellOptions};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::atlas_handlers::{
    diagnose_atlas_gemini_status, is_valid_dept_code, refresh_company_workboard_internal,
    write_atlas_audit,
};
use crate::middleware::{
    check_consent_gate, check_forced_gate, parse_design_prefs, redirect_found,
    require_gated_api_session, resolve_session_with_ip, sidebar_collapsed_from_headers,
};
use crate::router::{no_store_html, to_page_user, AppState};

const MHUB_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; media-src 'self'; font-src 'self' data:; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn json_err(status: StatusCode, msg: &str) -> Response {
    let mut res = (status, Json(json!({ "error": msg }))).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn no_store_json<T: Serialize>(status: StatusCode, body: T) -> Response {
    let mut res = (status, Json(body)).into_response();
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn mhub_media_dir(state: &AppState) -> PathBuf {
    state.config.storage_dir.join("mhub_media")
}

fn safe_media_filename(raw: &str) -> Option<String> {
    let base = raw.trim();
    if base.is_empty()
        || base.len() > 160
        || base.contains('/')
        || base.contains('\\')
        || base.contains("..")
        || base.contains('\0')
    {
        return None;
    }
    Some(base.to_string())
}

fn sanitize_ascii_filename(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        "attachment.bin".to_string()
    } else {
        s
    }
}

pub async fn hub_root_redirect() -> Response {
    Redirect::permanent("/hub/").into_response()
}

pub async fn hub_index_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await
    else {
        return redirect_found("/tbox/login?to=/hub/");
    };
    if let Some(blocked) =
        check_forced_gate(&state, &ctx, &sess, "GET /hub/", true, false).await
    {
        return blocked;
    }
    if let Some(blocked) =
        check_consent_gate(&state, &ctx, &sess, "GET /hub/", true, Some("/hub/")).await
    {
        return blocked;
    }
    if !can_admin(&sess.user.role) || sess.acting {
        return no_store_html(
            StatusCode::FORBIDDEN,
            "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\"><title>접근 제한</title></head><body><main><h1>관리자 전용 통합 메신저</h1><p>외부 메신저 허브(카카오톡 Iris · 텔레그램)는 개인·임원 계정이 연동되어 관리자만 접근할 수 있습니다.</p><p><a href=\"/\">모아 홈으로 돌아가기</a></p></main></body></html>".to_string(),
        );
    }

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let csrf = csrf_token(&sess.session_id, &state.config.app_secret);
    let opts = ShellOptions {
        title: "통합 메신저",
        active_nav: "hub",
        page_key: "hub",
        msg_top: false,
        help_key: Some("hub"),
        alerts_pwa: false,
        acting: false,
        real_role: &sess.real_role,
        acting_team_name: None,
        sidebar_collapsed: false,
    };
    let body = format!(
        r##"<section id="mhub-app" class="mhub-app" data-csrf="{csrf}" aria-label="통합 메신저 허브">
  <div class="mhub-state-box">통합 메신저 허브를 불러오는 중입니다…</div>
</section>"##
    );
    let html = render_module_shell(
        &state.config.public_assets_dir,
        &state.config.repo_root,
        &prefs,
        &to_page_user(&sess.user),
        &opts,
        &ModuleShellExtra {
            module: ShellModule::Hub,
            cafe_area: false,
            palette_ver: None,
            page_css: &["mhub.css"],
            extra_defer_scripts: &["mhub.js"],
            page_kind: None,
            sidebar_projects: &[],
            sidebar_projects_more: false,
        },
        &body,
    );
    let _ = sidebar_collapsed_from_headers(&headers);
    let mut res = no_store_html(StatusCode::OK, html);
    res.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(MHUB_CSP),
    );
    res
}

async fn require_hub_admin(
    state: &AppState,
    ctx: &RequestContext,
    headers: &HeaderMap,
    route_label: &str,
    check_csrf: bool,
) -> Result<moa_db::auth::SessionUser, Response> {
    let sess = require_gated_api_session(state, ctx, headers, route_label, check_csrf).await?;
    if !can_admin(&sess.user.role) || sess.acting {
        return Err(json_err(
            StatusCode::FORBIDDEN,
            "통합 메신저 허브는 관리자 본인만 사용할 수 있습니다",
        ));
    }
    Ok(sess)
}

async fn resolve_telegram_client(state: &AppState) -> Option<(TelegramBotClient, i64)> {
    let plat = state.db.get_mhub_platform("telegram").await.ok().flatten()?;
    if plat.mode != "live" {
        return None;
    }
    let ct = plat.encrypted_secret.as_deref()?;
    let nn = plat.secret_nonce.as_deref()?;
    let raw = decrypt_connector_secret(&state.config.app_secret, "mhub:telegram", ct, nn).ok()?;
    let tok = String::from_utf8_lossy(&raw).trim().to_string();
    let client = TelegramBotClient::new(&tok).ok()?;
    Some((client, plat.last_offset))
}

async fn poll_telegram_live_once(state: &AppState) -> usize {
    let Some((client, offset)) = resolve_telegram_client(state).await else {
        return 0;
    };
    let Ok((updates, next_offset)) = client.get_updates(offset, 40).await else {
        return 0;
    };
    let mut ingested = 0usize;
    for upd in &updates {
        if let Some(p) = parse_telegram_update(upd) {
            if !p.external_msg_id.is_empty()
                && state
                    .db
                    .mhub_message_exists_by_log_id(&p.room_id, &p.external_msg_id)
                    .await
                    .unwrap_or(false)
            {
                continue;
            }
            let preview: String = p.body.replace('\n', " ").chars().take(120).collect();
            let _ = state
                .db
                .upsert_mhub_room(&UpsertMhubRoomInput {
                    room_id: &p.room_id,
                    room_name: &p.room_name,
                    source: "live",
                    platform: "telegram",
                    room_kind: &p.room_kind,
                    member_count: 0,
                    last_preview: &preview,
                    last_ts: p.msg_ts,
                    unread_count: None,
                    inc_unread: 1,
                    init_favorite: None,
                    preserve_name: true,
                })
                .await;
            let atts_val = Value::Array(p.attachments.clone());
            if state
                .db
                .insert_mhub_message(&InsertMhubMessageInput {
                    room_id: &p.room_id,
                    room_name: &p.room_name,
                    platform: "telegram",
                    direction: "inbound",
                    sender: &p.sender,
                    msg_type: &p.msg_type,
                    body: &p.body,
                    attachments_json: &atts_val,
                    raw_json: upd,
                    msg_ts: p.msg_ts,
                    kakao_log_id: &p.external_msg_id,
                })
                .await
                .is_ok()
            {
                ingested += 1;
            }
        }
    }
    if next_offset > offset {
        let _ = state
            .db
            .update_mhub_platform_offset("telegram", next_offset)
            .await;
    }
    ingested
}

async fn ensure_live_room_history(state: &AppState, room_id: &str, force: bool) {
    let Some(room) = state.db.get_mhub_room(room_id).await.ok().flatten() else {
        return;
    };
    if room.platform != "kakao" {
        return;
    }
    let Some(plat) = state.db.get_mhub_platform("kakao").await.ok().flatten() else {
        return;
    };
    if plat.mode != "live" {
        return;
    }
    let existing_cnt = state
        .db
        .count_mhub_room_messages(room_id)
        .await
        .unwrap_or(0);
    if !force && existing_cnt >= 5 {
        return;
    }
    let Ok(client) = LiveIrisClient::new(&plat.endpoint_url) else {
        return;
    };
    let Ok(items) = client.fetch_room_messages(room_id, 30).await else {
        return;
    };
    for item in items {
        if !item.kakao_log_id.is_empty()
            && state
                .db
                .mhub_message_exists_by_log_id(room_id, &item.kakao_log_id)
                .await
                .unwrap_or(false)
        {
            continue;
        }
        let atts_val = Value::Array(item.attachments);
        let raw_val = json!({ "iris_history": true });
        let _ = state
            .db
            .insert_mhub_message(&InsertMhubMessageInput {
                room_id,
                room_name: &room.room_name,
                platform: "kakao",
                direction: &item.direction,
                sender: &item.sender,
                msg_type: &item.msg_type,
                body: &item.body,
                attachments_json: &atts_val,
                raw_json: &raw_val,
                msg_ts: item.msg_ts,
                kakao_log_id: &item.kakao_log_id,
            })
            .await;
    }
}

async fn sync_live_iris_rooms_internal(state: &AppState) -> Result<usize, String> {
    let plat = state
        .db
        .get_mhub_platform("kakao")
        .await
        .ok()
        .flatten()
        .ok_or_else(|| "카카오톡 플랫폼 설정이 없습니다".to_string())?;
    if plat.mode != "live" {
        return Ok(0);
    }
    let client = LiveIrisClient::new(&plat.endpoint_url)?;
    let synced = client.query_rooms(150).await?;
    let count = synced.len();
    for r in &synced {
        let existing = state.db.get_mhub_room(&r.room_id).await.ok().flatten();
        let init_fav = if existing.is_none() && r.kakao_favorite {
            Some(true)
        } else {
            None
        };
        let _ = state
            .db
            .upsert_mhub_room(&UpsertMhubRoomInput {
                room_id: &r.room_id,
                room_name: &r.room_name,
                source: "live",
                platform: "kakao",
                room_kind: &r.room_kind,
                member_count: r.member_count,
                last_preview: &r.last_preview,
                last_ts: r.last_ts,
                unread_count: Some(r.kakao_unread),
                inc_unread: 0,
                init_favorite: init_fav,
                preserve_name: false,
            })
            .await;
    }
    let status_msg = format!("Live Iris 연결됨 (실제 채팅방 {count}개 동기화)");
    let _ = state.db.update_mhub_platform_status("kakao", &status_msg).await;
    let _ = state
        .db
        .log_mhub_packet(
            "QUERY_ROOMS",
            "POST",
            &format!("{}/query", client.base_url()),
            200,
            &json!({ "rows_synced": count }),
        )
        .await;
    Ok(count)
}

async fn seed_mock_rooms_if_empty(state: &AppState) {
    let rooms = state.db.list_mhub_rooms(5).await.unwrap_or_default();
    if !rooms.is_empty() {
        return;
    }
    let now_ts = Utc::now().timestamp();
    let _ = state
        .db
        .upsert_mhub_room(&UpsertMhubRoomInput {
            room_id: "sim_kakao_hq",
            room_name: "전략기획 · 경영 협업방 (시뮬레이터)",
            source: "mock",
            platform: "kakao",
            room_kind: "group",
            member_count: 5,
            last_preview: "시뮬레이터 테스트 방입니다. 우측 패널에서 수신 테스트를 실행할 수 있습니다.",
            last_ts: now_ts,
            unread_count: Some(1),
            inc_unread: 0,
            init_favorite: Some(true),
            preserve_name: false,
        })
        .await;
    let empty_arr = json!([]);
    let raw_mock = json!({ "seed": true });
    let _ = state
        .db
        .insert_mhub_message(&InsertMhubMessageInput {
            room_id: "sim_kakao_hq",
            room_name: "전략기획 · 경영 협업방 (시뮬레이터)",
            platform: "kakao",
            direction: "inbound",
            sender: "MOA 안내",
            msg_type: "text",
            body: "통합 메신저 허브가 준비되었습니다. 좌측 '동기화' 버튼으로 Redroid Iris 실제 방을 불러오거나 시뮬레이터로 테스트하세요.",
            attachments_json: &empty_arr,
            raw_json: &raw_mock,
            msg_ts: now_ts,
            kakao_log_id: "seed_kakao_1",
        })
        .await;
    let _ = state
        .db
        .upsert_mhub_room(&UpsertMhubRoomInput {
            room_id: "sim_tg_ops",
            room_name: "텔레그램 아카이브 봇 (시뮬레이터)",
            source: "mock",
            platform: "telegram",
            room_kind: "direct",
            member_count: 2,
            last_preview: "텔레그램 봇 토큰을 연결 설정에 입력하면 Live 수신이 시작됩니다.",
            last_ts: now_ts - 60,
            unread_count: Some(0),
            inc_unread: 0,
            init_favorite: Some(false),
            preserve_name: false,
        })
        .await;
}

/// Inbound Iris webhook — strictly restricted to loopback or local Docker bridge peer IPs!
pub async fn post_iris_webhook(
    State(state): State<AppState>,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    // Reject any externally proxied request (Cloudflare / X-Forwarded-For) or non-local peer
    if headers.contains_key("cf-connecting-ip")
        || headers.contains_key("x-forwarded-for")
        || !is_allowed_iris_webhook_peer(peer_addr.ip())
    {
        return json_err(
            StatusCode::FORBIDDEN,
            "Iris 웹훅은 로컬 루프백 또는 내부 도커 브리지에서만 수신할 수 있습니다",
        );
    }

    let j = payload.get("json").cloned().unwrap_or_else(|| json!({}));
    let room_id = j
        .get("chat_id")
        .or_else(|| payload.get("room_id"))
        .map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if room_id.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "chat_id가 누락되었습니다");
    }
    let room_name = payload
        .get("room")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("카톡방 {room_id}"));
    let sender = payload
        .get("sender")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("참여자")
        .to_string();
    let raw_msg = payload
        .get("msg")
        .or_else(|| j.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mt = j
        .get("type")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => "1".to_string(),
        })
        .unwrap_or_else(|| "1".to_string());
    let log_id = j
        .get("_id")
        .map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();

    if !log_id.is_empty()
        && state
            .db
            .mhub_message_exists_by_log_id(&room_id, &log_id)
            .await
            .unwrap_or(false)
    {
        return no_store_json(StatusCode::OK, json!({ "ok": true, "dedup": true }));
    }

    let (norm_type, body, atts) = parse_kakao_attachments(&mt, j.get("attachment"), raw_msg);
    let msg_ts = {
        let parsed = normalize_epoch_seconds(j.get("created_at"));
        if parsed > 0 {
            parsed
        } else {
            Utc::now().timestamp()
        }
    };
    let preview: String = body.replace('\n', " ").chars().take(120).collect();

    let _ = state
        .db
        .upsert_mhub_room(&UpsertMhubRoomInput {
            room_id: &room_id,
            room_name: &room_name,
            source: "live",
            platform: "kakao",
            room_kind: "group",
            member_count: 0,
            last_preview: &preview,
            last_ts: msg_ts,
            unread_count: None,
            inc_unread: 1,
            init_favorite: None,
            preserve_name: true,
        })
        .await;

    let atts_val = Value::Array(atts);
    let saved = state
        .db
        .insert_mhub_message(&InsertMhubMessageInput {
            room_id: &room_id,
            room_name: &room_name,
            platform: "kakao",
            direction: "inbound",
            sender: &sender,
            msg_type: &norm_type,
            body: &body,
            attachments_json: &atts_val,
            raw_json: &payload,
            msg_ts,
            kakao_log_id: &log_id,
        })
        .await;

    let _ = state
        .db
        .log_mhub_packet(
            "INBOUND_WEBHOOK",
            "POST",
            "/api/webhooks/iris",
            200,
            &json!({ "room_id": room_id, "sender": sender, "type": norm_type }),
        )
        .await;

    match saved {
        Ok(m) => no_store_json(StatusCode::OK, json!({ "ok": true, "message_id": m.id })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "웹훅 메시지 저장 실패"),
    }
}

pub async fn get_hub_bootstrap(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "GET /hub/api/bootstrap", false).await
    {
        return res;
    }

    let _ = poll_telegram_live_once(&state).await;

    let mut rooms = state.db.list_mhub_rooms(200).await.unwrap_or_default();
    let mut iris_live_ok = false;

    if let Ok(Some(kakao_p)) = state.db.get_mhub_platform("kakao").await {
        if kakao_p.mode == "live" {
            if let Ok(client) = LiveIrisClient::new(&kakao_p.endpoint_url) {
                if client.get_config().await.is_ok() {
                    iris_live_ok = true;
                    if rooms.iter().all(|r| r.source != "live") {
                        let _ = sync_live_iris_rooms_internal(&state).await;
                        rooms = state.db.list_mhub_rooms(200).await.unwrap_or_default();
                    }
                }
            }
        }
    }

    if rooms.is_empty() {
        seed_mock_rooms_if_empty(&state).await;
        rooms = state.db.list_mhub_rooms(200).await.unwrap_or_default();
    }

    let active_room_id = q
        .get("room_id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| rooms.first().map(|r| r.room_id.clone()))
        .unwrap_or_default();

    if !active_room_id.is_empty() {
        ensure_live_room_history(&state, &active_room_id, false).await;
        let _ = state.db.clear_mhub_room_unread(&active_room_id).await;
        rooms = state.db.list_mhub_rooms(200).await.unwrap_or_default();
    }

    let messages = if active_room_id.is_empty() {
        Vec::new()
    } else {
        state
            .db
            .list_mhub_messages(&active_room_id, 0, 120)
            .await
            .unwrap_or_default()
    };

    let platforms: Vec<_> = state
        .db
        .list_mhub_platforms()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_public())
        .collect();
    let packets = state.db.list_mhub_packets(25).await.unwrap_or_default();
    let departments = state
        .db
        .list_collector_departments()
        .await
        .unwrap_or_default();
    let briefing_meta = compute_briefing_live_meta(&state).await;

    no_store_json(
        StatusCode::OK,
        json!({
            "platforms": platforms,
            "rooms": rooms,
            "active_room_id": active_room_id,
            "messages": messages,
            "packets": packets,
            "iris_live_ok": iris_live_ok,
            "departments": departments,
            "briefing_meta": briefing_meta,
        }),
    )
}

pub async fn get_hub_poll(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(res) = require_hub_admin(&state, &ctx, &headers, "GET /hub/api/poll", false).await {
        return res;
    }

    let _ = poll_telegram_live_once(&state).await;

    let room_id = q.get("room_id").map(|s| s.trim()).unwrap_or("");
    let after_id = q
        .get("after_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let sec_room_id = q.get("secondary_room_id").map(|s| s.trim()).unwrap_or("");
    let sec_after_id = q
        .get("secondary_after_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);

    if !room_id.is_empty() {
        let _ = state.db.clear_mhub_room_unread(room_id).await;
    }
    if !sec_room_id.is_empty() {
        let _ = state.db.clear_mhub_room_unread(sec_room_id).await;
    }

    let messages = if !room_id.is_empty() {
        state
            .db
            .list_mhub_messages(room_id, after_id, 100)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let secondary_messages = if !sec_room_id.is_empty() {
        state
            .db
            .list_mhub_messages(sec_room_id, sec_after_id, 100)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let platforms: Vec<_> = state
        .db
        .list_mhub_platforms()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_public())
        .collect();
    let rooms = state.db.list_mhub_rooms(200).await.unwrap_or_default();
    let packets = state.db.list_mhub_packets(20).await.unwrap_or_default();
    let briefing_meta = compute_briefing_live_meta(&state).await;

    no_store_json(
        StatusCode::OK,
        json!({
            "platforms": platforms,
            "rooms": rooms,
            "messages": messages,
            "secondary_messages": secondary_messages,
            "packets": packets,
            "briefing_meta": briefing_meta,
        }),
    )
}

pub async fn get_hub_messages(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "GET /hub/api/messages", false).await
    {
        return res;
    }
    let room_id = q.get("room_id").map(|s| s.trim()).unwrap_or("");
    if room_id.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "room_id가 필요합니다");
    }
    let after_id = q
        .get("after_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let force_refresh = q.get("refresh").map(String::as_str) == Some("1");
    if after_id == 0 {
        ensure_live_room_history(&state, room_id, force_refresh).await;
    }
    let _ = state.db.clear_mhub_room_unread(room_id).await;
    let room = state.db.get_mhub_room(room_id).await.ok().flatten();
    let messages = state
        .db
        .list_mhub_messages(room_id, after_id, 150)
        .await
        .unwrap_or_default();
    no_store_json(
        StatusCode::OK,
        json!({ "ok": true, "room": room, "messages": messages }),
    )
}

pub async fn post_hub_rooms_sync(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_hub_admin(&state, &ctx, &headers, "POST /hub/api/rooms/sync", true).await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let tg_synced = poll_telegram_live_once(&state).await;
    let kakao_res = sync_live_iris_rooms_internal(&state).await;

    let rooms = state.db.list_mhub_rooms(200).await.unwrap_or_default();
    let platforms: Vec<_> = state
        .db
        .list_mhub_platforms()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.to_public())
        .collect();

    match kakao_res {
        Ok(synced) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "mhub.rooms.sync",
                Some("mhub"),
                None,
                Some("kakao_iris"),
                "allow",
                Some(&json!({ "kakao_synced": synced, "tg_synced": tg_synced })),
                &format!("통합 메신저 동기화 완료 (카톡 {synced}방 · 텔레그램 {tg_synced}건)"),
            )
            .await;
            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "synced": synced,
                    "tg_synced": tg_synced,
                    "rooms": rooms,
                    "platforms": platforms,
                }),
            )
        }
        Err(e) => {
            let _ = state
                .db
                .update_mhub_platform_status("kakao", &format!("Iris 동기화 실패: {e}"))
                .await;
            json_err(StatusCode::BAD_GATEWAY, &e)
        }
    }
}

#[derive(Deserialize)]
pub struct HubAttachmentUpload {
    pub name: String,
    pub mime: Option<String>,
    pub b64: String,
}

#[derive(Deserialize)]
pub struct HubSendBody {
    pub room_id: String,
    pub text: Option<String>,
    pub attachments: Option<Vec<HubAttachmentUpload>>,
}

pub async fn post_hub_send(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<HubSendBody>,
) -> Response {
    let sess = match require_hub_admin(&state, &ctx, &headers, "POST /hub/api/send", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };

    let room_id = body.room_id.trim();
    let text = body.text.as_deref().unwrap_or("").trim();
    let atts_in = body.attachments.unwrap_or_default();
    if room_id.is_empty() || (text.is_empty() && atts_in.is_empty()) {
        return json_err(StatusCode::BAD_REQUEST, "메시지 내용 또는 첨부파일이 필요합니다");
    }
    if text.chars().count() > 4000 {
        return json_err(StatusCode::BAD_REQUEST, "메시지는 4,000자 이하여야 합니다");
    }
    // Mandatory Outbound PHI Gate (ASVS L2)
    if !text.is_empty() && has_outbound_phi(text) {
        return json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "민감정보(주민등록번호·카드번호) 패턴이 감지되어 외부 발송이 차단되었습니다",
        );
    }

    let Some(room) = state.db.get_mhub_room(room_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "대화방을 찾을 수 없습니다");
    };
    let plat_row = state
        .db
        .get_mhub_platform(&room.platform)
        .await
        .ok()
        .flatten();
    let mode = plat_row
        .as_ref()
        .map(|p| p.mode.as_str())
        .unwrap_or("mock");
    let is_live = mode == "live" && room.source == "live";

    let mut stored_atts: Vec<Value> = Vec::new();
    let mut first_img_b64: Option<String> = None;

    if !atts_in.is_empty() {
        let media_dir = mhub_media_dir(&state);
        if let Err(_) = tokio::fs::create_dir_all(&media_dir).await {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "미디어 디렉터리 생성 실패");
        }
        for att in atts_in.iter().take(4) {
            if has_outbound_phi(&att.name) {
                return json_err(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "첨부파일명에 민감정보 패턴이 포함되어 차단되었습니다",
                );
            }
            let Ok(raw_bytes) = STANDARD.decode(att.b64.trim()) else {
                return json_err(StatusCode::BAD_REQUEST, "첨부파일 Base64 디코딩 실패");
            };
            if raw_bytes.len() > 15 * 1024 * 1024 {
                return json_err(StatusCode::PAYLOAD_TOO_LARGE, "첨부파일은 15MB 이하여야 합니다");
            }
            let mime = att
                .mime
                .as_deref()
                .unwrap_or("application/octet-stream")
                .split(';')
                .next()
                .unwrap_or("application/octet-stream")
                .trim()
                .to_ascii_lowercase();
            let kind = if matches!(
                mime.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ) {
                if first_img_b64.is_none() {
                    first_img_b64 = Some(att.b64.trim().to_string());
                }
                "image"
            } else {
                "file"
            };
            let clean_ascii = sanitize_ascii_filename(&att.name);
            let rel_name = format!("{}_{clean_ascii}", Uuid::new_v4().simple());
            let out_path = media_dir.join(&rel_name);
            if tokio::fs::write(&out_path, &raw_bytes).await.is_err() {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "첨부파일 저장 실패");
            }
            stored_atts.push(json!({
                "kind": kind,
                "name": att.name.trim(),
                "mime": mime,
                "size": raw_bytes.len(),
                "local_rel": rel_name,
            }));
        }
    }

    if stored_atts.is_empty() {
        stored_atts = extract_links_from_text(text);
    }

    // Dispatch outbound according to platform & mode
    let mut dispatch_resp = json!({ "status": "mock_sent", "room": room_id });
    if is_live && room.platform == "kakao" {
        let ep = plat_row
            .as_ref()
            .map(|p| p.endpoint_url.as_str())
            .unwrap_or("http://127.0.0.1:3000");
        let client = match LiveIrisClient::new(ep) {
            Ok(c) => c,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        };
        if let Some(ref img_b64) = first_img_b64 {
            match client.send_reply(room_id, "image", json!(img_b64)).await {
                Ok(r) => dispatch_resp = r,
                Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
            }
        }
        if !text.is_empty() {
            match client.send_reply(room_id, "text", json!(text)).await {
                Ok(r) => dispatch_resp = r,
                Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
            }
        }
        let _ = state
            .db
            .log_mhub_packet(
                "OUTBOUND_IRIS",
                "POST",
                &format!("{}/reply", client.base_url()),
                200,
                &json!({ "room": room_id, "has_text": !text.is_empty(), "attachments": stored_atts.len() }),
            )
            .await;
    } else if is_live && room.platform == "telegram" {
        let Some((client, _)) = resolve_telegram_client(&state).await else {
            return json_err(StatusCode::BAD_REQUEST, "텔레그램 봇 토큰이 설정되지 않았습니다");
        };
        if !text.is_empty() {
            match client.send_text(room_id, text).await {
                Ok(r) => dispatch_resp = r,
                Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
            }
        }
        let _ = state
            .db
            .log_mhub_packet(
                "OUTBOUND_TELEGRAM",
                "POST",
                "https://api.telegram.org/bot***REDACTED***/sendMessage",
                200,
                &json!({ "chat_id": room_id }),
            )
            .await;
    } else {
        let _ = state
            .db
            .log_mhub_packet(
                "OUTBOUND_MOCK",
                "POST",
                &format!("mock://{}/reply", room.platform),
                200,
                &json!({ "room": room_id, "len": text.len(), "attachments": stored_atts.len() }),
            )
            .await;
    }

    let msg_type = if first_img_b64.is_some() {
        "image"
    } else if !atts_in.is_empty() {
        "file"
    } else {
        "text"
    };
    let disp_body = if !text.is_empty() {
        text.to_string()
    } else if let Some(first) = atts_in.first() {
        format!("[{msg_type}] {}", first.name.trim())
    } else {
        "[첨부]".to_string()
    };
    let now_ts = Utc::now().timestamp();
    let preview: String = disp_body.replace('\n', " ").chars().take(120).collect();

    let _ = state
        .db
        .upsert_mhub_room(&UpsertMhubRoomInput {
            room_id,
            room_name: &room.room_name,
            source: &room.source,
            platform: &room.platform,
            room_kind: &room.room_kind,
            member_count: room.member_count,
            last_preview: &preview,
            last_ts: now_ts,
            unread_count: Some(0),
            inc_unread: 0,
            init_favorite: None,
            preserve_name: true,
        })
        .await;

    let atts_val = Value::Array(stored_atts);
    match state
        .db
        .insert_mhub_message(&InsertMhubMessageInput {
            room_id,
            room_name: &room.room_name,
            platform: &room.platform,
            direction: "outbound",
            sender: "나 (내 계정)",
            msg_type,
            body: &disp_body,
            attachments_json: &atts_val,
            raw_json: &dispatch_resp,
            msg_ts: now_ts,
            kakao_log_id: "",
        })
        .await
    {
        Ok(saved) => {
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "mhub.message.send",
                Some("mhub_room"),
                Some(saved.id),
                Some(&room.room_name),
                "allow",
                Some(&json!({ "platform": room.platform, "live": is_live, "msg_type": msg_type })),
                "통합 메신저 메시지 전송",
            )
            .await;
            no_store_json(StatusCode::OK, json!({ "ok": true, "message": saved }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "전송 기록 저장 실패"),
    }
}

pub async fn get_hub_media(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if let Err(res) = require_hub_admin(&state, &ctx, &headers, "GET /hub/api/media", false).await {
        return res;
    }
    let msg_id = q
        .get("msg_id")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let idx = q
        .get("idx")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let want_thumb = q.get("thumb").map(String::as_str) == Some("1");
    let want_dl = q.get("dl").map(String::as_str) == Some("1");

    let Some(msg) = state.db.get_mhub_message(msg_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "메시지를 찾을 수 없습니다");
    };
    let Some(att) = msg
        .attachments_json
        .as_array()
        .and_then(|a| a.get(idx))
    else {
        return json_err(StatusCode::NOT_FOUND, "첨부파일을 찾을 수 없습니다");
    };

    let fname = att
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("attachment.bin")
        .trim();
    let mut mime = att
        .get("mime")
        .and_then(|v| v.as_str())
        .unwrap_or("application/octet-stream")
        .split(';')
        .next()
        .unwrap_or("application/octet-stream")
        .trim()
        .to_ascii_lowercase();

    let raw_bytes: Vec<u8> = if let Some(rel) = att.get("local_rel").and_then(|v| v.as_str()) {
        let Some(safe_rel) = safe_media_filename(rel) else {
            return json_err(StatusCode::FORBIDDEN, "허용되지 않은 파일 경로");
        };
        let path = mhub_media_dir(&state).join(safe_rel);
        match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(_) => return json_err(StatusCode::NOT_FOUND, "저장된 미디어가 없습니다"),
        }
    } else {
        let url = if want_thumb {
            att.get("thumb_url")
                .or_else(|| att.get("url"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
        } else {
            att.get("url").and_then(|v| v.as_str()).unwrap_or("")
        }
        .trim();

        if url.starts_with("mockmedia://") {
            if att.get("kind").and_then(|v| v.as_str()) == Some("image") {
                mime = "image/png".to_string();
                mock_png_bytes()
            } else {
                mime = "application/pdf".to_string();
                mock_pdf_bytes()
            }
        } else if let Some(fid) = url.strip_prefix("tgfile://") {
            let Some((client, _)) = resolve_telegram_client(&state).await else {
                return json_err(StatusCode::BAD_GATEWAY, "텔레그램 토큰이 설정되지 않았습니다");
            };
            match client.download_file(fid).await {
                Ok((b, dl_m)) => {
                    if mime == "application/octet-stream" && !dl_m.is_empty() {
                        mime = dl_m;
                    }
                    b
                }
                Err(e) => return json_err(StatusCode::BAD_GATEWAY, &e),
            }
        } else if !url.is_empty() {
            let safe_cdn = match validate_kakao_cdn_url(url) {
                Ok(u) => u,
                Err(e) => return json_err(StatusCode::FORBIDDEN, &e),
            };
            let Ok(http) = build_mhub_http_client(20) else {
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "HTTP 클라이언트 오류");
            };
            let resp = match http.get(&safe_cdn).send().await {
                Ok(r) => r,
                Err(_) => return json_err(StatusCode::BAD_GATEWAY, "카카오 CDN 미디어 조회 실패"),
            };
            if !resp.status().is_success() {
                return json_err(StatusCode::BAD_GATEWAY, "만료되었거나 조회할 수 없는 미디어입니다");
            }
            if let Some(ct) = resp.headers().get("content-type").and_then(|v| v.to_str().ok()) {
                let c = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                if !c.is_empty() && c != "application/octet-stream" && !c.starts_with("etc/") {
                    mime = c;
                }
            }
            let Ok(bytes) = resp.bytes().await else {
                return json_err(StatusCode::BAD_GATEWAY, "미디어 본문 읽기 실패");
            };
            if bytes.len() > MAX_MEDIA_BYTES {
                return json_err(StatusCode::PAYLOAD_TOO_LARGE, "미디어가 25MB를 초과합니다");
            }
            bytes.to_vec()
        } else {
            return json_err(StatusCode::NOT_FOUND, "미디어 원본이 없습니다");
        }
    };

    let inline_safe = !want_dl
        && matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "video/mp4" | "audio/mp4" | "audio/mpeg"
        );
    let disp_kind = if inline_safe { "inline" } else { "attachment" };
    let ascii_name = sanitize_ascii_filename(fname);

    let mut res = (StatusCode::OK, raw_bytes).into_response();
    if let Ok(v) = HeaderValue::from_str(&mime) {
        res.headers_mut().insert(CONTENT_TYPE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&format!("{disp_kind}; filename=\"{ascii_name}\"")) {
        res.headers_mut().insert(CONTENT_DISPOSITION, v);
    }
    res.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; img-src 'self'; media-src 'self'"),
    );
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, max-age=300"));
    res
}

#[derive(Deserialize)]
pub struct RoomFavoriteBody {
    pub room_id: String,
    pub is_favorite: bool,
}

pub async fn post_hub_room_favorite(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<RoomFavoriteBody>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "POST /hub/api/rooms/favorite", true).await
    {
        return res;
    }
    match state
        .db
        .set_mhub_room_favorite(body.room_id.trim(), body.is_favorite)
        .await
    {
        Ok(Some(room)) => no_store_json(StatusCode::OK, json!({ "ok": true, "room": room })),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "대화방을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "즐겨찾기 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct RoomNoteBody {
    pub room_id: String,
    pub note: String,
}

pub async fn post_hub_room_note(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<RoomNoteBody>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "POST /hub/api/rooms/note", true).await
    {
        return res;
    }
    if body.note.chars().count() > 2000 {
        return json_err(StatusCode::BAD_REQUEST, "메모는 2,000자 이하여야 합니다");
    }
    if has_outbound_phi(&body.note) {
        return json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "메모에 민감정보(주민등록번호·카드번호) 패턴이 포함되어 저장이 차단되었습니다",
        );
    }
    match state
        .db
        .set_mhub_room_note(body.room_id.trim(), body.note.trim())
        .await
    {
        Ok(Some(room)) => no_store_json(StatusCode::OK, json!({ "ok": true, "room": room })),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "대화방을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "메모 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct MessagePinBody {
    pub msg_id: i64,
    pub is_pinned: bool,
}

pub async fn post_hub_message_pin(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<MessagePinBody>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "POST /hub/api/messages/pin", true).await
    {
        return res;
    }
    match state
        .db
        .set_mhub_message_pinned(body.msg_id, body.is_pinned)
        .await
    {
        Ok(Some(message)) => no_store_json(StatusCode::OK, json!({ "ok": true, "message": message })),
        Ok(None) => json_err(StatusCode::NOT_FOUND, "메시지를 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "핀 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct MockIncomingBody {
    pub platform: Option<String>,
    pub room_id: Option<String>,
    pub sender: Option<String>,
    pub message: Option<String>,
    pub media_kind: Option<String>,
}

pub async fn post_hub_mock_incoming(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<MockIncomingBody>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "POST /hub/api/mock/incoming", true).await
    {
        return res;
    }
    let plat = body
        .platform
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("kakao");
    let room_id = body
        .room_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if plat == "telegram" {
                "sim_tg_ops".to_string()
            } else {
                "sim_kakao_hq".to_string()
            }
        });
    let room_name = match state.db.get_mhub_room(&room_id).await.ok().flatten() {
        Some(r) => r.room_name,
        None => format!("{} 테스트방", if plat == "telegram" { "텔레그램" } else { "카카오톡" }),
    };
    let sender = body
        .sender
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if plat == "telegram" {
            "텔레그램 담당자"
        } else {
            "전략기획 이팀장"
        });
    let media_kind = body.media_kind.as_deref().unwrap_or("text").trim();
    let mut msg_type = "text";
    let (msg_text, atts) = match media_kind {
        "image" => {
            msg_type = "image";
            let txt = body
                .message
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("[사진] 현장_확인_이미지.png")
                .to_string();
            let a = vec![json!({
                "kind": "image",
                "name": "현장_확인_이미지.png",
                "mime": "image/png",
                "size": 68,
                "url": "mockmedia://sample.png",
            })];
            (txt, a)
        }
        "file" => {
            msg_type = "file";
            let txt = body
                .message
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("[파일] 주간_운영보고서.pdf")
                .to_string();
            let a = vec![json!({
                "kind": "file",
                "name": "주간_운영보고서.pdf",
                "mime": "application/pdf",
                "size": 140,
                "url": "mockmedia://report.pdf",
            })];
            (txt, a)
        }
        "link" => {
            let txt = body
                .message
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("참고 링크 공유드립니다: https://moa.qaredi.com/atlas/")
                .to_string();
            let a = extract_links_from_text(&txt);
            (txt, a)
        }
        _ => {
            let txt = body
                .message
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("실시간 수신 테스트 메시지입니다. 1월 4일 AI PoC 미팅 준비 사항 확인 부탁드립니다.")
                .to_string();
            let a = extract_links_from_text(&txt);
            (txt, a)
        }
    };

    let now_ts = Utc::now().timestamp();
    let preview: String = msg_text.replace('\n', " ").chars().take(120).collect();
    let _ = state
        .db
        .upsert_mhub_room(&UpsertMhubRoomInput {
            room_id: &room_id,
            room_name: &room_name,
            source: "mock",
            platform: plat,
            room_kind: "group",
            member_count: 3,
            last_preview: &preview,
            last_ts: now_ts,
            unread_count: None,
            inc_unread: 1,
            init_favorite: None,
            preserve_name: true,
        })
        .await;

    let atts_val = Value::Array(atts);
    let raw_val = json!({ "simulated": true, "platform": plat, "media_kind": media_kind });
    let _ = state
        .db
        .log_mhub_packet(
            "INBOUND_MOCK",
            "POST",
            &format!("mock://{plat}/incoming"),
            200,
            &json!({ "room_id": room_id, "sender": sender, "media_kind": media_kind }),
        )
        .await;

    match state
        .db
        .insert_mhub_message(&InsertMhubMessageInput {
            room_id: &room_id,
            room_name: &room_name,
            platform: plat,
            direction: "inbound",
            sender,
            msg_type,
            body: &msg_text,
            attachments_json: &atts_val,
            raw_json: &raw_val,
            msg_ts: now_ts,
            kakao_log_id: "",
        })
        .await
    {
        Ok(m) => no_store_json(StatusCode::OK, json!({ "ok": true, "message": m })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "모의 수신 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct IrisConfigBody {
    pub mode: String,
    pub iris_base_url: Option<String>,
    pub webhook_url: Option<String>,
    pub register_webhook: Option<bool>,
}

pub async fn post_hub_iris_config(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<IrisConfigBody>,
) -> Response {
    let sess = match require_hub_admin(&state, &ctx, &headers, "POST /hub/api/config", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let mode = body.mode.trim().to_ascii_lowercase();
    if mode != "live" && mode != "mock" {
        return json_err(StatusCode::BAD_REQUEST, "mode는 live 또는 mock이어야 합니다");
    }
    let iris_raw = body
        .iris_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http://127.0.0.1:3000");
    let wh_raw = body
        .webhook_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http://127.0.0.1:8080/api/webhooks/iris");

    let iris_url = match validate_iris_url(iris_raw) {
        Ok(u) => u,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
    };
    let wh_url = match validate_iris_url(wh_raw) {
        Ok(u) => u,
        Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
    };

    let (status_txt, iris_cfg) = if mode == "live" {
        let client = match LiveIrisClient::new(&iris_url) {
            Ok(c) => c,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        };
        match client.get_config().await {
            Ok(cfg) => {
                if body.register_webhook.unwrap_or(false) {
                    let _ = client.set_webhook_endpoint(&wh_url).await;
                }
                let bot_name = cfg
                    .get("bot_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Iris");
                let _ = state
                    .db
                    .log_mhub_packet(
                        "CONFIG_SYNC",
                        "GET",
                        &format!("{iris_url}/config"),
                        200,
                        &json!({ "bot_name": bot_name }),
                    )
                    .await;
                (format!("Live Iris 연결됨 ({bot_name})"), cfg)
            }
            Err(e) => {
                let _ = state
                    .db
                    .upsert_mhub_platform(
                        "kakao",
                        "카카오톡",
                        true,
                        "live",
                        &iris_url,
                        &wh_url,
                        None,
                        None,
                        None,
                        &format!("Live Iris 연결 실패: {e}"),
                        10,
                    )
                    .await;
                return json_err(StatusCode::BAD_GATEWAY, &e);
            }
        }
    } else {
        (
            "Mock Iris 시뮬레이터 활성 (안전 테스트 모드)".to_string(),
            json!({ "mode": "mock" }),
        )
    };

    let updated = state
        .db
        .upsert_mhub_platform(
            "kakao",
            "카카오톡",
            true,
            &mode,
            &iris_url,
            &wh_url,
            None,
            None,
            None,
            &status_txt,
            10,
        )
        .await;

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "mhub.iris.config",
        Some("mhub_platform"),
        None,
        Some("kakao"),
        "allow",
        Some(&json!({ "mode": mode, "iris_url": iris_url })),
        "카카오톡 Iris 연결 설정 갱신",
    )
    .await;

    match updated {
        Ok(p) => no_store_json(
            StatusCode::OK,
            json!({ "ok": true, "platform": p.to_public(), "iris_config": iris_cfg }),
        ),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "설정 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct PlatformConfigBody {
    pub platform: String,
    pub mode: String,
    pub secret_token: Option<String>,
    pub webhook_url: Option<String>,
}

pub async fn post_hub_platform_config(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<PlatformConfigBody>,
) -> Response {
    let sess = match require_hub_admin(
        &state,
        &ctx,
        &headers,
        "POST /hub/api/platforms/config",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let plat = body.platform.trim().to_ascii_lowercase();
    if plat != "telegram" {
        return json_err(StatusCode::BAD_REQUEST, "현재 telegram 플랫폼 설정을 지원합니다");
    }
    let mode = body.mode.trim().to_ascii_lowercase();
    if mode != "live" && mode != "mock" {
        return json_err(StatusCode::BAD_REQUEST, "mode는 live 또는 mock이어야 합니다");
    }

    let raw_tok = body.secret_token.as_deref().unwrap_or("").trim();
    let (enc_ct, enc_nn, effective_tok) = if !raw_tok.is_empty() {
        let valid_tok = match validate_telegram_token(raw_tok) {
            Ok(t) => t,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        };
        let (ct, nn) = match encrypt_connector_secret(
            &state.config.app_secret,
            "mhub:telegram",
            valid_tok.as_bytes(),
        ) {
            Ok(pair) => pair,
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
        (Some(ct), Some(nn), Some(valid_tok))
    } else if let Ok(Some(existing)) = state.db.get_mhub_platform("telegram").await {
        let decrypted = match (
            existing.encrypted_secret.as_deref(),
            existing.secret_nonce.as_deref(),
        ) {
            (Some(ct), Some(nn)) => {
                decrypt_connector_secret(&state.config.app_secret, "mhub:telegram", ct, nn)
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            }
            _ => None,
        };
        (None, None, decrypted)
    } else {
        (None, None, None)
    };

    let status_txt = if mode == "live" {
        let Some(ref tok) = effective_tok else {
            return json_err(StatusCode::BAD_REQUEST, "Live 모드는 텔레그램 봇 토큰이 필요합니다");
        };
        let client = match TelegramBotClient::new(tok) {
            Ok(c) => c,
            Err(e) => return json_err(StatusCode::BAD_REQUEST, &e),
        };
        match client.get_me().await {
            Ok(me) => {
                let uname = me
                    .get("username")
                    .or_else(|| me.get("first_name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Bot");
                let _ = state
                    .db
                    .log_mhub_packet(
                        "CONFIG_SYNC",
                        "GET",
                        "https://api.telegram.org/bot***REDACTED***/getMe",
                        200,
                        &json!({ "username": uname }),
                    )
                    .await;
                format!("텔레그램 Live 연결됨 (@{uname})")
            }
            Err(e) => return json_err(StatusCode::BAD_GATEWAY, &mask_telegram_token(&e)),
        }
    } else {
        "Mock 텔레그램 봇 시뮬레이터 활성".to_string()
    };

    let wh_url = body
        .webhook_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http://127.0.0.1:8080/api/webhooks/telegram");

    let updated = state
        .db
        .upsert_mhub_platform(
            "telegram",
            "텔레그램",
            true,
            &mode,
            "https://api.telegram.org",
            wh_url,
            enc_ct.as_deref(),
            enc_nn.as_deref(),
            None,
            &status_txt,
            20,
        )
        .await;

    write_atlas_audit(
        &state,
        &ctx,
        &sess.user,
        "mhub.telegram.config",
        Some("mhub_platform"),
        None,
        Some("telegram"),
        "allow",
        Some(&json!({ "mode": mode, "token_updated": !raw_tok.is_empty() })),
        "텔레그램 봇 연결 설정 갱신",
    )
    .await;

    match updated {
        Ok(_) => {
            let platforms: Vec<_> = state
                .db
                .list_mhub_platforms()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.to_public())
                .collect();
            no_store_json(StatusCode::OK, json!({ "ok": true, "platforms": platforms }))
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "텔레그램 설정 저장 실패"),
    }
}

/// Bridge: `✦ 자료 찾기` — searches company-visible Atlas assets ONLY (strictly excludes reference_vault & private!).
pub async fn get_hub_atlas_search(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sess =
        match require_hub_admin(&state, &ctx, &headers, "GET /hub/api/atlas-search", false).await {
            Ok(s) => s,
            Err(res) => return res,
        };
    let keyword = q.get("q").map(|s| s.trim()).unwrap_or("");
    // Force include_reference = false and non-admin viewer for safe external-share ceiling!
    let safe_viewer = AtlasViewer {
        user_id: sess.user.id,
        is_admin: false,
        team_id: sess.user.team_id,
        is_acting: false,
        include_reference: false,
    };
    let res = state
        .db
        .search_atlas_assets(
            safe_viewer,
            if keyword.is_empty() { None } else { Some(keyword) },
            None,
            None,
            None,
            None,
            20,
            0,
        )
        .await;
    match res {
        Ok((items, total)) => {
            let safe_items: Vec<Value> = items
                .into_iter()
                .filter(|a| !a.is_reference_archive && a.visibility == "company")
                .map(|a| {
                    json!({
                        "public_id": a.public_id,
                        "title": a.title,
                        "dept_code": a.dept_code,
                        "source_system": a.source_system,
                        "summary": a.summary,
                        "period_min": a.period_min,
                        "period_max": a.period_max,
                        "open_url": format!("/atlas/?asset={}", a.public_id),
                    })
                })
                .collect();
            no_store_json(
                StatusCode::OK,
                json!({ "ok": true, "total": total, "items": safe_items }),
            )
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "데이터 지도 검색 실패"),
    }
}

#[derive(Deserialize)]
pub struct SaveToAtlasBody {
    pub room_id: String,
    pub dept_code: String,
    pub msg_id: Option<i64>,
    pub title: Option<String>,
}

/// Bridge: saves a specific message or room conversation directly into MOA Data Atlas!
pub async fn post_hub_save_to_atlas(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<SaveToAtlasBody>,
) -> Response {
    let sess =
        match require_hub_admin(&state, &ctx, &headers, "POST /hub/api/save-to-atlas", true).await {
            Ok(s) => s,
            Err(res) => return res,
        };
    let room_id = body.room_id.trim();
    let dept_code = body.dept_code.trim();
    if room_id.is_empty() || !is_valid_dept_code(dept_code) {
        return json_err(StatusCode::BAD_REQUEST, "대화방 ID와 부서 코드를 확인해 주세요");
    }
    let Some(room) = state.db.get_mhub_room(room_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "대화방을 찾을 수 없습니다");
    };
    let Some(dept) = state
        .db
        .get_collector_department(dept_code)
        .await
        .ok()
        .flatten()
    else {
        return json_err(StatusCode::NOT_FOUND, "등록되지 않은 부서입니다");
    };

    let msgs = if let Some(mid) = body.msg_id {
        match state.db.get_mhub_message(mid).await.ok().flatten() {
            Some(m) if m.room_id == room_id => vec![m],
            _ => return json_err(StatusCode::NOT_FOUND, "해당 메시지를 찾을 수 없습니다"),
        }
    } else {
        state
            .db
            .list_mhub_messages(room_id, 0, 80)
            .await
            .unwrap_or_default()
    };

    if msgs.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "저장할 메시지가 없습니다");
    }

    let salt = state.config.app_secret.as_bytes();
    let mut lines = vec![
        format!(
            "# 메신저 아카이브 — {} ({})",
            room.room_name,
            if room.platform == "telegram" {
                "텔레그램"
            } else {
                "카카오톡"
            }
        ),
        format!("부서: {} · 메시지 {}건", dept.dept_name, msgs.len()),
        String::new(),
    ];
    for m in &msgs {
        let spk = if m.direction == "outbound" {
            "나 (내 계정)".to_string()
        } else {
            pseudonymize_speaker(&m.sender, salt)
        };
        let ts = epoch_to_kst_iso(m.msg_ts);
        let safe_body = scrub_inline_phi(&m.body);
        lines.push(format!("- [{ts}] {spk}: {safe_body}"));
    }
    let full_text = lines.join("\n");
    let sha = compute_content_sha256(&full_text);
    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("메신저 기록 — {}", room.room_name));
    let months = extract_period_months(&full_text);
    let (pmin, pmax) = period_bounds(&months);
    let topics = classify_topics(&full_text);
    let sens = json!(scan_text_sensitive(&full_text));
    let empty_arr = json!([]);
    let ext_id = format!("mhub_{}_{}", room_id, &sha[..10]);
    let trail = format!("통합 메신저 / {} / {}", room.platform, room.room_name);
    let summary: String = msgs
        .iter()
        .rev()
        .take(2)
        .map(|m| scrub_inline_phi(&m.body))
        .collect::<Vec<_>>()
        .join(" / ")
        .chars()
        .take(200)
        .collect();

    let a_in = UpsertAtlasAssetInput {
        connection_id: None,
        source_system: if room.platform == "telegram" {
            "telegram_bot"
        } else {
            "kakao_export"
        },
        external_id: &ext_id,
        external_url: "",
        folder_trail: &trail,
        title: &title,
        summary: &summary,
        dept_code: &dept.dept_code,
        doc_genre: "meeting_log",
        work_status: "active",
        is_reference_archive: false,
        owner_user_id: sess.user.id,
        team_id: sess.user.team_id,
        visibility: "company",
        sensitivity_flags: &sens,
        period_min: &pmin,
        period_max: &pmax,
        covered_months: &months,
        topic_tags: &topics,
        sheet_or_tab_names: &[],
        row_count: msgs.len() as i32,
        block_count: 1,
        byte_size: full_text.len() as i64,
        file_ext: "md",
        content_sha256: &sha,
    };
    let b_in = UpsertAtlasBlockInput {
        block_index: 0,
        block_kind: "notion_section",
        block_title: &title,
        location_label: &trail,
        headers_json: &empty_arr,
        rows_json: &empty_arr,
        plain_text: &full_text,
        period_months: &months,
        topic_tags: &topics,
        row_count: msgs.len() as i32,
        block_sha256: &sha,
    };

    match state
        .db
        .upsert_atlas_asset_with_children(&a_in, &[], &[b_in])
        .await
    {
        Ok(asset_id) => {
            let _ = state.db.touch_department_collected_at(&dept.dept_code).await;
            let _ = refresh_company_workboard_internal(&state, &sess, false, None).await;
            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "mhub.save_to_atlas",
                Some("atlas_asset"),
                Some(asset_id),
                Some(&title),
                "allow",
                Some(&json!({ "room_id": room_id, "dept_code": dept.dept_code, "messages": msgs.len() })),
                "메신저 대화를 데이터 지도에 저장",
            )
            .await;
            no_store_json(
                StatusCode::OK,
                json!({ "ok": true, "asset_id": asset_id, "title": title, "dept_code": dept.dept_code }),
            )
        }
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "데이터 지도 저장 실패"),
    }
}

const BRIEFING_SCOPE_FAVORITES: &str = "favorites_live";

async fn compute_briefing_live_meta(state: &AppState) -> Value {
    let (live_fp, fav_ids, total_msgs) = state
        .db
        .compute_mhub_favorites_fingerprint()
        .await
        .unwrap_or_else(|_| (String::new(), Vec::new(), 0));
    let snap = state
        .db
        .get_mhub_briefing_snapshot(BRIEFING_SCOPE_FAVORITES)
        .await
        .ok()
        .flatten();
    let is_stale = match &snap {
        Some(s) => s.source_fingerprint != live_fp,
        None => !fav_ids.is_empty(),
    };
    let pending_decisions = snap
        .as_ref()
        .and_then(|s| s.briefing_json.get("kpi"))
        .and_then(|k| k.get("pending_decisions"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let pending_drafts = state
        .db
        .count_mhub_pending_drafts()
        .await
        .unwrap_or(0);
    let self_room = state
        .db
        .find_mhub_self_room()
        .await
        .ok()
        .flatten()
        .map(|r| {
            json!({
                "room_id": r.room_id,
                "room_name": r.room_name,
                "source": r.source,
                "member_count": r.member_count,
            })
        });
    json!({
        "is_stale": is_stale,
        "favorite_count": fav_ids.len(),
        "total_favorite_messages": total_msgs,
        "pending_decisions": pending_decisions,
        "pending_drafts": pending_drafts,
        "updated_at": snap.as_ref().map(|s| s.updated_at),
        "self_room": self_room,
    })
}

async fn load_company_groundable_assets(state: &AppState) -> Vec<GroundableAsset> {
    state
        .db
        .list_company_groundable_assets(300)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|r| GroundableAsset {
            public_id: r.public_id.to_string(),
            source_system: r.source_system,
            external_id: r.external_id,
            external_url: r.external_url,
            folder_trail: r.folder_trail,
            title: r.title,
            summary: r.summary,
            dept_code: r.dept_code,
            plain_excerpt: r.plain_excerpt,
        })
        .collect()
}

async fn build_and_store_favorites_briefing(
    state: &AppState,
    sync_iris: bool,
    use_ai: bool,
    force_ai: bool,
) -> Result<(moa_db::mhub::MhubBriefingSnapshotRow, bool), String> {
    let fav_rooms = state
        .db
        .list_mhub_favorite_rooms()
        .await
        .map_err(|_| "즐겨찾기 대화방 조회 실패".to_string())?;

    if sync_iris {
        for r in &fav_rooms {
            if r.platform == "kakao" {
                ensure_live_room_history(state, &r.room_id, true).await;
            }
        }
    }

    let (live_fp, fav_ids, total_msgs) = state
        .db
        .compute_mhub_favorites_fingerprint()
        .await
        .map_err(|_| "브리핑 지문 계산 실패".to_string())?;

    if let Ok(Some(existing)) = state
        .db
        .get_mhub_briefing_snapshot(BRIEFING_SCOPE_FAVORITES)
        .await
    {
        if !force_ai && existing.source_fingerprint == live_fp {
            return Ok((existing, true));
        }
    }

    let mut room_inputs = Vec::with_capacity(fav_rooms.len());
    for r in &fav_rooms {
        let msgs = state
            .db
            .list_mhub_messages(&r.room_id, 0, 80)
            .await
            .unwrap_or_default();
        let msg_inputs = msgs
            .into_iter()
            .map(|m| {
                let atts = m
                    .attachments_json
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                BriefingMessageInput {
                    id: m.id,
                    room_id: m.room_id,
                    room_name: r.room_name.clone(),
                    sender: m.sender,
                    direction: m.direction,
                    msg_type: m.msg_type,
                    body: m.body,
                    msg_ts: m.msg_ts,
                    attachments: atts,
                }
            })
            .collect();
        room_inputs.push(BriefingRoomInput {
            room_id: r.room_id.clone(),
            room_name: r.room_name.clone(),
            platform: r.platform.clone(),
            source: r.source.clone(),
            member_count: r.member_count,
            unread_count: r.unread_count,
            room_note: r.room_note.clone(),
            messages: msg_inputs,
        });
    }

    let company_assets = load_company_groundable_assets(state).await;
    let mut payload = build_executive_briefing_deterministic(&room_inputs, &company_assets);

    if use_ai && !room_inputs.is_empty() {
        let (gemini_key, _) = diagnose_atlas_gemini_status(state).await;
        if let Some(ref key) = gemini_key {
            let ctx_txt = build_gemini_briefing_prompt_context(&payload);
            let sys_prompt = "한국어 기업 대표이사 비서실장입니다. 제공된 팩트(금액·권고안·마감·일정)만 사용해 대표님이 15초 만에 판단할 수 있는 깔끔한 카톡 브리핑을 작성하세요. 괄호로 숫자를 나열하거나 원문 인사를 복붙하지 마세요. ceo_digest_text는 카톡 '전체보기'로 잘리지 않게 450자 이내로 작성하고 맨 아래에 '상세·노션 출처: https://moa.qaredi.com/hub/'를 넣으세요. 반드시 아래 JSON으로만 응답:\n{\n  \"headline\": \"전체 현황 1줄 요약 (48자 이내)\",\n  \"decision_summaries\": [{\"id\": \"기존 id\", \"summary\": \"핵심 구성·권고안·마감 1줄 요약 (85자 이내)\"}],\n  \"room_one_liners\": [{\"room_id\": \"기존 room_id\", \"one_liner\": \"이 방의 현재 핵심 1줄 (65자 이내)\"}],\n  \"ceo_digest_text\": \"대표님 카톡 전달용 450자 이내 깔끔한 브리핑 본문\"\n}";
            if let Ok((used_model, llm_json)) =
                gemini_synthesize_dashboard_json(key, sys_prompt, &ctx_txt).await
            {
                payload.ai_mode = "gemini_hybrid".to_string();
                payload.ai_model = used_model;
                apply_briefing_gemini_overlay(&mut payload, &llm_json);
            }
        }
    }

    let briefing_val = serde_json::to_value(&payload).unwrap_or_else(|_| json!({}));
    let saved = state
        .db
        .upsert_mhub_briefing_snapshot(
            BRIEFING_SCOPE_FAVORITES,
            &live_fp,
            &fav_ids,
            total_msgs as i32,
            &payload.ai_mode,
            &payload.ai_model,
            &briefing_val,
        )
        .await
        .map_err(|_| "브리핑 스냅샷 저장 실패".to_string())?;
    Ok((saved, false))
}

async fn dispatch_plain_text_to_room(
    state: &AppState,
    ctx: &RequestContext,
    user: &moa_db::models::UserRow,
    room: &moa_db::mhub::MhubRoomRow,
    text: &str,
    audit_action: &str,
    audit_note: &str,
) -> Result<moa_db::mhub::MhubMessageRow, (StatusCode, String)> {
    let clean = text.trim();
    if clean.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "전송할 메시지 내용이 비어 있습니다".to_string()));
    }
    if clean.chars().count() > 4000 {
        return Err((StatusCode::BAD_REQUEST, "메시지는 4,000자 이하여야 합니다".to_string()));
    }
    if has_outbound_phi(clean) {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            "민감정보(주민등록번호·카드번호) 패턴이 감지되어 발송이 차단되었습니다".to_string(),
        ));
    }

    let plat_row = state
        .db
        .get_mhub_platform(&room.platform)
        .await
        .ok()
        .flatten();
    let mode = plat_row
        .as_ref()
        .map(|p| p.mode.as_str())
        .unwrap_or("mock");
    let is_live = mode == "live" && room.source == "live";

    let mut dispatch_resp = json!({ "status": "mock_sent", "room": room.room_id });
    if is_live && room.platform == "kakao" {
        let ep = plat_row
            .as_ref()
            .map(|p| p.endpoint_url.as_str())
            .unwrap_or("http://127.0.0.1:3000");
        let client = LiveIrisClient::new(ep).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        dispatch_resp = client
            .send_reply(&room.room_id, "text", json!(clean))
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
        let _ = state
            .db
            .log_mhub_packet(
                "OUTBOUND_IRIS",
                "POST",
                &format!("{}/reply", client.base_url()),
                200,
                &json!({ "room": room.room_id, "action": audit_action, "len": clean.len() }),
            )
            .await;
    } else if is_live && room.platform == "telegram" {
        let Some((client, _)) = resolve_telegram_client(state).await else {
            return Err((
                StatusCode::BAD_REQUEST,
                "텔레그램 봇 토큰이 설정되지 않았습니다".to_string(),
            ));
        };
        dispatch_resp = client
            .send_text(&room.room_id, clean)
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e))?;
        let _ = state
            .db
            .log_mhub_packet(
                "OUTBOUND_TELEGRAM",
                "POST",
                "https://api.telegram.org/bot***REDACTED***/sendMessage",
                200,
                &json!({ "chat_id": room.room_id, "action": audit_action }),
            )
            .await;
    } else {
        let _ = state
            .db
            .log_mhub_packet(
                "OUTBOUND_MOCK",
                "POST",
                &format!("mock://{}/reply", room.platform),
                200,
                &json!({ "room": room.room_id, "action": audit_action, "len": clean.len() }),
            )
            .await;
    }

    let now_ts = Utc::now().timestamp();
    let preview: String = clean.replace('\n', " ").chars().take(120).collect();
    let _ = state
        .db
        .upsert_mhub_room(&UpsertMhubRoomInput {
            room_id: &room.room_id,
            room_name: &room.room_name,
            source: &room.source,
            platform: &room.platform,
            room_kind: &room.room_kind,
            member_count: room.member_count,
            last_preview: &preview,
            last_ts: now_ts,
            unread_count: Some(0),
            inc_unread: 0,
            init_favorite: None,
            preserve_name: true,
        })
        .await;

    let atts_val = Value::Array(extract_links_from_text(clean));
    let saved = state
        .db
        .insert_mhub_message(&InsertMhubMessageInput {
            room_id: &room.room_id,
            room_name: &room.room_name,
            platform: &room.platform,
            direction: "outbound",
            sender: "나 (내 계정)",
            msg_type: "text",
            body: clean,
            attachments_json: &atts_val,
            raw_json: &dispatch_resp,
            msg_ts: now_ts,
            kakao_log_id: "",
        })
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "전송 기록 저장 실패".to_string()))?;

    write_atlas_audit(
        state,
        ctx,
        user,
        audit_action,
        Some("mhub_room"),
        Some(saved.id),
        Some(&room.room_name),
        "allow",
        Some(&json!({ "room_id": room.room_id, "platform": room.platform, "live": is_live })),
        audit_note,
    )
    .await;

    Ok(saved)
}

/// Zero-KRW real-time read endpoint for the Executive Briefing dashboard (`✦ 대표 브리핑`).
/// Never calls Gemini on GET; auto-builds a deterministic snapshot if none exists yet.
pub async fn get_hub_briefing(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "GET /hub/api/briefing", false).await
    {
        return res;
    }

    let (live_fp, _fav_ids, _total_msgs) = state
        .db
        .compute_mhub_favorites_fingerprint()
        .await
        .unwrap_or_else(|_| (String::new(), Vec::new(), 0));

    let snapshot = match state
        .db
        .get_mhub_briefing_snapshot(BRIEFING_SCOPE_FAVORITES)
        .await
        .ok()
        .flatten()
    {
        Some(existing) if existing.source_fingerprint == live_fp => existing,
        _ => match build_and_store_favorites_briefing(&state, false, false, false).await {
            Ok((created, _)) => created,
            Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        },
    };

    let is_stale = snapshot.source_fingerprint != live_fp;
    let favorite_rooms = state.db.list_mhub_favorite_rooms().await.unwrap_or_default();
    let self_room = state.db.find_mhub_self_room().await.ok().flatten();
    let drafts = state.db.list_mhub_drafts(40).await.unwrap_or_default();
    let (gemini_key, _) = diagnose_atlas_gemini_status(&state).await;

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "snapshot": snapshot,
            "is_stale": is_stale,
            "favorite_rooms": favorite_rooms,
            "self_room": self_room,
            "drafts": drafts,
            "gemini_available": gemini_key.is_some(),
        }),
    )
}

#[derive(Deserialize)]
pub struct BriefingRefreshBody {
    pub sync_iris: Option<bool>,
    pub use_ai: Option<bool>,
    pub force_ai: Option<bool>,
}

/// Refreshes the real-time Executive Briefing across all currently favorited rooms.
/// Skips Gemini (0 KRW) when source fingerprint is unchanged unless `force_ai = true`.
pub async fn post_hub_briefing_refresh(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<BriefingRefreshBody>,
) -> Response {
    let sess = match require_hub_admin(
        &state,
        &ctx,
        &headers,
        "POST /hub/api/briefing/refresh",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let sync_iris = body.sync_iris.unwrap_or(true);
    let use_ai = body.use_ai.unwrap_or(false);
    let force_ai = body.force_ai.unwrap_or(false);

    match build_and_store_favorites_briefing(&state, sync_iris, use_ai, force_ai).await {
        Ok((snapshot, skipped_ai)) => {
            let favorite_rooms = state.db.list_mhub_favorite_rooms().await.unwrap_or_default();
            let self_room = state.db.find_mhub_self_room().await.ok().flatten();
            let drafts = state.db.list_mhub_drafts(40).await.unwrap_or_default();
            let (gemini_key, _) = diagnose_atlas_gemini_status(&state).await;

            write_atlas_audit(
                &state,
                &ctx,
                &sess.user,
                "mhub.briefing.refresh",
                Some("mhub_briefing"),
                Some(snapshot.id),
                Some(BRIEFING_SCOPE_FAVORITES),
                "allow",
                Some(&json!({
                    "favorite_rooms": favorite_rooms.len(),
                    "ai_mode": snapshot.ai_mode,
                    "skipped_ai": skipped_ai,
                })),
                "실시간 즐겨찾기 대표 브리핑 갱신",
            )
            .await;

            no_store_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "snapshot": snapshot,
                    "is_stale": false,
                    "skipped_ai": skipped_ai,
                    "favorite_rooms": favorite_rooms,
                    "self_room": self_room,
                    "drafts": drafts,
                    "gemini_available": gemini_key.is_some(),
                }),
            )
        }
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Deserialize)]
pub struct MessageCopilotBody {
    pub msg_id: i64,
    pub use_ai: Option<bool>,
}

/// Analyzes a single message bubble against room context + company-only Notion/Sheets Atlas assets.
pub async fn post_hub_message_copilot(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<MessageCopilotBody>,
) -> Response {
    if let Err(res) = require_hub_admin(
        &state,
        &ctx,
        &headers,
        "POST /hub/api/briefing/message-copilot",
        true,
    )
    .await
    {
        return res;
    }

    let Some(msg) = state.db.get_mhub_message(body.msg_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "대상 메시지를 찾을 수 없습니다");
    };
    let room_name = state
        .db
        .get_mhub_room(&msg.room_id)
        .await
        .ok()
        .flatten()
        .map(|r| r.room_name)
        .unwrap_or_else(|| msg.room_name.clone());

    let ctx_rows = state
        .db
        .list_mhub_messages(&msg.room_id, 0, 30)
        .await
        .unwrap_or_default();

    let to_input = |m: moa_db::mhub::MhubMessageRow| BriefingMessageInput {
        id: m.id,
        room_id: m.room_id,
        room_name: room_name.clone(),
        sender: m.sender,
        direction: m.direction,
        msg_type: m.msg_type,
        body: m.body,
        msg_ts: m.msg_ts,
        attachments: m.attachments_json.as_array().cloned().unwrap_or_default(),
    };
    let target_in = to_input(msg);
    let ctx_in: Vec<BriefingMessageInput> = ctx_rows.into_iter().map(to_input).collect();
    let company_assets = load_company_groundable_assets(&state).await;

    let mut result = analyze_message_for_copilot(&target_in, &ctx_in, &company_assets);

    if body.use_ai.unwrap_or(false) {
        let (gemini_key, _) = diagnose_atlas_gemini_status(&state).await;
        if let Some(ref key) = gemini_key {
            let cites_txt: String = result
                .citations
                .iter()
                .take(4)
                .map(|c| format!("- [{}] {}: {}", c.source_label, c.title, c.snippet))
                .collect::<Vec<_>>()
                .join("\n");
            let user_ctx = format!(
                "대화방: {}\n발신자: {}\n메시지 원문:\n{}\n\n연결된 사내 근거 문서:\n{}",
                result.room_name,
                result.sender,
                scrub_inline_phi(&target_in.body),
                cites_txt
            );
            let sys_prompt = "한국어 기업 대표 비서실 AI입니다. 직원이 카톡방에 올린 메시지를 대표님이 바로 이해하고 판단할 수 있게 해독하고, 보강 보고 초안과 담당자 확인 질문을 작성하세요. 근거 문서의 숫자·제목만 쓰고 지어내지 마세요. 반드시 아래 JSON으로만 응답:\n{\n  \"plain_translation\": \"대표님 관점 쉬운 해독 2줄 이내\",\n  \"expected_ceo_questions\": [\"대표님 예상 질문 1\", \"예상 질문 2\"],\n  \"report_supplement_draft\": \"대표님께 보강 보고할 카톡 초안\",\n  \"staff_followup_draft\": \"담당자에게 빠진 정보를 묻는 정중한 카톡 초안\"\n}";
            if let Ok((_used_model, llm_json)) =
                gemini_synthesize_dashboard_json(key, sys_prompt, &user_ctx).await
            {
                result.ai_mode = "gemini_hybrid".to_string();
                if let Some(pt) = llm_json.get("plain_translation").and_then(|v| v.as_str()) {
                    if !pt.trim().is_empty() {
                        result.plain_translation = scrub_inline_phi(pt.trim());
                    }
                }
                if let Some(arr) = llm_json
                    .get("expected_ceo_questions")
                    .and_then(|v| v.as_array())
                {
                    let qs: Vec<String> = arr
                        .iter()
                        .filter_map(|v| v.as_str())
                        .map(|s| scrub_inline_phi(s.trim()))
                        .filter(|s| !s.is_empty())
                        .take(3)
                        .collect();
                    if !qs.is_empty() {
                        result.expected_ceo_questions = qs;
                    }
                }
                if let Some(rd) = llm_json
                    .get("report_supplement_draft")
                    .and_then(|v| v.as_str())
                {
                    if !rd.trim().is_empty() {
                        result.report_supplement_draft = scrub_inline_phi(rd.trim());
                    }
                }
                if let Some(sd) = llm_json
                    .get("staff_followup_draft")
                    .and_then(|v| v.as_str())
                {
                    if !sd.trim().is_empty() {
                        result.staff_followup_draft = scrub_inline_phi(sd.trim());
                    }
                }
            }
        }
    }

    no_store_json(StatusCode::OK, json!({ "ok": true, "result": result }))
}

#[derive(Deserialize)]
pub struct BriefingSendSelfBody {
    pub title: Option<String>,
    pub body_text: String,
    pub draft_kind: Option<String>,
    pub target_room_id: Option<String>,
    pub target_room_name: Option<String>,
    pub source_msg_id: Option<i64>,
    pub sources_json: Option<Value>,
}

/// Sends a briefing or draft STRICTLY to the user's verified KakaoTalk self-chat (`나와의 채팅`)
/// and records it in the approval queue for optional later copy/approval. Never sends to external rooms!
pub async fn post_hub_briefing_send_self(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<BriefingSendSelfBody>,
) -> Response {
    let sess = match require_hub_admin(
        &state,
        &ctx,
        &headers,
        "POST /hub/api/briefing/send-self",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let Some(self_room) = state.db.find_mhub_self_room().await.ok().flatten() else {
        return json_err(
            StatusCode::NOT_FOUND,
            "'나와의 채팅' 방을 찾을 수 없습니다. 먼저 '대화방 동기화'를 실행해 주세요",
        );
    };
    if !is_self_chat_room(&self_room.room_name, self_room.member_count, &self_room.platform) {
        return json_err(
            StatusCode::FORBIDDEN,
            "안전 검증 실패: 나와의 채팅 방으로만 자동 전송할 수 있습니다",
        );
    }

    let sent_msg = match dispatch_plain_text_to_room(
        &state,
        &ctx,
        &sess.user,
        &self_room,
        &body.body_text,
        "mhub.briefing.send_self",
        "대표 브리핑/초안을 나와의 채팅으로 전송",
    )
    .await
    {
        Ok(m) => m,
        Err((st, e)) => return json_err(st, &e),
    };

    let kind = match body.draft_kind.as_deref().unwrap_or("ceo_digest") {
        k @ ("ceo_digest" | "report_supplement" | "staff_followup" | "reply_draft") => k,
        _ => "ceo_digest",
    };
    let title = body
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("실시간 대표 브리핑");
    let sources = body.sources_json.unwrap_or_else(|| json!([]));
    let saved_draft = match state
        .db
        .create_mhub_draft(
            kind,
            body.target_room_id.as_deref().unwrap_or("").trim(),
            body.target_room_name.as_deref().unwrap_or("").trim(),
            body.source_msg_id,
            title,
            body.body_text.trim(),
            &sources,
            sess.user.id,
        )
        .await
    {
        Ok(d) => state
            .db
            .mark_mhub_draft_sent_self(d.public_id)
            .await
            .ok()
            .flatten()
            .or(Some(d)),
        Err(_) => None,
    };

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "self_room": { "room_id": self_room.room_id, "room_name": self_room.room_name },
            "message": sent_msg,
            "draft": saved_draft,
        }),
    )
}

pub async fn get_hub_drafts(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_hub_admin(&state, &ctx, &headers, "GET /hub/api/drafts", false).await
    {
        return res;
    }
    let drafts = state.db.list_mhub_drafts(50).await.unwrap_or_default();
    let self_room = state.db.find_mhub_self_room().await.ok().flatten();
    no_store_json(
        StatusCode::OK,
        json!({ "ok": true, "drafts": drafts, "self_room": self_room }),
    )
}

#[derive(Deserialize)]
pub struct DraftCreateBody {
    pub draft_kind: Option<String>,
    pub target_room_id: Option<String>,
    pub target_room_name: Option<String>,
    pub source_msg_id: Option<i64>,
    pub title: String,
    pub body_text: String,
    pub sources_json: Option<Value>,
}

pub async fn post_hub_draft_create(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(body): Json<DraftCreateBody>,
) -> Response {
    let sess =
        match require_hub_admin(&state, &ctx, &headers, "POST /hub/api/drafts", true).await {
            Ok(s) => s,
            Err(res) => return res,
        };
    let title = body.title.trim();
    let text = body.body_text.trim();
    if title.is_empty() || text.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "초안 제목과 본문이 필요합니다");
    }
    if text.chars().count() > 4000 {
        return json_err(StatusCode::BAD_REQUEST, "초안 본문은 4,000자 이하여야 합니다");
    }
    if has_outbound_phi(text) {
        return json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "민감정보(주민등록번호·카드번호) 패턴이 감지되어 초안 저장이 차단되었습니다",
        );
    }
    let kind = match body.draft_kind.as_deref().unwrap_or("report_supplement") {
        k @ ("ceo_digest" | "report_supplement" | "staff_followup" | "reply_draft") => k,
        _ => "report_supplement",
    };
    let target_id = body.target_room_id.as_deref().unwrap_or("").trim();
    let target_name = if let Some(n) = body
        .target_room_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        n.to_string()
    } else if !target_id.is_empty() {
        state
            .db
            .get_mhub_room(target_id)
            .await
            .ok()
            .flatten()
            .map(|r| r.room_name)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let sources = body.sources_json.unwrap_or_else(|| json!([]));
    match state
        .db
        .create_mhub_draft(
            kind,
            target_id,
            &target_name,
            body.source_msg_id,
            title,
            text,
            &sources,
            sess.user.id,
        )
        .await
    {
        Ok(draft) => no_store_json(StatusCode::CREATED, json!({ "ok": true, "draft": draft })),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "승인 대기 초안 저장 실패"),
    }
}

#[derive(Deserialize)]
pub struct DraftPatchBody {
    pub target_room_id: Option<String>,
    pub body_text: String,
}

pub async fn patch_hub_draft(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<DraftPatchBody>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "PATCH /hub/api/drafts/{id}", true).await
    {
        return res;
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바른 초안 ID가 아닙니다");
    };
    let text = body.body_text.trim();
    if text.is_empty() || text.chars().count() > 4000 {
        return json_err(StatusCode::BAD_REQUEST, "초안 본문 길이를 확인해 주세요");
    }
    if has_outbound_phi(text) {
        return json_err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "민감정보(주민등록번호·카드번호) 패턴이 감지되어 수정이 차단되었습니다",
        );
    }
    let Some(existing) = state.db.get_mhub_draft_by_public_id(pub_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "초안을 찾을 수 없습니다");
    };
    let next_room_id = body
        .target_room_id
        .as_deref()
        .map(str::trim)
        .unwrap_or(&existing.target_room_id);
    let next_room_name = if next_room_id.is_empty() {
        String::new()
    } else {
        state
            .db
            .get_mhub_room(next_room_id)
            .await
            .ok()
            .flatten()
            .map(|r| r.room_name)
            .unwrap_or_else(|| existing.target_room_name.clone())
    };
    match state
        .db
        .update_mhub_draft_body_and_target(pub_id, next_room_id, &next_room_name, text)
        .await
    {
        Ok(Some(draft)) => no_store_json(StatusCode::OK, json!({ "ok": true, "draft": draft })),
        _ => json_err(StatusCode::INTERNAL_SERVER_ERROR, "초안 수정 실패"),
    }
}

pub async fn delete_hub_draft(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
) -> Response {
    if let Err(res) =
        require_hub_admin(&state, &ctx, &headers, "DELETE /hub/api/drafts/{id}", true).await
    {
        return res;
    }
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바른 초안 ID가 아닙니다");
    };
    match state.db.dismiss_mhub_draft(pub_id).await {
        Ok(true) => no_store_json(StatusCode::OK, json!({ "ok": true })),
        Ok(false) => json_err(StatusCode::NOT_FOUND, "초안을 찾을 수 없습니다"),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "초안 삭제 실패"),
    }
}

#[derive(Deserialize)]
pub struct DraftSendSelfBody {
    pub body_text: Option<String>,
}

/// Sends a queued draft STRICTLY to `나와의 채팅` for preview before human approval.
pub async fn post_hub_draft_send_self(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<DraftSendSelfBody>,
) -> Response {
    let sess = match require_hub_admin(
        &state,
        &ctx,
        &headers,
        "POST /hub/api/drafts/{id}/send-self",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바른 초안 ID가 아닙니다");
    };
    let Some(draft) = state.db.get_mhub_draft_by_public_id(pub_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "초안을 찾을 수 없습니다");
    };
    let Some(self_room) = state.db.find_mhub_self_room().await.ok().flatten() else {
        return json_err(
            StatusCode::NOT_FOUND,
            "'나와의 채팅' 방을 찾을 수 없습니다. 먼저 '대화방 동기화'를 실행해 주세요",
        );
    };
    if !is_self_chat_room(&self_room.room_name, self_room.member_count, &self_room.platform) {
        return json_err(
            StatusCode::FORBIDDEN,
            "안전 검증 실패: 나와의 채팅 방으로만 사전 전송할 수 있습니다",
        );
    }
    let final_text = body
        .body_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&draft.body_text);
    if final_text != draft.body_text {
        let _ = state
            .db
            .update_mhub_draft_body_and_target(
                pub_id,
                &draft.target_room_id,
                &draft.target_room_name,
                final_text,
            )
            .await;
    }

    let sent_msg = match dispatch_plain_text_to_room(
        &state,
        &ctx,
        &sess.user,
        &self_room,
        final_text,
        "mhub.draft.send_self",
        "승인 대기 초안을 나와의 채팅으로 사전 발송",
    )
    .await
    {
        Ok(m) => m,
        Err((st, e)) => return json_err(st, &e),
    };
    let updated = state
        .db
        .mark_mhub_draft_sent_self(pub_id)
        .await
        .ok()
        .flatten();

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "self_room": { "room_id": self_room.room_id, "room_name": self_room.room_name },
            "message": sent_msg,
            "draft": updated,
        }),
    )
}

#[derive(Deserialize)]
pub struct DraftApproveSendBody {
    pub confirm_room_id: String,
    pub body_text: Option<String>,
}

/// Human-in-the-loop explicit approval endpoint: sends the reviewed draft to `confirm_room_id`.
pub async fn post_hub_draft_approve_send(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Path(id_str): Path<String>,
    Json(body): Json<DraftApproveSendBody>,
) -> Response {
    let sess = match require_hub_admin(
        &state,
        &ctx,
        &headers,
        "POST /hub/api/drafts/{id}/approve-send",
        true,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(pub_id) = Uuid::parse_str(id_str.trim()) else {
        return json_err(StatusCode::BAD_REQUEST, "올바른 초안 ID가 아닙니다");
    };
    let Some(draft) = state.db.get_mhub_draft_by_public_id(pub_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "초안을 찾을 수 없습니다");
    };
    if draft.status == "approved_sent" {
        return json_err(StatusCode::CONFLICT, "이미 승인 및 전송이 완료된 초안입니다");
    }
    let room_id = body.confirm_room_id.trim();
    if room_id.is_empty() {
        return json_err(StatusCode::BAD_REQUEST, "전송할 대상 대화방을 선택해 주세요");
    }
    let Some(room) = state.db.get_mhub_room(room_id).await.ok().flatten() else {
        return json_err(StatusCode::NOT_FOUND, "대상 대화방을 찾을 수 없습니다");
    };
    let final_text = body
        .body_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&draft.body_text);

    let sent_msg = match dispatch_plain_text_to_room(
        &state,
        &ctx,
        &sess.user,
        &room,
        final_text,
        "mhub.draft.approve_send",
        "승인 대기 초안을 관리자 최종 승인 후 대상 대화방으로 전송",
    )
    .await
    {
        Ok(m) => m,
        Err((st, e)) => return json_err(st, &e),
    };

    let updated = state
        .db
        .mark_mhub_draft_approved_sent(pub_id, &room.room_id, &room.room_name, final_text)
        .await
        .ok()
        .flatten();

    no_store_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "message": sent_msg,
            "draft": updated,
        }),
    )
}
