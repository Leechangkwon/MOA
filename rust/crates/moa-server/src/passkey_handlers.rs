use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use chrono::Utc;
use moa_core::security::{
    effective_session_max_hours, session_cookie_max_age_secs, sha256_hex,
    verify_argon2id_password, REAUTH_MINUTES,
};
use moa_core::totp;
use moa_core::webauthn::{
    self, b64u_decode, b64u_encode, clean_passkey_name, parse_auth_data, parse_client_data,
    sanitize_transports, verify_attestation, verify_rp_id_hash, verify_signature, CEREMONY_TTL,
    CEREMONY_TIMEOUT_MS, IDLE_DAYS, LOGIN_TTL, LOGIN_TIMEOUT_MS, MAX_CBOR, MAX_CLIENT_DATA,
    MAX_CREDENTIAL_ID, MAX_LIVE_LOGIN, MAX_PER_USER, MAX_SIGNATURE, PRE_COOKIE,
    PRE_COOKIE_HTTP, PRE_COOKIE_MAX_AGE,
};
use moa_core::webpush::device_hint;
use moa_db::audit::AuditInput;
use moa_db::passkeys::NewPasskey;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;

use crate::middleware::{
    append_session_cookies, check_consent_gate, check_forced_gate, require_gated_api_session,
    resolve_session_with_ip, verify_csrf_header, RequestContext,
};
use crate::router::AppState;

fn random_32() -> [u8; 32] {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    b
}

fn pre_cookie_name(is_https: bool) -> &'static str {
    if is_https {
        PRE_COOKIE
    } else {
        PRE_COOKIE_HTTP
    }
}

fn read_pre_cookie(headers: &HeaderMap, is_https: bool) -> Option<String> {
    let name = pre_cookie_name(is_https);
    let raw = headers.get(COOKIE).and_then(|v| v.to_str().ok())?;
    for pair in raw.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if k.trim() == name {
                let val = v.trim();
                if val.len() == 64 && val.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn append_pre_cookie(headers: &mut HeaderMap, val_hex: &str, is_https: bool) {
    let name = pre_cookie_name(is_https);
    let secure = if is_https { "; Secure" } else { "" };
    let cookie = format!(
        "{name}={val_hex}; Path=/; HttpOnly; SameSite=Strict; Max-Age={PRE_COOKIE_MAX_AGE}{secure}"
    );
    if let Ok(hv) = HeaderValue::from_str(&cookie) {
        headers.append(SET_COOKIE, hv);
    }
}

async fn require_passkey_config(state: &AppState) -> Result<webauthn::WebAuthnConfig, Response> {
    let Some(cfg) = webauthn::config_from(&state.config.app_url) else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "이 서버에서는 지문·얼굴 로그인을 사용할 수 없습니다" })),
        )
            .into_response());
    };
    if !state.db.passkey_tables_ready().await {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "이 서버에서는 지문·얼굴 로그인을 사용할 수 없습니다" })),
        )
            .into_response());
    }
    Ok(cfg)
}

