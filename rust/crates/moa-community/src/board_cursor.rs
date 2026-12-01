use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Datelike, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use moa_core::security::constant_time_eq;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

const AAD: &str = "qaredi.board.cursor.v1";
const MAX_CURSOR_LEN: usize = 768;
const MAC_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoardSort {
    New,
    Updated,
    Views,
}

impl BoardSort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Updated => "updated",
            Self::Views => "views",
        }
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s {
            "new" => Some(Self::New),
            "updated" => Some(Self::Updated),
            "views" => Some(Self::Views),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorDirection {
    Next,
    Prev,
}

impl CursorDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Next => "next",
            Self::Prev => "prev",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorRow {
    pub id: i64,
    pub views: i32,
    pub posted_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecodedCursor {
    pub board: i64,
    pub sort: String,
    pub filter: String,
    pub direction: String,
    pub keys: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorError {
    BadRequest,
    Internal(&'static str),
}

fn filter_hash(q: &str, tag: &str) -> String {
    let encoded = json!([q, tag]).to_string();
    let mut hasher = Sha256::new();
    hasher.update(encoded.as_bytes());
    hex::encode(hasher.finalize())
}

fn derive_mac_key(app_secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(AAD.as_bytes());
    hasher.update(app_secret.as_bytes());
    hasher.finalize().into()
}

fn sign_payload(app_secret: &str, payload: &[u8]) -> [u8; MAC_LEN] {
    let key = derive_mac_key(app_secret);
    let mut mac = HmacSha256::new_from_slice(&key).expect("HMAC accepts 32-byte key");
    mac.update(AAD.as_bytes());
    mac.update(b":");
    mac.update(payload);
    mac.finalize().into_bytes().into()
}

/// Formats UTC timestamp with microsecond precision matching PHP `Y-m-d\TH:i:s.u+00:00`.
pub fn format_cursor_date(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Micros, false)
        .replace('Z', "+00:00")
}

/// Validates canonical UTC microsecond cursor timestamp (`YYYY-MM-DDTHH:MM:SS.uuuuuu+00:00`).
fn parse_canonical_cursor_date(value: &str) -> Option<DateTime<Utc>> {
    // Expected exact length: "2026-10-14T12:34:56.123456+00:00" = 32 bytes
    if value.len() != 32 || !value.ends_with("+00:00") {
        return None;
    }
    let b = value.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'.' {
        return None;
    }
    let dt = DateTime::parse_from_rfc3339(value).ok()?.with_timezone(&Utc);
    if dt.year() < 1 || format_cursor_date(dt) != value {
        return None;
    }
    Some(dt)
}

fn is_valid_positive_id_str(id: &str) -> bool {
    if id.is_empty() || id.len() > 19 {
        return false;
    }
    let bytes = id.as_bytes();
    if !matches!(bytes[0], b'1'..=b'9') || !bytes[1..].iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    id.parse::<i64>().is_ok_and(|n| n >= 1)
}

/// Encodes and HMAC-SHA256-signs a keyset board cursor (`v1.<base64url>`).
/// Matches `BoardCursor::encode()` structure and validation guarantees.
pub fn encode_cursor(
    app_secret: &str,
    board: i64,
    sort: BoardSort,
    q: &str,
    tag: &str,
    direction: CursorDirection,
    row: &CursorRow,
) -> Result<String, CursorError> {
    if row.id < 1 || row.views < 0 {
        return Err(CursorError::Internal("커서 행 값이 올바르지 않습니다"));
    }
    let keys = match sort {
        BoardSort::Views => vec![
            json!(row.views),
            json!(format_cursor_date(row.posted_at)),
            json!(row.id.to_string()),
        ],
        BoardSort::New => vec![
            json!(format_cursor_date(row.posted_at)),
            json!(row.id.to_string()),
        ],
        BoardSort::Updated => vec![
            json!(format_cursor_date(row.updated_at)),
            json!(row.id.to_string()),
        ],
    };
    let payload = json!({
        "board": board,
        "sort": sort.as_str(),
        "filter": filter_hash(q, tag),
        "direction": direction.as_str(),
        "keys": keys,
    });
    let json_bytes = serde_json::to_vec(&payload)
        .map_err(|_| CursorError::Internal("커서 생성 실패"))?;
    let mac = sign_payload(app_secret, &json_bytes);
    let mut raw = Vec::with_capacity(MAC_LEN + json_bytes.len());
    raw.extend_from_slice(&mac);
    raw.extend_from_slice(&json_bytes);
    let token = format!("v1.{}", URL_SAFE_NO_PAD.encode(&raw));
    if token.len() > MAX_CURSOR_LEN {
        return Err(CursorError::Internal("커서 생성 실패"));
    }
    Ok(token)
}

/// Decodes, verifies HMAC-SHA256, and strictly validates cursor shape, filter hash, and key types.
/// Matches `BoardCursor::decode()`.
pub fn decode_cursor(
    app_secret: &str,
    encoded: Option<&str>,
    board: i64,
    sort: BoardSort,
    q: &str,
    tag: &str,
) -> Result<Option<DecodedCursor>, CursorError> {
    let Some(raw_token) = encoded else {
        return Ok(None);
    };
    if raw_token.len() > MAX_CURSOR_LEN || raw_token.len() < 43 {
        return Err(CursorError::BadRequest);
    }
    let Some(payload_b64) = raw_token.strip_prefix("v1.") else {
        return Err(CursorError::BadRequest);
    };
    if !payload_b64
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(CursorError::BadRequest);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(payload_b64.as_bytes())
        .map_err(|_| CursorError::BadRequest)?;
    if bytes.len() <= MAC_LEN || URL_SAFE_NO_PAD.encode(&bytes) != payload_b64 {
        return Err(CursorError::BadRequest);
    }

    let (mac_bytes, json_bytes) = bytes.split_at(MAC_LEN);
    let expected_mac = sign_payload(app_secret, json_bytes);
    if !constant_time_eq(&hex::encode(mac_bytes), &hex::encode(expected_mac)) {
        return Err(CursorError::BadRequest);
    }

    let value: serde_json::Value =
        serde_json::from_slice(json_bytes).map_err(|_| CursorError::BadRequest)?;
    let obj = value.as_object().ok_or(CursorError::BadRequest)?;
    let keys_order: Vec<&str> = obj.keys().map(String::as_str).collect();
    // Enforce exact expected key set (sorted or insertion order with exact count 5).
    if obj.len() != 5
        || !keys_order.contains(&"board")
        || !keys_order.contains(&"sort")
        || !keys_order.contains(&"filter")
        || !keys_order.contains(&"direction")
        || !keys_order.contains(&"keys")
    {
        return Err(CursorError::BadRequest);
    }

    let dec_board = obj.get("board").and_then(|v| v.as_i64()).ok_or(CursorError::BadRequest)?;
    let dec_sort = obj.get("sort").and_then(|v| v.as_str()).ok_or(CursorError::BadRequest)?;
    let dec_filter = obj.get("filter").and_then(|v| v.as_str()).ok_or(CursorError::BadRequest)?;
    let dec_dir = obj.get("direction").and_then(|v| v.as_str()).ok_or(CursorError::BadRequest)?;
    let dec_keys = obj.get("keys").and_then(|v| v.as_array()).ok_or(CursorError::BadRequest)?;

    if dec_board != board
        || dec_sort != sort.as_str()
        || !constant_time_eq(dec_filter, &filter_hash(q, tag))
        || !matches!(dec_dir, "next" | "prev")
    {
        return Err(CursorError::BadRequest);
    }

    let expected_len = if sort == BoardSort::Views { 3 } else { 2 };
    if dec_keys.len() != expected_len {
        return Err(CursorError::BadRequest);
    }

    if sort == BoardSort::Views {
        let views = dec_keys[0].as_i64().ok_or(CursorError::BadRequest)?;
        if !(0..=2_147_483_647).contains(&views) {
            return Err(CursorError::BadRequest);
        }
    }

    let time_idx = if sort == BoardSort::Views { 1 } else { 0 };
    let id_idx = if sort == BoardSort::Views { 2 } else { 1 };

    let time_str = dec_keys[time_idx]
        .as_str()
        .ok_or(CursorError::BadRequest)?;
    let id_str = dec_keys[id_idx].as_str().ok_or(CursorError::BadRequest)?;

    if !is_valid_positive_id_str(id_str) || parse_canonical_cursor_date(time_str).is_none() {
        return Err(CursorError::BadRequest);
    }

    Ok(Some(DecodedCursor {
        board: dec_board,
        sort: dec_sort.to_string(),
        filter: dec_filter.to_string(),
        direction: dec_dir.to_string(),
        keys: dec_keys.clone(),
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SqlParam {
    BigInt(Option<i64>),
    Int(i32),
    Text(String),
    Bool(bool),
    Timestamptz(String),
}

/// Builds the 2-branch UNION ALL keyset SQL query matching `BoardCursor::sql()`,
/// using `$1..$N` PostgreSQL positional placeholders and typed bind parameters.
pub fn build_board_cursor_sql(
    visible_where: &str,
    board: i64,
    viewer_id: i64,
    sort: BoardSort,
    q: &str,
    tag: &str,
    cursor: Option<&DecodedCursor>,
    limit: i32,
) -> Result<(String, Vec<SqlParam>), CursorError> {
    if !(1..=20).contains(&limit) {
        return Err(CursorError::Internal("게시판 정렬/크기 오류"));
    }

    let mut params: Vec<SqlParam> = Vec::new();
    let mut push_param = |p: SqlParam| -> String {
        params.push(p);
        format!("${}", params.len())
    };

    let direction = match cursor.map(|c| c.direction.as_str()) {
        Some("prev") => "ASC",
        _ => "DESC",
    };
    let op = if direction == "ASC" { ">" } else { "<" };

    let mut branches = Vec::with_capacity(2);
    for branch in [1usize, 2usize] {
        let posted = if branch == 1 {
            "p.created_at"
        } else {
            "p.published_at"
        };
        let field = if sort == BoardSort::Updated {
            "p.updated_at"
        } else {
            posted
        };
        let cols: Vec<&str> = if sort == BoardSort::Views {
            vec!["p.view_count", posted, "p.id"]
        } else {
            vec![field, "p.id"]
        };

        let p_board = push_param(SqlParam::BigInt(Some(board)));
        let scope = if branch == 1 {
            format!("p.space_id = CAST({p_board} AS bigint)")
        } else {
            let p_diff = push_param(SqlParam::BigInt(Some(board)));
            format!(
                "p.published_board_id = CAST({p_board} AS bigint) \
                 AND p.visibility = 'published' \
                 AND p.space_id <> CAST({p_diff} AS bigint)"
            )
        };

        let mut filter = String::new();
        if !q.is_empty() {
            let like = format!(
                "%{}%",
                q.replace('#', "##").replace('%', "#%").replace('_', "#_")
            );
            let p_title = push_param(SqlParam::Text(like.clone()));
            let p_text = push_param(SqlParam::Text(like));
            filter.push_str(&format!(
                " AND (p.title ILIKE {p_title} ESCAPE '#' OR p.plain_text ILIKE {p_text} ESCAPE '#')"
            ));
        }
        if !tag.is_empty() {
            let p_tag = push_param(SqlParam::Text(tag.to_string()));
            filter.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM community.page_tags tf \
                  WHERE tf.page_id=p.id AND tf.tag_norm=lower(CAST({p_tag} AS text)))"
            ));
        }
        if let Some(cur) = cursor {
            let mut slots = Vec::with_capacity(cur.keys.len());
            for (i, val) in cur.keys.iter().enumerate() {
                let is_bigint = i == cols.len() - 1 || (sort == BoardSort::Views && i == 0);
                if is_bigint {
                    let num = if let Some(n) = val.as_i64() {
                        n
                    } else if let Some(s) = val.as_str() {
                        s.parse::<i64>().map_err(|_| CursorError::BadRequest)?
                    } else {
                        return Err(CursorError::BadRequest);
                    };
                    let ph = push_param(SqlParam::BigInt(Some(num)));
                    slots.push(format!("CAST({ph} AS bigint)"));
                } else {
                    let s = val.as_str().ok_or(CursorError::BadRequest)?;
                    let ph = push_param(SqlParam::Timestamptz(s.to_string()));
                    slots.push(format!("CAST({ph} AS timestamptz)"));
                }
            }
            filter.push_str(&format!(
                " AND ({}) {} ({})",
                cols.join(","),
                op,
                slots.join(",")
            ));
        }

        let order = cols
            .iter()
            .map(|c| format!("{c} {direction}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut projection = if sort == BoardSort::Updated {
            "p.updated_at".to_string()
        } else {
            format!("{posted} AS posted_at")
        };
        if sort == BoardSort::Views {
            projection.push_str(", p.view_count AS views");
        }
        branches.push(format!(
            "(SELECT p.id, {projection} \
             FROM community.pages p \
             WHERE {scope} AND p.deleted_at IS NULL AND p.hidden_at IS NULL{filter} \
             ORDER BY {order})"
        ));
    }

    let union = branches.join(" UNION ALL ");
    let outer_cols: Vec<&str> = match sort {
        BoardSort::Views => vec!["h.views", "h.posted_at", "h.id"],
        BoardSort::Updated => vec!["h.updated_at", "h.id"],
        BoardSort::New => vec!["h.posted_at", "h.id"],
    };
    let outer_order = outer_cols
        .iter()
        .map(|c| format!("{c} {direction}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut select = if sort == BoardSort::Updated {
        "h.id, h.updated_at".to_string()
    } else {
        "h.id, h.posted_at".to_string()
    };
    if sort == BoardSort::Views {
        select.push_str(", h.views");
    }

    let mut details = if sort == BoardSort::Views {
        "p.updated_at,".to_string()
    } else {
        "p.view_count AS views,".to_string()
    };
    if sort == BoardSort::New {
        details.push_str("p.updated_at,");
    }
    if sort == BoardSort::Updated {
        let p_ret = push_param(SqlParam::BigInt(Some(board)));
        details.push_str(&format!(
            "CASE WHEN p.space_id=CAST({p_ret} AS bigint) THEN p.created_at ELSE p.published_at END AS posted_at,"
        ));
    }

    let p_writer_me = push_param(SqlParam::BigInt(Some(viewer_id)));
    let p_limit = push_param(SqlParam::Int(limit + 1));

    let sql = format!(
        "SELECT {select}, v.*, \
                (SELECT json_agg(t.tag ORDER BY t.tag_norm) FROM community.page_tags t WHERE t.page_id=h.id) AS tags \
           FROM ({union}) h \
           CROSS JOIN LATERAL ( \
             SELECT {details} \
                    p.public_id,p.title,p.icon,p.visibility,p.created_at,p.resolved,s.kind AS space_kind, \
                    CASE WHEN s.kind='board' THEN au.username ELSE owner.username END AS writer_name, \
                    CASE WHEN s.kind='board' THEN au.display_name ELSE owner.display_name END AS writer_display_name, \
                    s.board_kind AS space_board_kind, p.published_board_id, pb.kind AS pub_kind, pb.board_kind AS pub_board_kind, \
                    (CASE WHEN s.kind='board' THEN p.author_id ELSE s.owner_user_id END) = CAST({p_writer_me} AS bigint) AS writer_is_me, \
                    left(p.plain_text,160) AS excerpt \
               FROM community.pages p \
               JOIN community.spaces s ON s.id=p.space_id \
               LEFT JOIN community.spaces pb ON pb.id=p.published_board_id \
               LEFT JOIN public.users owner ON owner.id=s.owner_user_id \
               LEFT JOIN public.users au ON au.id=p.author_id \
              WHERE p.id=h.id AND {visible_where} \
              OFFSET 0 \
           ) v \
          ORDER BY {outer_order} \
          LIMIT CAST({p_limit} AS int)"
    );

    Ok((sql, params))
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sample_row() -> CursorRow {
        let dt = Utc.with_ymd_and_hms(2026, 10, 14, 9, 30, 15).unwrap();
        CursorRow {
            id: 42,
            views: 123,
            posted_at: dt,
            updated_at: dt,
        }
    }

    #[test]
    fn roundtrip_all_sort_modes() {
        let row = sample_row();
        for sort in [BoardSort::New, BoardSort::Updated, BoardSort::Views] {
            let tok = encode_cursor(SECRET, 5, sort, "회의록", "공지", CursorDirection::Next, &row)
                .expect("encode");
            assert!(tok.starts_with("v1."));
            assert!(tok.len() <= MAX_CURSOR_LEN);

            let dec = decode_cursor(SECRET, Some(&tok), 5, sort, "회의록", "공지")
                .expect("decode")
                .expect("some");
            assert_eq!(dec.board, 5);
            assert_eq!(dec.sort, sort.as_str());
            assert_eq!(dec.direction, "next");
        }
        assert_eq!(
            decode_cursor(SECRET, None, 5, BoardSort::New, "", "").unwrap(),
            None
        );
    }

    #[test]
    fn rejects_tampered_mismatched_or_malformed_cursors() {
        let row = sample_row();
        let tok = encode_cursor(SECRET, 5, BoardSort::New, "q", "t", CursorDirection::Prev, &row)
            .unwrap();

        // Wrong board / sort / filter / secret
        assert!(decode_cursor(SECRET, Some(&tok), 6, BoardSort::New, "q", "t").is_err());
        assert!(decode_cursor(SECRET, Some(&tok), 5, BoardSort::Updated, "q", "t").is_err());
        assert!(decode_cursor(SECRET, Some(&tok), 5, BoardSort::New, "q2", "t").is_err());
        assert!(decode_cursor("wrong-secret-0123456789abcdef0123456789", Some(&tok), 5, BoardSort::New, "q", "t").is_err());

        // Tamper payload character
        let mut chars: Vec<char> = tok.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'A' { 'B' } else { 'A' };
        let tampered: String = chars.into_iter().collect();
        assert!(decode_cursor(SECRET, Some(&tampered), 5, BoardSort::New, "q", "t").is_err());

        // Bad prefix / oversized / padding
        assert!(decode_cursor(SECRET, Some("v2.abc"), 5, BoardSort::New, "q", "t").is_err());
        assert!(decode_cursor(SECRET, Some(&format!("{tok}=")), 5, BoardSort::New, "q", "t").is_err());
    }

    #[test]
    fn builds_keyset_sql_and_rejects_bad_limit() {
        let row = sample_row();
        let tok = encode_cursor(SECRET, 3, BoardSort::Views, "50%", "dev", CursorDirection::Next, &row).unwrap();
        let dec = decode_cursor(SECRET, Some(&tok), 3, BoardSort::Views, "50%", "dev").unwrap().unwrap();
        let (sql, params) = build_board_cursor_sql("TRUE", 3, 99, BoardSort::Views, "50%", "dev", Some(&dec), 20).unwrap();
        assert!(sql.contains("UNION ALL"));
        assert!(sql.contains("p.view_count,p.created_at,p.id"));
        assert!(sql.contains("ESCAPE '#'"));
        assert!(!params.is_empty());
        assert!(build_board_cursor_sql("TRUE", 3, 99, BoardSort::New, "", "", None, 21).is_err());
    }
}
