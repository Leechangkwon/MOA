use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{PgPool, Postgres, Transaction};

use crate::authz::{board_of_row, PageRow};

/// Row lock SQL matching `COMMUNITY_PAGE_LOCK_SQL` in `src/community/routes.php`.
pub const COMMUNITY_PAGE_LOCK_SQL: &str =
    "SELECT 1 FROM community.pages WHERE id = $1 FOR NO KEY UPDATE";

/// Anonymous person payload replacing real user identity on anonymous boards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnonPerson {
    pub username: Option<String>,
    pub display_name: String,
    pub anon: bool,
    pub is_me: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct AliasRow {
    user_id: i64,
    alias_no: i32,
}

/// Returns true iff the page belongs to (or is published on) an anonymous board (`board_kind = 'anonymous'`).
/// Matches `community_page_is_anon()` in `src/community/anon_helpers.php`.
pub fn community_page_is_anon(page_row: &PageRow) -> bool {
    board_of_row(page_row).is_some_and(|b| b.board_kind == "anonymous")
}

/// Convenience helper for checking anonymous board status directly from raw fields.
pub fn community_page_is_anon_fields(
    space_kind: Option<&str>,
    space_board_kind: Option<&str>,
    visibility: Option<&str>,
    published_board_id: Option<i64>,
    pub_kind: Option<&str>,
    pub_board_kind: Option<&str>,
) -> bool {
    if space_kind == Some("board") {
        return space_board_kind == Some("anonymous");
    }
    visibility == Some("published")
        && published_board_id.is_some()
        && pub_kind == Some("board")
        && pub_board_kind == Some("anonymous")
}

/// SQL predicate matching `community_anon_page_sql()` in `src/community/anon_helpers.php`.
/// Assumes table aliases `p` (`community.pages`) and `s` (`community.spaces`).
pub fn community_anon_page_sql() -> &'static str {
    "((s.kind = 'board' AND s.board_kind = 'anonymous') OR (p.visibility = 'published' AND EXISTS (\
     SELECT 1 FROM community.spaces anon_pb \
      WHERE anon_pb.id = p.published_board_id AND anon_pb.kind = 'board' AND anon_pb.board_kind = 'anonymous')))"
}

/// Formats the anonymous display label (`글쓴이` · `익명N` · `익명`).
/// Matches `community_anon_label()`.
pub fn community_anon_label(is_writer: bool, alias_no: Option<i32>) -> String {
    if is_writer {
        return "글쓴이".to_string();
    }
    match alias_no {
        Some(n) if n > 0 => format!("익명{n}"),
        _ => "익명".to_string(),
    }
}

/// Alias for `community_anon_label()` for display-name callers.
pub fn community_anon_display_name(is_writer: bool, alias_no: Option<i32>) -> String {
    community_anon_label(is_writer, alias_no)
}