pub async fn post_passkey_login_options(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let cfg = match require_passkey_config(&state).await {
        Ok(c) => c,
        Err(res) => return res,
    };

    let _ = state.db.purge_expired_passkey_challenges().await;
    if state.db.passkey_login_busy(MAX_LIVE_LOGIN).await.unwrap_or(false) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "잠시 후 다시 시도하세요" })),
        )
            .into_response();
    }

    let (pre_cookie, set_new) = match read_pre_cookie(&headers, cfg.is_https) {
        Some(v) => (v, false),
        None => (hex::encode(random_32()), true),
    };
    let challenge = random_32();
    let challenge_hash = sha256_hex(&challenge);
    let binding_hash = sha256_hex(pre_cookie.as_bytes());

    if let Err(e) = state
        .db
        .issue_passkey_challenge(
            &challenge_hash,
            "login",
            None,
            None,
            Some(&binding_hash),
            LOGIN_TTL as i32,
        )
        .await
    {
        tracing::error!("issue passkey login challenge failed: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "서버 오류" })),
        )
            .into_response();
    }

    let mut res = (
        StatusCode::OK,
        Json(json!({
            "publicKey": {
                "challenge": b64u_encode(&challenge),
                "rpId": cfg.rp_id,
                "timeout": LOGIN_TIMEOUT_MS,
                "userVerification": "required",
                "allowCredentials": []
            }
        })),
    )
        .into_response();
    if set_new {
        append_pre_cookie(res.headers_mut(), &pre_cookie, cfg.is_https);
    }
    res
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertionRequest {
    pub id: String,
    #[serde(rename = "rawId")]
    pub raw_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "authenticatorData")]
    pub authenticator_data: String,
    pub signature: String,
    #[serde(rename = "userHandle", default)]
    pub user_handle: Option<String>,
    #[serde(rename = "authenticatorAttachment", default)]
    pub authenticator_attachment: Option<String>,
    #[serde(default)]
    pub remember: bool,
}

fn bad_login(msg: &'static str, passkey_off: bool) -> Response {
    let mut obj = serde_json::Map::new();
    obj.insert("error".to_string(), json!(msg));
    if passkey_off {
        obj.insert("passkey_off".to_string(), json!(true));
    }
    (StatusCode::UNAUTHORIZED, Json(serde_json::Value::Object(obj))).into_response()
}

