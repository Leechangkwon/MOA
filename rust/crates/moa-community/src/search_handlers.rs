use std::collections::HashMap;

use axum::extract::{Extension, Query, State};
use axum::http::{header::RETRY_AFTER, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{FromRow, Postgres, QueryBuilder};
use uuid::Uuid;

use moa_core::search_text::{
    has_word_char, like_pattern, long_enough, query_terms, tsquery, SEARCH_BUSY_MSG,
    SEARCH_SHORT_MSG, SEARCH_TIMEOUT_MSG,
};
use moa_core::RequestContext;

use crate::anon::{community_anon_label, community_page_is_anon_fields};
use crate::boards_handlers::{clean_single_line_text, normalize_tag, sql_error_code};
use crate::context::{json_err, parse_pos_num, require_community, CommunityState};
use crate::shared_sql::{
    community_breadcrumbs_many, community_search_pages_where, effective_share_viewer_id,
    load_user_permissions, push_share_rank_join,
};

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
    pub scope: Option<String>,
    pub space: Option<String>,
    pub tag: Option<String>,
    pub limit: Option<i64>,
}

/// Extracts a short highlighted-window plain-text snippet around the first matched term.
fn snippet_of(plain_text: &str, query: &str, max_chars: usize) -> String {
    let trimmed = plain_text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower_body = trimmed.to_lowercase();
    let terms = query_terms(query);
    let mut hit_byte: Option<usize> = None;
    for t in &terms {
        let tl = t.text.to_lowercase();
        if !tl.is_empty() {
            if let Some(pos) = lower_body.find(&tl) {
                hit_byte = Some(pos);
                break;
            }
        }
    }
    if hit_byte.is_none() && !query.is_empty() {
        hit_byte = lower_body.find(&query.to_lowercase());
    }

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    if chars.len() <= max_chars {
        return trimmed.to_string();
    }

    let start_char_idx = match hit_byte {
        Some(bpos) => {
            let char_pos = chars
                .iter()
                .position(|(idx, _)| *idx >= bpos)
                .unwrap_or(0);
            char_pos.saturating_sub(max_chars / 3)
        }
        None => 0,
    };

    let end_char_idx = (start_char_idx + max_chars).min(chars.len());
    let start_b = chars[start_char_idx].0;
    let end_b = if end_char_idx < chars.len() {
        chars[end_char_idx].0
    } else {
        trimmed.len()
    };

    let mut snippet = String::new();
    if start_char_idx > 0 {
        snippet.push('…');
    }
    snippet.push_str(trimmed[start_b..end_b].trim());
    if end_char_idx < chars.len() {
        snippet.push('…');
    }
    snippet
}

/// Verifies every query term appears in `haystack` (case-insensitive substring recheck for Hangul bigrams).
fn terms_recheck(title: &str, plain: &str, query: &str) -> bool {
    let terms = query_terms(query);
    if terms.is_empty() {
        return true;
    }
    let combined = format!("{}\n{}", title.to_lowercase(), plain.to_lowercase());
    terms.iter().all(|t| combined.contains(&t.text.to_lowercase()))
}