/// Looks up a single user's alias number on an anonymous board page (`SELECT` only).
pub async fn community_anon_alias_lookup(
    pool: &PgPool,
    page_id: i64,
    user_id: i64,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar::<_, i32>(
        "SELECT alias_no FROM community.anon_aliases WHERE page_id = $1 AND user_id = $2",
    )
    .bind(page_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Fetches a `user_id -> label` map for a page in a single query (`N+1`-free).
/// Matches `community_anon_label_map()`.
pub async fn community_anon_label_map(
    pool: &PgPool,
    page_id: i64,
    author_id: i64,
    user_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(user_ids.len());
    for &uid in user_ids {
        if seen.insert(uid) {
            ids.push(uid);
        }
    }

    let mut map = HashMap::with_capacity(ids.len());
    let mut others = Vec::new();
    for uid in ids {
        map.insert(uid, community_anon_label(uid == author_id, None));
        if uid != author_id {
            others.push(uid);
        }
    }

    if others.is_empty() {
        return Ok(map);
    }

    let rows = sqlx::query_as::<_, AliasRow>(
        "SELECT user_id, alias_no FROM community.anon_aliases \
         WHERE page_id = $1 AND user_id = ANY($2)",
    )
    .bind(page_id)
    .bind(&others)
    .fetch_all(pool)
    .await?;

    for r in rows {
        map.insert(r.user_id, community_anon_label(false, Some(r.alias_no)));
    }
    Ok(map)
}

/// Builds an `AnonPerson` using a preloaded label map (zero DB queries).
pub fn community_anon_person_from_map(
    author_id: i64,
    user_id: Option<i64>,
    viewer_id: i64,
    map: &HashMap<i64, String>,
) -> Option<AnonPerson> {
    let uid = user_id?;
    let display_name = map
        .get(&uid)
        .cloned()
        .unwrap_or_else(|| community_anon_label(uid == author_id, None));
    Some(AnonPerson {
        username: None,
        display_name,
        anon: true,
        is_me: uid == viewer_id,
    })
}

/// Builds an `AnonPerson` for a user on an anonymous board page, using `map` if provided or querying the DB.
/// Matches `community_anon_person()`.
pub async fn community_anon_person(
    pool: &PgPool,
    page_id: i64,
    author_id: i64,
    user_id: Option<i64>,
    viewer_id: i64,
    map: Option<&HashMap<i64, String>>,
) -> Result<Option<AnonPerson>, sqlx::Error> {
    let Some(uid) = user_id else {
        return Ok(None);
    };
    if let Some(m) = map {
        return Ok(community_anon_person_from_map(
            author_id,
            Some(uid),
            viewer_id,
            m,
        ));
    }
    let loaded = community_anon_label_map(pool, page_id, author_id, &[uid]).await?;
    Ok(community_anon_person_from_map(
        author_id,
        Some(uid),
        viewer_id,
        &loaded,
    ))
}

/// Assigns an alias inside an active transaction (`SELECT` + `INSERT ... ON CONFLICT DO NOTHING` only,
/// matching `tbox_app` `ar` grants on `community.anon_aliases`).
pub async fn community_anon_assign_alias_tx(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    author_id: i64,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    if user_id == author_id {
        sqlx::query(
            "INSERT INTO community.anon_aliases (page_id, user_id, alias_no) \
             VALUES ($1, $2, 0) ON CONFLICT DO NOTHING",
        )
        .bind(page_id)
        .bind(user_id)
        .execute(&mut **tx)
        .await?;
        return Ok(());
    }

    sqlx::query(COMMUNITY_PAGE_LOCK_SQL)
        .bind(page_id)
        .execute(&mut **tx)
        .await?;

    sqlx::query(
        "INSERT INTO community.anon_aliases (page_id, user_id, alias_no) \
         SELECT $1, $2, coalesce(max(a.alias_no), 0) + 1 \
           FROM community.anon_aliases a \
          WHERE a.page_id = $1 \
         ON CONFLICT (page_id, user_id) DO NOTHING",
    )
    .bind(page_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;

    Ok(())
}

/// Assigns an alias using `&PgPool`, opening a short transaction when locking the page row for commenters.
/// Matches `community_anon_assign_alias()`.
pub async fn community_anon_assign_alias(
    pool: &PgPool,
    page_id: i64,
    author_id: i64,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    if user_id == author_id {
        sqlx::query(
            "INSERT INTO community.anon_aliases (page_id, user_id, alias_no) \
             VALUES ($1, $2, 0) ON CONFLICT DO NOTHING",
        )
        .bind(page_id)
        .bind(user_id)
        .execute(pool)
        .await?;
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    community_anon_assign_alias_tx(&mut tx, page_id, author_id, user_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Checks whether a string is one of the allowed anonymous display labels
/// (`글쓴이`, `익명`, `익명N`, `관리자`, `익명게시판`, `익명(익명게시판)`).
pub fn is_anon_label_str(s: &str) -> bool {
    if matches!(
        s,
        "글쓴이" | "관리자" | "익명게시판" | "익명(익명게시판)"
    ) {
        return true;
    }
    if let Some(rest) = s.strip_prefix("익명") {
        return rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Matches `community_anon_is_label()` in `src/community/anon_helpers.php`.
pub fn community_anon_is_label(value: &Value) -> bool {
    value.as_str().is_some_and(is_anon_label_str)
}

const PERSON_KEYS: [&str; 18] = [
    "by",
    "by_display_name",
    "author",
    "author_id",
    "author_name",
    "author_display_name",
    "last_edited_by",
    "last_edited_by_name",
    "last_edited_by_display_name",
    "writer",
    "accepted_by",
    "decided_by",
    "actor",
    "actor_id",
    "actor_name",
    "actor_display_name",
    "from_display_name",
    "to_display_name",
];

const SCRUB_NULL_KEYS: [&str; 4] = ["owner", "verify", "granted_by", "verified_by"];
const SCRUB_SKIP_SUBTREES: [&str; 3] = ["doc", "values", "properties"];

/// Safety-net recursive scrub over response JSON payloads for anonymous board pages.
/// Matches `community_anon_scrub()` in `src/community/anon_helpers.php`.
pub fn community_anon_scrub(payload: Value) -> Value {
    match payload {
        Value::Array(arr) => Value::Array(arr.into_iter().map(community_anon_scrub).collect()),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, value) in map {
                if key == "username" {
                    out.insert(key, Value::Null);
                } else if key == "editors" {
                    out.insert(key, Value::Array(Vec::new()));
                } else if SCRUB_NULL_KEYS.contains(&key.as_str())
                    || key.starts_with("space_owner")
                {
                    out.insert(key, Value::Null);
                } else if PERSON_KEYS.contains(&key.as_str()) {
                    let is_anon_obj = value
                        .as_object()
                        .and_then(|o| o.get("anon"))
                        .and_then(Value::as_bool)
                        == Some(true);
                    if is_anon_obj {
                        out.insert(key, community_anon_scrub(value));
                    } else if !community_anon_is_label(&value) {
                        out.insert(key, Value::Null);
                    } else {
                        out.insert(key, value);
                    }
                } else if (value.is_array() || value.is_object())
                    && !SCRUB_SKIP_SUBTREES.contains(&key.as_str())
                {
                    out.insert(key, community_anon_scrub(value));
                } else {
                    out.insert(key, value);
                }
            }
            Value::Object(out)
        }
        other => other,
    }
}

/// Appends `"anon_board": true` to audit detail when the target page is on an anonymous board.
/// Matches `community_anon_audit_detail()` in `src/community/anon_helpers.php`.
pub fn community_anon_audit_detail(
    page_row: &PageRow,
    mut detail: Map<String, Value>,
) -> Map<String, Value> {
    if community_page_is_anon(page_row) && !detail.contains_key("anon_board") {
        detail.insert("anon_board".to_string(), Value::Bool(true));
    }
    detail
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn anon_labels_match_php() {
        assert_eq!(community_anon_label(true, None), "글쓴이");
        assert_eq!(community_anon_label(true, Some(3)), "글쓴이");
        assert_eq!(community_anon_label(false, Some(1)), "익명1");
        assert_eq!(community_anon_label(false, Some(42)), "익명42");
        assert_eq!(community_anon_label(false, Some(0)), "익명");
        assert_eq!(community_anon_label(false, None), "익명");
        assert_eq!(community_anon_display_name(false, Some(2)), "익명2");
    }

    #[test]
    fn label_whitelist_validation() {
        assert!(is_anon_label_str("글쓴이"));
        assert!(is_anon_label_str("익명"));
        assert!(is_anon_label_str("익명12"));
        assert!(is_anon_label_str("관리자"));
        assert!(is_anon_label_str("익명게시판"));
        assert!(is_anon_label_str("익명(익명게시판)"));
        assert!(!is_anon_label_str("익명1a"));
        assert!(!is_anon_label_str("홍길동"));
        assert!(!is_anon_label_str(""));
    }

    #[test]
    fn page_is_anon_for_anon_board_and_published_anon_board() {
        let board_row = PageRow {
            space_kind: "board".to_string(),
            space_board_kind: "anonymous".to_string(),
            ..Default::default()
        };
        assert!(community_page_is_anon(&board_row));

        let pub_row = PageRow {
            space_kind: "personal".to_string(),
            visibility: "published".to_string(),
            published_board_id: Some(7),
            pub_kind: Some("board".to_string()),
            pub_board_kind: Some("anonymous".to_string()),
            ..Default::default()
        };
        assert!(community_page_is_anon(&pub_row));

        let normal_row = PageRow {
            space_kind: "board".to_string(),
            space_board_kind: "discussion".to_string(),
            ..Default::default()
        };
        assert!(!community_page_is_anon(&normal_row));
    }

    #[test]
    fn scrub_redacts_identities_while_preserving_doc_and_labels() {
        let input = json!({
            "username": "alice",
            "editors": [{"id": 1, "username": "bob"}],
            "owner": {"id": 2, "username": "carol"},
            "space_owner_name": "carol",
            "author": {"username": "alice", "display_name": "익명1", "anon": true, "is_me": false},
            "author_name": "alice",
            "by_display_name": "글쓴이",
            "doc": {"schema": 1, "blocks": [{"username": "keep_inside_doc"}]},
            "values": {"author": "keep_inside_values"},
            "properties": {"owner": "keep_inside_properties"}
        });

        let scrubbed = community_anon_scrub(input);
        assert_eq!(scrubbed["username"], Value::Null);
        assert_eq!(scrubbed["editors"], json!([]));
        assert_eq!(scrubbed["owner"], Value::Null);
        assert_eq!(scrubbed["space_owner_name"], Value::Null);
        assert_eq!(scrubbed["author"]["username"], Value::Null);
        assert_eq!(scrubbed["author"]["display_name"], "익명1");
        assert_eq!(scrubbed["author_name"], Value::Null);
        assert_eq!(scrubbed["by_display_name"], "글쓴이");
        assert_eq!(
            scrubbed["doc"]["blocks"][0]["username"],
            "keep_inside_doc"
        );
        assert_eq!(scrubbed["values"]["author"], "keep_inside_values");
        assert_eq!(scrubbed["properties"]["owner"], "keep_inside_properties");
    }

    #[test]
    fn audit_detail_marks_anon_board() {
        let anon_row = PageRow {
            space_kind: "board".to_string(),
            space_board_kind: "anonymous".to_string(),
            ..Default::default()
        };
        let mut detail = Map::new();
        detail.insert("granted_by".to_string(), json!("board"));
        let out = community_anon_audit_detail(&anon_row, detail);
        assert_eq!(out.get("anon_board"), Some(&json!(true)));
    }
}