pub async fn post_passkey_login(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<AssertionRequest>,
) -> Response {
    let cfg = match require_passkey_config(&state).await {
        Ok(c) => c,
        Err(res) => return res,
    };

    if payload.kind != "public-key" {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    }
    let _ = &payload.authenticator_attachment;
    let Some(pre_cookie) = read_pre_cookie(&headers, cfg.is_https) else {
        return bad_login("지문·얼굴 로그인에 실패했습니다. 다시 시도하세요.", false);
    };
    let (Ok(id_bytes), Ok(raw_id), Ok(client_data_raw), Ok(auth_data_raw), Ok(sig_raw)) = (
        b64u_decode(&payload.id),
        b64u_decode(&payload.raw_id),
        b64u_decode(&payload.client_data_json),
        b64u_decode(&payload.authenticator_data),
        b64u_decode(&payload.signature),
    ) else {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    };
    if id_bytes != raw_id
        || raw_id.len() < 16
        || raw_id.len() > MAX_CREDENTIAL_ID
        || client_data_raw.len() > MAX_CLIENT_DATA
        || sig_raw.len() > MAX_SIGNATURE
    {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    }

    post_passkey_login_verify(
        state,
        ctx,
        cfg,
        pre_cookie,
        raw_id,
        client_data_raw,
        auth_data_raw,
        sig_raw,
        payload.user_handle,
        payload.remember,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn post_passkey_login_verify(
    state: AppState,
    ctx: RequestContext,
    cfg: webauthn::WebAuthnConfig,
    pre_cookie: String,
    raw_id: Vec<u8>,
    client_data_raw: Vec<u8>,
    auth_data_raw: Vec<u8>,
    sig_raw: Vec<u8>,
    user_handle: Option<String>,
    remember: bool,
) -> Response {
    let Ok(cd_json) = serde_json::from_slice::<webauthn::ClientData>(&client_data_raw) else {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    };
    let Ok(challenge_bytes) = b64u_decode(&cd_json.challenge) else {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    };
    if challenge_bytes.len() != 32 {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    }
    let ch_hash = sha256_hex(&challenge_bytes);
    let bind_hash = sha256_hex(pre_cookie.as_bytes());
    let consumed = state
        .db
        .consume_passkey_login_challenge(&ch_hash, &bind_hash)
        .await
        .unwrap_or(false);
    if !consumed {
        return bad_login("로그인 요청 시간이 지났습니다. 다시 누르세요.", false);
    }

    if parse_client_data(&client_data_raw, "webauthn.get", &cd_json.challenge, &cfg.origins).is_err() {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    }

    let Ok(parsed_ad) = parse_auth_data(&auth_data_raw) else {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    };
    if !verify_rp_id_hash(&parsed_ad, &cfg.rp_id) || !parsed_ad.up || !parsed_ad.uv {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    }

    let cred = match state
        .db
        .find_live_passkey_by_credential_id(&raw_id, IDLE_DAYS as i32)
        .await
    {
        Ok(Some(c)) => c,
        Ok(None) => {
            return bad_login(
                "등록되지 않았거나 해제된 패스키입니다. 비밀번호로 로그인하세요.",
                true,
            )
        }
        Err(e) => {
            tracing::error!("find live passkey failed: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response();
        }
    };

    if !cred.is_active || cred.expires_at.is_some_and(|t| t <= Utc::now()) {
        return bad_login("로그인할 수 없는 계정입니다.", true);
    }
    if let Some(ref uh) = user_handle {
        if !uh.is_empty() && b64u_decode(uh).ok().as_deref() != Some(cred.user_handle.as_slice()) {
            return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
        }
    }
    if cred.locked_until.is_some_and(|t| t > Utc::now()) {
        return (
            StatusCode::LOCKED,
            Json(json!({ "error": "계정이 일시 잠겼습니다. 잠시 후 다시 시도하세요." })),
        )
            .into_response();
    }

    let new_sc = i64::from(parsed_ad.sign_count);
    let counter_ok = (cred.sign_count == 0 && new_sc == 0) || new_sc > cred.sign_count;
    if !counter_ok {
        let _ = state
            .db
            .revoke_user_passkey(cred.id, cred.user_id, cred.user_id, "self")
            .await;
        return bad_login("보안 확인에 실패하여 이 기기의 지문 로그인을 해제했습니다.", true);
    }

    if !verify_signature(&cred.public_key, &auth_data_raw, &client_data_raw, &sig_raw) {
        return bad_login("지문·얼굴 로그인에 실패했습니다.", false);
    }

    let _ = state.db.touch_passkey_sign_count(cred.id, new_sc).await;
    let _ = state.db.record_login_success(cred.user_id, None).await;

    let max_hours = effective_session_max_hours(&cred.role, state.config.session_max_hours);
    let cookie_max_age = session_cookie_max_age_secs(&cred.role, remember, max_hours);

    let raw_session = hex::encode(random_32());
    let session_hash = sha256_hex(raw_session.as_bytes());
    if let Err(e) = state
        .db
        .create_session(
            &session_hash,
            cred.user_id,
            max_hours,
            ctx.client_ip.as_deref(),
            ctx.user_agent.as_deref(),
        )
        .await
    {
        tracing::error!("create session after passkey login failed: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "서버 오류" })),
        )
            .into_response();
    }

    let detail = json!({ "passkey_id": cred.id });
    let _ = state
        .db
        .insert_audit_log(
            &AuditInput {
                request_id: ctx.request_id,
                actor_id: Some(cred.user_id),
                actor_name: Some(&cred.username),
                actor_role: Some(&cred.role),
                action: "auth.login",
                target_type: Some("user"),
                target_id: Some(cred.user_id),
                target_name: Some(&cred.username),
                access_level: None,
                result: "allow",
                reason: None,
                ip: ctx.client_ip.as_deref(),
                user_agent: ctx.user_agent.as_deref(),
                detail: Some(&detail),
                summary: "패스키 로그인 성공",
            },
            &state.config.audit_log_file,
        )
        .await;

    let mut res = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    append_session_cookies(
        res.headers_mut(),
        &raw_session,
        state.config.is_https(),
        cookie_max_age,
    );
    res
}

pub async fn get_me_passkeys(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "GET /api/me/passkeys", false).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let Ok(_cfg) = require_passkey_config(&state).await else {
        return (StatusCode::OK, Json(json!({ "passkeys": [] }))).into_response();
    };
    match state.db.list_live_passkeys(sess.user.id, IDLE_DAYS as i32).await {
        Ok(rows) => {
            let items: Vec<serde_json::Value> = rows
                .into_iter()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "name": r.name,
                        "device_hint": r.device_hint,
                        "synced": r.backed_up,
                        "transports": r.transports,
                        "created_at": r.created_at,
                        "last_used_at": r.last_used_at,
                        "state": "active",
                    })
                })
                .collect();
            (StatusCode::OK, Json(json!({ "passkeys": items }))).into_response()
        }
        Err(e) => {
            tracing::error!("list passkeys failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterOptionsRequest {
    pub name: String,
    pub password: String,
    #[serde(default)]
    pub otp: Option<String>,
}

pub async fn post_me_passkeys_options(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<RegisterOptionsRequest>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/me/passkeys/options", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let cfg = match require_passkey_config(&state).await {
        Ok(c) => c,
        Err(res) => return res,
    };

    let Some(clean_name) = clean_passkey_name(&payload.name) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "기기 이름을 1~40자로 입력하세요" })),
        )
            .into_response();
    };
    if !verify_argon2id_password(&payload.password, &sess.user.password_hash) {
        let _ = state.db.record_failed_login(sess.user.id).await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "현재 비밀번호가 올바르지 않습니다" })),
        )
            .into_response();
    }
    if sess.user.mfa_enabled {
        let Some(secret) = sess.user.mfa_secret.as_deref() else {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "2단계 인증 코드가 올바르지 않습니다" })),
            )
                .into_response();
        };
        let otp_code = payload.otp.as_deref().unwrap_or("");
        let now_ts = Utc::now().timestamp();
        let Some(step) = totp::verify_step(secret, otp_code, 1, now_ts) else {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "2단계 인증 코드가 올바르지 않습니다" })),
            )
                .into_response();
        };
        if sess.user.mfa_last_step.is_some_and(|last| step <= last) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "2단계 인증 코드가 올바르지 않습니다" })),
            )
                .into_response();
        }
        let _ = state.db.mark_mfa_step(sess.user.id, step).await;
    }

    let existing = state
        .db
        .list_live_passkey_credentials(sess.user.id, IDLE_DAYS as i32)
        .await
        .unwrap_or_default();
    if existing.len() >= MAX_PER_USER {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "등록 가능한 기기 수(5대)가 꽉 찼습니다. 안 쓰는 기기를 먼저 해제하세요" })),
        )
            .into_response();
    }

    let user_handle = state
        .db
        .passkey_user_handle_for(sess.user.id, &state.config.app_secret)
        .await
        .unwrap_or_else(|_| webauthn::user_handle_hmac(sess.user.id, &state.config.app_secret));

    let challenge = random_32();
    let ch_hash = sha256_hex(&challenge);
    if let Err(e) = state
        .db
        .issue_passkey_challenge(
            &ch_hash,
            "register",
            Some(sess.user.id),
            Some(&sess.session_id),
            None,
            CEREMONY_TTL as i32,
        )
        .await
    {
        tracing::error!("issue passkey register challenge failed: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "서버 오류" })),
        )
            .into_response();
    }

    let exclude: Vec<serde_json::Value> = existing
        .into_iter()
        .map(|(cid, tr)| json!({ "type": "public-key", "id": b64u_encode(&cid), "transports": tr }))
        .collect();
    let display_name = sess
        .user
        .display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&sess.user.username);

    (
        StatusCode::OK,
        Json(json!({
            "name": clean_name,
            "publicKey": {
                "challenge": b64u_encode(&challenge),
                "rp": { "id": cfg.rp_id, "name": cfg.rp_name },
                "user": {
                    "id": b64u_encode(&user_handle),
                    "name": sess.user.username,
                    "displayName": display_name
                },
                "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }],
                "timeout": CEREMONY_TIMEOUT_MS,
                "attestation": "none",
                "authenticatorSelection": {
                    "residentKey": "preferred",
                    "userVerification": "required"
                },
                "excludeCredentials": exclude
            }
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterPasskeyRequest {
    pub name: String,
    pub id: String,
    #[serde(rename = "rawId")]
    pub raw_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "clientDataJSON")]
    pub client_data_json: String,
    #[serde(rename = "attestationObject")]
    pub attestation_object: String,
    #[serde(default)]
    pub transports: Vec<String>,
    #[serde(rename = "authenticatorAttachment", default)]
    pub authenticator_attachment: Option<String>,
}

pub async fn post_me_passkeys(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<RegisterPasskeyRequest>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "POST /api/me/passkeys", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    let cfg = match require_passkey_config(&state).await {
        Ok(c) => c,
        Err(res) => return res,
    };

    if payload.kind != "public-key" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    }
    let _ = &payload.authenticator_attachment;
    let Some(clean_name) = clean_passkey_name(&payload.name) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "기기 이름이 올바르지 않습니다" })),
        )
            .into_response();
    };
    let (Ok(id_bytes), Ok(raw_id), Ok(client_data_raw), Ok(att_obj_raw)) = (
        b64u_decode(&payload.id),
        b64u_decode(&payload.raw_id),
        b64u_decode(&payload.client_data_json),
        b64u_decode(&payload.attestation_object),
    ) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 응답 형식이 올바르지 않습니다" })),
        )
            .into_response();
    };
    if id_bytes != raw_id
        || raw_id.len() < 16
        || raw_id.len() > MAX_CREDENTIAL_ID
        || client_data_raw.len() > MAX_CLIENT_DATA
        || att_obj_raw.len() > MAX_CBOR
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 응답 크기가 초과했습니다" })),
        )
            .into_response();
    }

    let Ok(cd_json) = serde_json::from_slice::<webauthn::ClientData>(&client_data_raw) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 검증에 실패했습니다" })),
        )
            .into_response();
    };
    let Ok(ch_bytes) = b64u_decode(&cd_json.challenge) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 검증에 실패했습니다" })),
        )
            .into_response();
    };
    if ch_bytes.len() != 32 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 검증에 실패했습니다" })),
        )
            .into_response();
    }
    let ch_hash = sha256_hex(&ch_bytes);
    let consumed = state
        .db
        .consume_passkey_session_challenge(&ch_hash, "register", sess.user.id, &sess.session_id)
        .await
        .unwrap_or(false);
    if !consumed {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "등록 요청 시간이 지났습니다. 다시 시도하세요" })),
        )
            .into_response();
    }

    if parse_client_data(&client_data_raw, "webauthn.create", &cd_json.challenge, &cfg.origins).is_err() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 출처 검증에 실패했습니다" })),
        )
            .into_response();
    }

    let Ok(att) = verify_attestation(&att_obj_raw, &cfg.rp_id) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 증명 확인에 실패했습니다" })),
        )
            .into_response();
    };
    if att.cred_id != raw_id {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "패스키 식별자가 일치하지 않습니다" })),
        )
            .into_response();
    }

    let user_handle = state
        .db
        .passkey_user_handle_for(sess.user.id, &state.config.app_secret)
        .await
        .unwrap_or_else(|_| webauthn::user_handle_hmac(sess.user.id, &state.config.app_secret));
    let transports = sanitize_transports(&payload.transports);
    let hint = device_hint(ctx.user_agent.as_deref());
    let new_pk = NewPasskey {
        user_id: sess.user.id,
        credential_id: &att.cred_id,
        public_key: &att.spki_der,
        sign_count: att.sign_count,
        user_handle: &user_handle,
        backup_eligible: att.backup_eligible,
        backed_up: att.backed_up,
        transports: &transports,
        aaguid: att.aaguid,
        name: &clean_name,
        device_hint: &hint,
    };

    match state
        .db
        .insert_passkey_if_under_limit(&new_pk, MAX_PER_USER as i64, IDLE_DAYS as i32)
        .await
    {
        Ok(Ok(row)) => {
            let detail = json!({ "passkey_id": row.id, "hint": row.device_hint });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "passkey.register",
                        target_type: Some("user"),
                        target_id: Some(sess.user.id),
                        target_name: Some(&row.name),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "지문·얼굴 로그인 기기 등록",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (StatusCode::CREATED, Json(json!({ "ok": true, "passkey": row }))).into_response()
        }
        Ok(Err("limit_reached")) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "등록 가능한 기기 수(5대)가 꽉 찼습니다" })),
        )
            .into_response(),
        Ok(Err(_)) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "이 기기는 이미 등록되어 있습니다" })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("insert passkey failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

pub async fn delete_me_passkey(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<i64>,
) -> Response {
    let sess = match require_gated_api_session(&state, &ctx, &headers, "DELETE /api/me/passkeys/{id}", true).await {
        Ok(s) => s,
        Err(res) => return res,
    };
    if id < 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "요청 값이 올바르지 않습니다" })),
        )
            .into_response();
    }
    match state
        .db
        .revoke_user_passkey(id, sess.user.id, sess.user.id, "self")
        .await
    {
        Ok(true) => {
            let remaining = state
                .db
                .count_active_passkeys(sess.user.id)
                .await
                .unwrap_or(0);
            let detail = json!({ "passkey_id": id });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "passkey.revoke",
                        target_type: Some("user"),
                        target_id: Some(sess.user.id),
                        target_name: Some(&sess.user.username),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "지문·얼굴 로그인 기기 해제",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "remaining": remaining })),
            )
                .into_response()
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "대상을 찾을 수 없습니다" })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!("revoke passkey failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}

pub async fn post_reauth_passkey_options(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "로그인이 필요합니다" })),
        )
            .into_response();
    };
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "POST /api/me/reauth/passkey/options", false, false).await {
        return blocked;
    }
    let _ = check_consent_gate(&state, &ctx, &sess, "POST /api/me/reauth", false, None).await;
    let cfg = match require_passkey_config(&state).await {
        Ok(c) => c,
        Err(res) => return res,
    };

    let creds = state
        .db
        .list_live_passkey_credentials(sess.user.id, IDLE_DAYS as i32)
        .await
        .unwrap_or_default();
    if creds.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "등록된 지문·얼굴 로그인이 없습니다" })),
        )
            .into_response();
    }

    let challenge = random_32();
    let ch_hash = sha256_hex(&challenge);
    if let Err(e) = state
        .db
        .issue_passkey_challenge(
            &ch_hash,
            "reauth",
            Some(sess.user.id),
            Some(&sess.session_id),
            None,
            CEREMONY_TTL as i32,
        )
        .await
    {
        tracing::error!("issue reauth passkey challenge failed: {e}");
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "서버 오류" })),
        )
            .into_response();
    }

    let allow: Vec<serde_json::Value> = creds
        .into_iter()
        .map(|(cid, tr)| json!({ "type": "public-key", "id": b64u_encode(&cid), "transports": tr }))
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "publicKey": {
                "challenge": b64u_encode(&challenge),
                "rpId": cfg.rp_id,
                "timeout": CEREMONY_TIMEOUT_MS,
                "userVerification": "required",
                "allowCredentials": allow
            }
        })),
    )
        .into_response()
}

