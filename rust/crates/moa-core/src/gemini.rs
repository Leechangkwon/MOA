use std::net::SocketAddr;
use std::time::Duration;

use reqwest::redirect::Policy;
use serde_json::{json, Value};

use crate::fetch_guard::{resolve_public_ip, FetchDenied};

const GEMINI_HOST: &str = "generativelanguage.googleapis.com";
const GEMINI_GENERATE_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/models/gemini-3.6-flash:generateContent";
const GEMINI_INTERACTIONS_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/interactions";
const USER_AGENT_MESSENGER: &str = "moa-messenger/1";

/// Validates Google AI API key syntax (`\A[\x21-\x7E]{20,4096}\z`) matching `MemberAi::validKey`.
pub fn valid_gemini_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    (20..=4096).contains(&bytes.len()) && bytes.iter().all(|&b| (0x21..=0x7E).contains(&b))
}

/// Calls `gemini-3.6-flash:generateContent` with pinned public IP resolution and strict bounds.
pub async fn gemini_generate(key: &str, payload: &Value) -> Result<Value, FetchDenied> {
    gemini_request(key, payload, false, false).await
}

/// Calls `gemini-3.6-flash:generateContent` for owner-checked inline photo descriptions (larger body cap).
pub async fn gemini_describe(key: &str, payload: &Value) -> Result<Value, FetchDenied> {
    gemini_request(key, payload, false, true).await
}

/// Calls `gemini-3.1-flash-lite-image` via interactions API matching `Fetch::geminiImage`.
pub async fn gemini_image(key: &str, prompt: &str, aspect: &str) -> Result<Value, FetchDenied> {
    if !matches!(aspect, "1:1" | "16:9" | "9:16") {
        return Err(FetchDenied::new("bad_request"));
    }
    let payload = json!({
        "model": "gemini-3.1-flash-lite-image",
        "input": [{ "type": "text", "text": prompt }],
        "response_format": {
            "type": "image",
            "mime_type": "image/png",
            "aspect_ratio": aspect,
        },
        "store": false,
    });
    gemini_request(key, &payload, true, false).await
}

async fn gemini_request(
    key: &str,
    payload: &Value,
    image: bool,
    photos: bool,
) -> Result<Value, FetchDenied> {
    if !valid_gemini_key(key) {
        return Err(FetchDenied::new("bad_key"));
    }
    let body = serde_json::to_vec(payload).map_err(|_| FetchDenied::new("bad_request"))?;
    let max_body = if photos { 17_825_792 } else { 180_000 };
    if body.len() > max_body {
        return Err(FetchDenied::new("too_large"));
    }

    let ip = resolve_public_ip(GEMINI_HOST).await?;
    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .resolve(GEMINI_HOST, SocketAddr::new(ip, 443))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(55))
        .user_agent(USER_AGENT_MESSENGER)
        .https_only(true)
        .build()
        .map_err(|_| FetchDenied::new("fetch_failed"))?;

    let endpoint = if image {
        GEMINI_INTERACTIONS_URL
    } else {
        GEMINI_GENERATE_URL
    };
    let mut resp = client
        .post(endpoint)
        .header("Content-Type", "application/json")
        .header("x-goog-api-key", key)
        .body(body)
        .send()
        .await
        .map_err(|_| FetchDenied::new("fetch_failed"))?;

    let status = resp.status().as_u16();
    if status != 200 {
        return Err(FetchDenied::with_host(
            "provider_error",
            Some(status),
            GEMINI_HOST,
        ));
    }

    let max_resp = if image { 12_582_912 } else { 524_288 };
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| FetchDenied::new("fetch_failed"))?
    {
        if buf.len().saturating_add(chunk.len()) > max_resp {
            return Err(FetchDenied::new("too_large"));
        }
        buf.extend_from_slice(&chunk);
    }

    let val: Value = serde_json::from_slice(&buf).map_err(|_| FetchDenied::new("bad_response"))?;
    if !val.is_object() {
        return Err(FetchDenied::new("bad_response"));
    }
    Ok(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_validation_matches_member_ai() {
        assert!(!valid_gemini_key("short"));
        assert!(!valid_gemini_key("has space in key string value 123456"));
        assert!(valid_gemini_key("AIzaSyDummyValidKeyFormat1234567890"));
    }

    #[tokio::test]
    async fn invalid_aspect_or_key_fails_before_network() {
        let err = gemini_image("AIzaSyDummyValidKeyFormat1234567890", "hi", "4:3")
            .await
            .unwrap_err();
        assert_eq!(err.reason, "bad_request");
        let err2 = gemini_generate("bad", &json!({})).await.unwrap_err();
        assert_eq!(err2.reason, "bad_key");
    }
}
