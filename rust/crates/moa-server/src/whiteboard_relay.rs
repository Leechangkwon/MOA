use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use moa_core::security::constant_time_eq;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::sync::{mpsc, Mutex};

use crate::router::AppState;

type HmacSha256 = Hmac<Sha256>;

const MAX_GLOBAL_CLIENTS: usize = 500;
const MAX_ROOM_CLIENTS: usize = 100;
const MAX_USER_CLIENTS: usize = 20;
const MAX_USED_NONCES: usize = 10_000;
const MAX_MSGS_PER_SEC: usize = 80;
const MAX_BYTES_PER_SEC: usize = 1_048_576;
const MAX_PREVIEW_BYTES: usize = 131_072;
const MAX_PREVIEW_ELEMENTS: usize = 200;
const AUTH_TIMEOUT_SECS: u64 = 5;
const HEARTBEAT_SECS: u64 = 10;

#[derive(Debug, Clone, Deserialize)]
pub struct WhiteboardTicket {
    pub v: i64,
    pub origin: String,
    pub exp: i64,
    pub room: String,
    pub uid: i64,
    pub name: String,
    pub draw: bool,
    pub nonce: String,
}

#[derive(Clone)]
struct RoomPeer {
    tx: mpsc::Sender<RelayOutbound>,
}

enum RelayOutbound {
    Text(String),
    SlowClose,
}

pub struct RelayHub {
    rooms: Mutex<HashMap<String, HashMap<u64, RoomPeer>>>,
    user_conns: Mutex<HashMap<i64, usize>>,
    used_nonces: Mutex<HashMap<String, i64>>,
    total_conns: AtomicU64,
    next_conn_id: AtomicU64,
}

impl Default for RelayHub {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayHub {
    pub fn new() -> Self {
        Self {
            rooms: Mutex::new(HashMap::new()),
            user_conns: Mutex::new(HashMap::new()),
            used_nonces: Mutex::new(HashMap::new()),
            total_conns: AtomicU64::new(0),
            next_conn_id: AtomicU64::new(1),
        }
    }

    async fn check_and_record_nonce(&self, nonce: &str, exp: i64, now: i64) -> Result<(), &'static str> {
        let mut guard = self.used_nonces.lock().await;
        guard.retain(|_, v| *v > now);
        if guard.contains_key(nonce) || guard.len() >= MAX_USED_NONCES {
            return Err("ticket replay");
        }
        guard.insert(nonce.to_string(), exp);
        Ok(())
    }

    async fn join_room(
        &self,
        room_id: &str,
        conn_id: u64,
        uid: i64,
        tx: mpsc::Sender<RelayOutbound>,
    ) -> Result<(), &'static str> {
        let mut rooms = self.rooms.lock().await;
        let mut users = self.user_conns.lock().await;

        let user_count = users.get(&uid).copied().unwrap_or(0);
        if user_count >= MAX_USER_CLIENTS {
            return Err("room full");
        }
        let room_entry = rooms.entry(room_id.to_string()).or_default();
        if room_entry.len() >= MAX_ROOM_CLIENTS {
            return Err("room full");
        }

        room_entry.insert(conn_id, RoomPeer { tx });
        *users.entry(uid).or_insert(0) += 1;
        Ok(())
    }

    async fn leave_room(&self, room_id: &str, conn_id: u64, uid: i64) {
        let mut rooms = self.rooms.lock().await;
        let mut users = self.user_conns.lock().await;

        if let Some(room) = rooms.get_mut(room_id) {
            if room.remove(&conn_id).is_some() {
                if let Some(cnt) = users.get_mut(&uid) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        users.remove(&uid);
                    }
                }
            }
            if room.is_empty() {
                rooms.remove(room_id);
            }
        }
    }

    async fn broadcast(&self, room_id: &str, sender_conn_id: u64, payload: String) {
        let peers: Vec<mpsc::Sender<RelayOutbound>> = {
            let rooms = self.rooms.lock().await;
            let Some(room) = rooms.get(room_id) else {
                return;
            };
            room.iter()
                .filter(|(&cid, _)| cid != sender_conn_id)
                .map(|(_, peer)| peer.tx.clone())
                .collect()
        };

        for tx in peers {
            if let Err(mpsc::error::TrySendError::Full(_)) =
                tx.try_send(RelayOutbound::Text(payload.clone()))
            {
                let _ = tx.try_send(RelayOutbound::SlowClose);
            }
        }
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn is_lower_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
}