pub async fn post_reauth_passkey(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Json(payload): Json<AssertionRequest>,
) -> Response {
    let Some(sess) = resolve_session_with_ip(&state, &headers, ctx.client_ip.as_deref()).await else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "로그인이 필요합니다" })),
        )
            .into_response();
    };
    if !verify_csrf_header(&headers, &sess.session_id, &state.config.app_secret) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "요청 검증에 실패했습니다" })),
        )
            .into_response();
    }
    if let Some(blocked) = check_forced_gate(&state, &ctx, &sess, "POST /api/me/reauth/passkey", false, false).await {
        return blocked;
    }
    let cfg = match require_passkey_config(&state).await {
        Ok(c) => c,
        Err(res) => return res,
    };

    if payload.kind != "public-key" {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }
    let _ = &payload.authenticator_attachment;
    let (Ok(id_bytes), Ok(raw_id), Ok(client_data_raw), Ok(auth_data_raw), Ok(sig_raw)) = (
        b64u_decode(&payload.id),
        b64u_decode(&payload.raw_id),
        b64u_decode(&payload.client_data_json),
        b64u_decode(&payload.authenticator_data),
        b64u_decode(&payload.signature),
    ) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    };
    if id_bytes != raw_id
        || raw_id.len() < 16
        || raw_id.len() > MAX_CREDENTIAL_ID
        || client_data_raw.len() > MAX_CLIENT_DATA
        || sig_raw.len() > MAX_SIGNATURE
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }

    let Ok(cd_json) = serde_json::from_slice::<webauthn::ClientData>(&client_data_raw) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    };
    let Ok(ch_bytes) = b64u_decode(&cd_json.challenge) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    };
    if ch_bytes.len() != 32 {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }
    let ch_hash = sha256_hex(&ch_bytes);
    let consumed = state
        .db
        .consume_passkey_session_challenge(&ch_hash, "reauth", sess.user.id, &sess.session_id)
        .await
        .unwrap_or(false);
    if !consumed
        || parse_client_data(&client_data_raw, "webauthn.get", &cd_json.challenge, &cfg.origins).is_err()
    {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }

    let Ok(parsed_ad) = parse_auth_data(&auth_data_raw) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    };
    if !verify_rp_id_hash(&parsed_ad, &cfg.rp_id) || !parsed_ad.up || !parsed_ad.uv {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }

    let Ok(Some(cred)) = state
        .db
        .find_live_passkey_by_credential_id(&raw_id, IDLE_DAYS as i32)
        .await
    else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    };
    if cred.user_id != sess.user.id {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }
    if let Some(ref uh) = payload.user_handle {
        if !uh.is_empty() && b64u_decode(uh).ok().as_deref() != Some(cred.user_handle.as_slice()) {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "재인증 확인에 실패했습니다" })),
            )
                .into_response();
        }
    }
    let new_sc = i64::from(parsed_ad.sign_count);
    let counter_ok = (cred.sign_count == 0 && new_sc == 0) || new_sc > cred.sign_count;
    if !counter_ok || !verify_signature(&cred.public_key, &auth_data_raw, &client_data_raw, &sig_raw) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "재인증 확인에 실패했습니다" })),
        )
            .into_response();
    }

    let _ = state.db.touch_passkey_sign_count(cred.id, new_sc).await;
    match state
        .db
        .set_session_reauth(&sess.session_id, sess.user.id, REAUTH_MINUTES)
        .await
    {
        Ok(until) => {
            let detail = json!({ "via": "passkey", "passkey_id": cred.id });
            let _ = state
                .db
                .insert_audit_log(
                    &AuditInput {
                        request_id: ctx.request_id,
                        actor_id: Some(sess.user.id),
                        actor_name: Some(&sess.user.username),
                        actor_role: Some(&sess.user.role),
                        action: "auth.reauth",
                        target_type: Some("user"),
                        target_id: Some(sess.user.id),
                        target_name: Some(&sess.user.username),
                        access_level: None,
                        result: "allow",
                        reason: None,
                        ip: ctx.client_ip.as_deref(),
                        user_agent: ctx.user_agent.as_deref(),
                        detail: Some(&detail),
                        summary: "패스키로 관리자 재인증 통과",
                    },
                    &state.config.audit_log_file,
                )
                .await;
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "reauth_until": until })),
            )
                .into_response()
        }
        Err(e) => {
            tracing::error!("set_session_reauth failed: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "서버 오류" })),
            )
                .into_response()
        }
    }
}