/// `GET /community/api/search` — Full-text & Hangul-bigram search across visible pages and comments.
/// Supports `X-API-Token` (`COMMUNITY_API_TOKEN_ROUTES`) and enforces `community_search_pages_where`
/// (never bypassing ACLs for Admin).
pub async fn search(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/search",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let q = query
        .q
        .as_deref()
        .map(|s| clean_single_line_text(s, 100))
        .unwrap_or_default();
    let scope = match query.scope.as_deref().map(str::trim) {
        Some("pages") => "pages",
        Some("comments") => "comments",
        _ => "all",
    };
    let space_filter = query.space.as_deref().and_then(parse_pos_num);
    let tag_filter = query
        .tag
        .as_deref()
        .and_then(normalize_tag)
        .unwrap_or_default();
    let limit = query.limit.unwrap_or(20).clamp(1, 30);

    if q.is_empty() && tag_filter.is_empty() {
        return (
            StatusCode::OK,
            Json(json!({
                "results": [],
                "comments": [],
                "q": q,
                "search_status": "short",
                "notice": SEARCH_SHORT_MSG,
            })),
        )
            .into_response();
    }

    if !q.is_empty() && !long_enough(&q) {
        return (
            StatusCode::OK,
            Json(json!({
                "results": [],
                "comments": [],
                "q": q,
                "search_status": "short",
                "notice": SEARCH_SHORT_MSG,
            })),
        )
            .into_response();
    }

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "검색에 실패했습니다."),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "검색에 실패했습니다."),
    };

    let lock_key = format!("qaredi.search:{}", session.user.id);
    let acquired: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(&lock_key)
            .fetch_one(&mut *tx)
            .await
            .unwrap_or(false);
    if !acquired {
        let _ = tx.rollback().await;
        let mut resp = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": SEARCH_BUSY_MSG,
                "search_status": "busy",
                "search_message": SEARCH_BUSY_MSG,
            })),
        )
            .into_response();
        resp.headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("1"));
        return resp;
    }

    let _ = sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await;

    let terms = if !q.is_empty() {
        query_terms(&q)
    } else {
        Vec::new()
    };
    let tsq = if !q.is_empty() && has_word_char(&q) {
        tsquery(&terms)
    } else {
        None
    };
    let like = if !q.is_empty() {
        Some(like_pattern(&q))
    } else {
        None
    };

    let mut pages_json: Vec<Value> = Vec::new();
    if matches!(scope, "all" | "pages") {
        #[derive(FromRow)]
        struct PageHit {
            id: i64,
            public_id: Uuid,
            title: String,
            icon: Option<String>,
            plain_text: String,
            visibility: String,
            published_board_id: Option<i64>,
            space_id: i64,
            space_kind: String,
            space_name: String,
            space_board_kind: Option<String>,
            pub_kind: Option<String>,
            pub_board_kind: Option<String>,
            author_id: Option<i64>,
            author_username: Option<String>,
            author_display_name: Option<String>,
            updated_at: DateTime<Utc>,
        }

        let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT p.id, p.public_id, p.title, p.icon, p.plain_text, p.visibility, p.published_board_id, \
                    p.space_id, s.kind AS space_kind, s.name AS space_name, \
                    s.board_kind AS space_board_kind, pb.kind AS pub_kind, \
                    pb.board_kind AS pub_board_kind, p.author_id, \
                    au.username AS author_username, au.display_name AS author_display_name, \
                    p.updated_at \
               FROM community.pages p \
               JOIN community.spaces s ON s.id = p.space_id \
               LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
               LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
               LEFT JOIN public.users au ON au.id = p.author_id ",
        );
        push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
        qb.push(" WHERE p.deleted_at IS NULL AND p.purged_at IS NULL AND ");
        community_search_pages_where(&mut qb, &session.user, &perms);

        if let Some(sid) = space_filter {
            qb.push(" AND (p.space_id = ");
            qb.push_bind(sid);
            qb.push(" OR (p.published_board_id = ");
            qb.push_bind(sid);
            qb.push(" AND p.visibility = 'published'))");
        }
        if !tag_filter.is_empty() {
            qb.push(" AND EXISTS (SELECT 1 FROM community.page_tags pt WHERE pt.page_id = p.id AND pt.tag_norm = lower(");
            qb.push_bind(tag_filter.clone());
            qb.push("))");
        }
        if let Some(ref ts) = tsq {
            qb.push(" AND p.search_tsv @@ to_tsquery('simple', ");
            qb.push_bind(ts.clone());
            qb.push(")");
        } else if let Some(ref lk) = like {
            qb.push(" AND (p.title ILIKE ");
            qb.push_bind(lk.clone());
            qb.push(" ESCAPE '#' OR p.plain_text ILIKE ");
            qb.push_bind(lk.clone());
            qb.push(" ESCAPE '#')");
        }

        if let Some(ref ts) = tsq {
            qb.push(" ORDER BY ts_rank(p.search_tsv, to_tsquery('simple', ");
            qb.push_bind(ts.clone());
            qb.push(")) DESC, p.updated_at DESC LIMIT ");
        } else {
            qb.push(" ORDER BY p.updated_at DESC LIMIT ");
        }
        qb.push_bind(limit * 2);

        let rows = match qb.build_query_as::<PageHit>().fetch_all(&mut *tx).await {
            Ok(r) => r,
            Err(err) => {
                let _ = tx.rollback().await;
                if sql_error_code(&err).as_deref() == Some("57014") {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "results": [],
                            "comments": [],
                            "q": q,
                            "search_status": "timeout",
                            "search_message": SEARCH_TIMEOUT_MSG,
                        })),
                    )
                        .into_response();
                }
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "검색에 실패했습니다.");
            }
        };

        let mut filtered: Vec<PageHit> = rows
            .into_iter()
            .filter(|r| q.is_empty() || terms_recheck(&r.title, &r.plain_text, &q))
            .collect();
        filtered.truncate(limit as usize);

        let page_ids: Vec<i64> = filtered.iter().map(|r| r.id).collect();
        let breadcrumbs = if !page_ids.is_empty() {
            community_breadcrumbs_many(pool, &page_ids, &session.user)
                .await
                .unwrap_or_default()
        } else {
            HashMap::new()
        };

        for r in filtered {
            let _ = (
                &r.space_board_kind,
                &r.visibility,
                &r.published_board_id,
                &r.pub_kind,
                &r.pub_board_kind,
                &r.author_id,
                &r.author_username,
                &r.author_display_name,
                &r.space_id,
                &r.updated_at,
            );
            let path: Vec<Value> = breadcrumbs
                .get(&r.id)
                .map(|list| {
                    list.iter()
                        .filter(|c| c.public_id != r.public_id)
                        .map(|c| json!({ "id": c.public_id.to_string(), "title": c.title }))
                        .collect()
                })
                .unwrap_or_default();
            let in_title = !terms.is_empty()
                && terms
                    .iter()
                    .all(|t| r.title.to_lowercase().contains(&t.text.to_lowercase()));
            pages_json.push(json!({
                "id": r.public_id.to_string(),
                "title": r.title,
                "icon": r.icon,
                "space": { "kind": r.space_kind, "name": r.space_name },
                "path": path,
                "snippet": snippet_of(&r.plain_text, &q, 120),
                "in_title": in_title,
            }));
        }
    }

    let mut comments_json: Vec<Value> = Vec::new();
    if matches!(scope, "all" | "comments") && tag_filter.is_empty() && !q.is_empty() {
        #[derive(FromRow)]
        struct CommentHit {
            comment_public_id: Uuid,
            body: String,
            created_at: DateTime<Utc>,
            author_id: i64,
            author_username: String,
            author_display_name: Option<String>,
            page_public_id: Uuid,
            page_title: String,
            page_icon: Option<String>,
            page_author_id: Option<i64>,
            page_visibility: String,
            published_board_id: Option<i64>,
            space_kind: String,
            space_name: String,
            space_board_kind: Option<String>,
            pub_kind: Option<String>,
            pub_board_kind: Option<String>,
            alias_no: Option<i32>,
        }

        let lk = like.clone().unwrap_or_default();
        let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT c.public_id AS comment_public_id, c.body, c.created_at, c.author_id, \
                    cu.username AS author_username, cu.display_name AS author_display_name, \
                    p.public_id AS page_public_id, p.title AS page_title, p.icon AS page_icon, \
                    p.author_id AS page_author_id, p.visibility AS page_visibility, p.published_board_id, \
                    s.kind AS space_kind, s.name AS space_name, s.board_kind AS space_board_kind, \
                    pb.kind AS pub_kind, pb.board_kind AS pub_board_kind, aa.alias_no \
               FROM community.comments c \
               JOIN community.pages p ON p.id = c.page_id \
               JOIN community.spaces s ON s.id = p.space_id \
               LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
               LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
               JOIN public.users cu ON cu.id = c.author_id \
               LEFT JOIN community.anon_aliases aa ON aa.page_id = p.id AND aa.user_id = c.author_id ",
        );
        push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
        qb.push(
            " WHERE c.deleted_at IS NULL AND c.hidden_at IS NULL \
                AND p.deleted_at IS NULL AND p.purged_at IS NULL AND ",
        );
        community_search_pages_where(&mut qb, &session.user, &perms);
        if let Some(sid) = space_filter {
            qb.push(" AND (p.space_id = ");
            qb.push_bind(sid);
            qb.push(" OR (p.published_board_id = ");
            qb.push_bind(sid);
            qb.push(" AND p.visibility = 'published'))");
        }
        qb.push(" AND c.body ILIKE ");
        qb.push_bind(lk);
        qb.push(" ESCAPE '#' ORDER BY c.created_at DESC LIMIT ");
        qb.push_bind(limit);

        let rows = match qb.build_query_as::<CommentHit>().fetch_all(&mut *tx).await {
            Ok(r) => r,
            Err(err) => {
                let _ = tx.rollback().await;
                if sql_error_code(&err).as_deref() == Some("57014") {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "results": pages_json,
                            "comments": [],
                            "q": q,
                            "search_status": "timeout",
                            "search_message": SEARCH_TIMEOUT_MSG,
                        })),
                    )
                        .into_response();
                }
                return json_err(StatusCode::INTERNAL_SERVER_ERROR, "검색에 실패했습니다.");
            }
        };

        for r in rows {
            let is_anon = community_page_is_anon_fields(
                Some(&r.space_kind),
                r.space_board_kind.as_deref(),
                Some(&r.page_visibility),
                r.published_board_id,
                r.pub_kind.as_deref(),
                r.pub_board_kind.as_deref(),
            );
            let is_me = r.author_id == session.user.id;
            let author_json = if is_anon {
                let is_writer = r.page_author_id == Some(r.author_id);
                json!({
                    "username": Value::Null,
                    "display_name": community_anon_label(is_writer, r.alias_no),
                    "anon": true,
                    "is_me": is_me,
                })
            } else {
                json!({
                    "username": r.author_username,
                    "display_name": r.author_display_name,
                })
            };
            comments_json.push(json!({
                "id": r.comment_public_id.to_string(),
                "page": {
                    "id": r.page_public_id.to_string(),
                    "title": r.page_title,
                    "icon": r.page_icon,
                    "space": { "kind": r.space_kind, "name": r.space_name },
                },
                "author": author_json,
                "snippet": snippet_of(&r.body, &q, 110),
                "created_at": r.created_at.to_rfc3339(),
            }));
        }
    }

    let _ = tx.commit().await;

    (
        StatusCode::OK,
        Json(json!({
            "results": pages_json,
            "comments": comments_json,
            "q": q,
        })),
    )
        .into_response()
}