fn is_nonce_hex32(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn verify_ticket(
    ticket: &str,
    secret: &str,
    expected_origin: &str,
    now: i64,
) -> Result<WhiteboardTicket, &'static str> {
    if secret.len() < 32 {
        return Err("config");
    }
    if ticket.len() > 2048 {
        return Err("ticket");
    }
    let mut parts = ticket.split('.');
    let Some(encoded) = parts.next() else {
        return Err("ticket");
    };
    let Some(signature) = parts.next() else {
        return Err("ticket");
    };
    if parts.next().is_some() {
        return Err("ticket");
    }
    if encoded.is_empty()
        || !encoded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("ticket");
    }
    if signature.len() != 64
        || !signature
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("ticket");
    }

    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| "ticket")?;
    mac.update(encoded.as_bytes());
    let expected_sig = hex::encode(mac.finalize().into_bytes());
    if !constant_time_eq(&expected_sig, signature) {
        return Err("ticket");
    }

    let decoded = URL_SAFE_NO_PAD
        .decode(encoded.as_bytes())
        .map_err(|_| "ticket")?;
    let payload: WhiteboardTicket = serde_json::from_slice(&decoded).map_err(|_| "ticket")?;

    if payload.v != 1
        || payload.origin != expected_origin
        || payload.exp <= now
        || payload.exp > now + 65
        || !is_lower_uuid(&payload.room)
        || payload.uid < 1
        || payload.name.len() > 100
        || !is_nonce_hex32(&payload.nonce)
    {
        return Err("ticket");
    }

    Ok(payload)
}

pub fn origin_matches(headers: &HeaderMap, expected_origin: &str) -> bool {
    headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|o| o == expected_origin)
}

pub async fn whiteboard_relay_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(secret) = state.config.whiteboard_relay_secret.clone() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "Whiteboard relay unavailable").into_response();
    };
    if secret.len() < 32 {
        return (StatusCode::SERVICE_UNAVAILABLE, "Whiteboard relay unavailable").into_response();
    }

    let expected_origin = state.config.app_url.clone();
    if !origin_matches(&headers, &expected_origin) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }

    if state.relay_hub.total_conns.load(Ordering::Relaxed) >= MAX_GLOBAL_CLIENTS as u64 {
        return (StatusCode::SERVICE_UNAVAILABLE, "Relay busy").into_response();
    }

    let hub = state.relay_hub.clone();
    ws.max_message_size(262_144)
        .max_frame_size(262_144)
        .on_upgrade(move |socket| handle_ws(socket, hub, secret, expected_origin))
}

#[derive(Serialize)]
struct ReadyMsg {
    #[serde(rename = "type")]
    msg_type: &'static str,
    uid: i64,
    expires_at: i64,
}

async fn close_ws(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn handle_ws(
    mut socket: WebSocket,
    hub: Arc<RelayHub>,
    secret: String,
    expected_origin: String,
) {
    hub.total_conns.fetch_add(1, Ordering::Relaxed);
    let conn_id = hub.next_conn_id.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::channel::<RelayOutbound>(128);

    let mut identity: Option<WhiteboardTicket> = None;
    let mut window_at = Instant::now();
    let mut msg_count: usize = 0;
    let mut byte_count: usize = 0;

    let auth_deadline = tokio::time::sleep(Duration::from_secs(AUTH_TIMEOUT_SECS));
    tokio::pin!(auth_deadline);
    let mut heartbeat = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECS));
    heartbeat.tick().await;

    loop {
        tokio::select! {
            _ = &mut auth_deadline, if identity.is_none() => {
                close_ws(&mut socket, 1008, "Authentication required").await;
                break;
            }
            _ = heartbeat.tick() => {
                if let Some(ref id) = identity {
                    if id.exp <= now_unix() {
                        close_ws(&mut socket, 1008, "Ticket expired").await;
                        break;
                    }
                }
                if socket.send(Message::Ping(vec![].into())).await.is_err() {
                    break;
                }
            }
            out = rx.recv() => {
                match out {
                    Some(RelayOutbound::Text(txt)) => {
                        if socket.send(Message::Text(txt.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(RelayOutbound::SlowClose) => {
                        close_ws(&mut socket, 1013, "Slow consumer").await;
                        break;
                    }
                    None => break,
                }
            }
            incoming = socket.recv() => {
                let Some(Ok(msg)) = incoming else {
                    break;
                };
                match msg {
                    Message::Close(_) => break,
                    Message::Ping(p) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    Message::Pong(_) => {}
                    Message::Binary(_) => {
                        close_ws(&mut socket, 1008, "Invalid message").await;
                        break;
                    }
                    Message::Text(txt) => {
                        let now_inst = Instant::now();
                        if now_inst.duration_since(window_at) >= Duration::from_secs(1) {
                            window_at = now_inst;
                            msg_count = 0;
                            byte_count = 0;
                        }
                        msg_count += 1;
                        byte_count += txt.len();
                        if msg_count > MAX_MSGS_PER_SEC || byte_count > MAX_BYTES_PER_SEC {
                            close_ws(&mut socket, 1008, "Invalid message").await;
                            break;
                        }

                        if let Err(reason) = process_text_message(
                            &txt,
                            conn_id,
                            &hub,
                            &secret,
                            &expected_origin,
                            &tx,
                            &mut identity,
                            &mut socket,
                        ).await {
                            close_ws(&mut socket, 1008, reason).await;
                            break;
                        }
                    }
                }
            }
        }
    }

    if let Some(id) = identity {
        hub.leave_room(&id.room, conn_id, id.uid).await;
    }
    hub.total_conns.fetch_sub(1, Ordering::Relaxed);
}

#[allow(clippy::too_many_arguments)]
async fn process_text_message(
    txt: &str,
    conn_id: u64,
    hub: &Arc<RelayHub>,
    secret: &str,
    expected_origin: &str,
    tx: &mpsc::Sender<RelayOutbound>,
    identity: &mut Option<WhiteboardTicket>,
    socket: &mut WebSocket,
) -> Result<(), &'static str> {
    let val: serde_json::Value = serde_json::from_str(txt).map_err(|_| "Invalid message")?;
    let msg_type = val
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or("Invalid message")?;

    if identity.is_none() || msg_type == "auth" {
        if msg_type != "auth" {
            return Err("Invalid message");
        }
        let ticket = val
            .get("ticket")
            .and_then(|v| v.as_str())
            .ok_or("Invalid message")?;
        let now = now_unix();
        let next = verify_ticket(ticket, secret, expected_origin, now).map_err(|_| "Invalid message")?;

        if let Some(ref cur) = identity {
            if next.uid != cur.uid || next.room != cur.room {
                return Err("Invalid message");
            }
        }

        hub.check_and_record_nonce(&next.nonce, next.exp, now)
            .await
            .map_err(|_| "Invalid message")?;

        if identity.is_none() {
            hub.join_room(&next.room, conn_id, next.uid, tx.clone())
                .await
                .map_err(|_| "Invalid message")?;
        }

        let ready = ReadyMsg {
            msg_type: "ready",
            uid: next.uid,
            expires_at: next.exp,
        };
        *identity = Some(next);
        if let Ok(ready_json) = serde_json::to_string(&ready) {
            let _ = socket.send(Message::Text(ready_json.into())).await;
        }
        return Ok(());
    }

    let id = identity.as_ref().ok_or("Invalid message")?;
    if id.exp <= now_unix() {
        return Err("Ticket expired");
    }

    if !matches!(msg_type, "pointer" | "preview" | "committed") {
        return Err("Invalid message");
    }
    if !id.draw && msg_type != "pointer" {
        return Err("Invalid message");
    }

    let mut out = serde_json::Map::new();
    out.insert("type".into(), serde_json::Value::String(msg_type.to_string()));
    out.insert("uid".into(), serde_json::json!(id.uid));
    out.insert("name".into(), serde_json::Value::String(id.name.clone()));

    match msg_type {
        "pointer" => {
            let x = val.get("x").and_then(|v| v.as_f64()).ok_or("Invalid message")?;
            let y = val.get("y").and_then(|v| v.as_f64()).ok_or("Invalid message")?;
            if !x.is_finite() || !y.is_finite() || x.abs() > 1e7 || y.abs() > 1e7 {
                return Err("Invalid message");
            }
            let button = match val.get("button").and_then(|v| v.as_str()) {
                Some("down") => "down",
                _ => "up",
            };
            out.insert("x".into(), serde_json::json!(x));
            out.insert("y".into(), serde_json::json!(y));
            out.insert("button".into(), serde_json::json!(button));
        }
        "committed" => {
            let seq = val
                .get("seq")
                .and_then(|v| v.as_i64())
                .filter(|&s| s >= 0)
                .ok_or("Invalid message")?;
            out.insert("seq".into(), serde_json::json!(seq));
        }
        "preview" => {
            if txt.len() > MAX_PREVIEW_BYTES {
                return Err("Invalid message");
            }
            let elements = val
                .get("elements")
                .and_then(|v| v.as_array())
                .filter(|arr| arr.len() <= MAX_PREVIEW_ELEMENTS)
                .ok_or("Invalid message")?;
            out.insert("elements".into(), serde_json::Value::Array(elements.clone()));
            if let Some(sent_at) = val.get("sent_at").and_then(|v| v.as_i64()) {
                if (0..10_000_000_000_000).contains(&sent_at) {
                    out.insert("sent_at".into(), serde_json::json!(sent_at));
                }
            }
        }
        _ => return Err("Invalid message"),
    }

    if let Ok(text) = serde_json::to_string(&serde_json::Value::Object(out)) {
        hub.broadcast(&id.room, conn_id, text).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign_ticket(payload_json: &serde_json::Value, secret: &str) -> String {
        let encoded = URL_SAFE_NO_PAD.encode(payload_json.to_string().as_bytes());
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(encoded.as_bytes());
        let sig = hex::encode(mac.finalize().into_bytes());
        format!("{encoded}.{sig}")
    }

    #[test]
    fn verifies_valid_ticket_and_rejects_tamper_expiry_or_wrong_origin() {
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef";
        let origin = "https://moa.qaredi.com";
        let now = 1_700_000_000;
        let payload = serde_json::json!({
            "v": 1,
            "origin": origin,
            "exp": now + 30,
            "room": "11111111-2222-4333-8444-555555555555",
            "uid": 7,
            "name": "tester",
            "draw": true,
            "nonce": "0123456789abcdef0123456789abcdef"
        });
        let ticket = sign_ticket(&payload, secret);
        let parsed = verify_ticket(&ticket, secret, origin, now).expect("valid ticket");
        assert_eq!(parsed.uid, 7);
        assert!(parsed.draw);

        assert!(verify_ticket(&ticket, secret, "https://evil.example", now).is_err());
        assert!(verify_ticket(&ticket, secret, origin, now + 31).is_err());

        let tampered = format!("{}0", &ticket[..ticket.len() - 1]);
        assert!(verify_ticket(&tampered, secret, origin, now).is_err());
    }

    #[tokio::test]
    async fn nonce_replay_is_rejected() {
        let hub = RelayHub::new();
        assert!(hub
            .check_and_record_nonce("0123456789abcdef0123456789abcdef", 200, 100)
            .await
            .is_ok());
        assert!(hub
            .check_and_record_nonce("0123456789abcdef0123456789abcdef", 200, 150)
            .await
            .is_err());
        // Expired nonces are evicted when now advances past 200
        assert!(hub
            .check_and_record_nonce("0123456789abcdef0123456789abcdef", 300, 201)
            .await
            .is_ok());
    }
}
