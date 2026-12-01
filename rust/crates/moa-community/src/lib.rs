#![recursion_limit = "512"]

use std::sync::Arc;

use axum::extract::{Extension, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{any, delete, get, patch, post, put};
use axum::Router;
use moa_core::{AppConfig, RequestContext};
use moa_db::Database;

pub mod admin_meta_handlers;
pub mod anon;
pub mod attachments;
pub mod authz;
pub mod board_cursor;
pub mod boards_handlers;
pub mod comments_notify;
pub mod context;
pub mod doc;
pub mod doc_export;
pub mod doc_markdown;
pub mod doc_render;
pub mod favorites_collections;
pub mod guide;
pub mod moderation_handlers;
pub mod pages_handlers;
pub mod palette;
pub mod save_doc;
pub mod search_handlers;
pub mod shared_sql;
pub mod shares_groups;
pub mod shell_views;
pub mod suggestions;
pub mod versions_trash;
pub mod work_docs;

use crate::context::{redirect_permanent, require_community, CommunityState};

async fn workspace_page(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    shell_views::home_page(state, ctx, headers, false).await
}

async fn suggestions_page(
    state: State<CommunityState>,
    ctx: Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    shell_views::home_page(state, ctx, headers, true).await
}

async fn today_redirect(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    if let Err(res) = require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /today",
        true,
        false,
        None,
    )
    .await
    {
        return res;
    }
    redirect_permanent("/community/my-tasks")
}

/// Mounts all Milestone P4 Community routes (`/community/**`) onto the Axum router.
pub fn p4_router(db: Database, config: Arc<AppConfig>) -> Router {
    let state = CommunityState { db, config };
    Router::new()
        // HTML Screens & CSS
        .route("/community/", get(shell_views::work_home_page))
        .route("/community/workspace", get(workspace_page))
        .route("/community/today", get(today_redirect))
        .route("/community/my-tasks", get(shell_views::my_tasks_page))
        .route("/community/suggestions", get(suggestions_page))
        .route("/community/p/{id}", get(shell_views::page_view))
        .route("/community/p/{id}/print", get(shell_views::page_print))
        .route("/community/b/{num}", get(boards_handlers::board_view))
        .route("/community/board-requests", get(moderation_handlers::board_requests_page))
        .route("/community/reports", get(moderation_handlers::reports_page))
        .route("/community/palette.css", get(admin_meta_handlers::palette_css))
        // Spaces, Guides, Work Docs, My Tasks
        .route("/community/api/me/space", get(pages_handlers::space_me))
        .route("/community/api/me/draft-key", get(pages_handlers::draft_key))
        .route("/community/api/me/guide", get(pages_handlers::usage_guide_api).patch(pages_handlers::usage_guide_api))
        .route("/community/api/me/journeys", patch(pages_handlers::guide_journeys_api))
        .route("/community/api/me/suggestions", get(suggestions::me_suggestions))
        .route("/community/api/me/favorites", get(favorites_collections::favorites_list).patch(favorites_collections::favorites_reorder))
        .route("/community/api/me/recent", get(favorites_collections::recent_list).delete(favorites_collections::recent_clear))
        .route("/community/api/me/trash", get(versions_trash::trash_list))
        .route("/community/api/spaces", get(pages_handlers::spaces_list))
        .route("/community/api/my-tasks", get(pages_handlers::my_tasks))
        .route("/community/api/work/projects", get(work_docs::work_projects_list))
        .route("/community/api/work/documents", get(work_docs::work_documents_list).post(work_docs::work_document_create))
        .route("/community/api/work/documents/{id}", any(work_docs::work_document))
        // Pages CRUD & Navigation
        .route("/community/api/pages", get(pages_handlers::pages_list).post(pages_handlers::pages_create))
        .route("/community/api/pages/{id}", get(pages_handlers::pages_get).patch(pages_handlers::pages_update).delete(pages_handlers::pages_delete))
        .route("/community/api/pages/{id}/move", patch(pages_handlers::pages_move))
        .route("/community/api/pages/{id}/visibility", patch(pages_handlers::pages_visibility))
        .route("/community/api/pages/{id}/heartbeat", post(pages_handlers::pages_heartbeat))
        .route("/community/api/pages/{id}/export", get(pages_handlers::pages_export))
        .route("/community/api/pages/{id}/properties", patch(pages_handlers::pages_properties))
        .route("/community/api/pages/{id}/assignee-candidates", get(pages_handlers::assignee_candidates))
        .route("/community/api/pages/{id}/restore", post(versions_trash::page_restore))
        .route("/community/api/pages/{id}/favorite", put(favorites_collections::favorite_put).delete(favorites_collections::favorite_delete))
        // Versions & History
        .route("/community/api/pages/{id}/versions", get(versions_trash::versions_list))
        .route("/community/api/pages/{id}/versions/{num}", get(versions_trash::version_get))
        .route("/community/api/pages/{id}/versions/{num}/restore", post(versions_trash::version_restore))
        .route("/community/api/pages/{id}/history", get(versions_trash::history))
        // Attachments
        .route("/community/api/pages/{id}/attachments", get(attachments::attachments_list).post(attachments::attachments_upload))
        .route("/community/api/pages/{id}/attachments/{gid}/raw", get(attachments::attachments_raw))
        .route("/community/api/pages/{id}/attachments/{gid}/download", get(attachments::attachments_download))
        // Suggestions
        .route("/community/api/pages/{id}/suggestions", get(suggestions::suggestions_list).post(suggestions::suggestions_create))
        .route("/community/api/suggestions/{id}", get(suggestions::suggestion_get))
        .route("/community/api/suggestions/{id}/accept", post(suggestions::suggestion_accept))
        .route("/community/api/suggestions/{id}/reject", post(suggestions::suggestion_reject))
        .route("/community/api/suggestions/{id}/withdraw", post(suggestions::suggestion_withdraw))
        // Shares, Groups, Handover
        .route("/community/api/pages/{id}/shares", get(shares_groups::pages_shares_list))
        .route("/community/api/pages/{id}/shares/{username}", put(shares_groups::pages_share_put).delete(shares_groups::pages_share_delete))
        .route("/community/api/pages/{id}/group-shares/{gid}", put(shares_groups::pages_group_share).delete(shares_groups::pages_group_share))
        .route("/community/api/pages/{id}/handover", post(shares_groups::pages_handover))
        .route("/community/api/share-candidates", get(shares_groups::share_candidates))
        .route("/community/api/groups", get(shares_groups::groups_list).post(shares_groups::groups_create))
        .route("/community/api/groups/{id}", get(shares_groups::groups_get).patch(shares_groups::groups_patch).delete(shares_groups::groups_delete))
        // Collections
        .route("/community/api/collections", get(favorites_collections::collections_list).post(favorites_collections::collections_create))
        .route("/community/api/collections/{num}", get(favorites_collections::collections_get).patch(favorites_collections::collections_patch).delete(favorites_collections::collections_delete))
        .route("/community/api/collections/{num}/items/{id}", put(favorites_collections::collection_item_put).delete(favorites_collections::collection_item_delete))
        // Boards, Publish, Hide, Tags
        .route("/community/api/boards", get(boards_handlers::boards_list).post(boards_handlers::boards_create))
        .route("/community/api/boards/{num}", patch(boards_handlers::boards_update))
        .route("/community/api/boards/{num}/pages", get(boards_handlers::board_pages_list).post(boards_handlers::board_pages_create))
        .route("/community/api/boards/{num}/tags", get(boards_handlers::board_tags))
        .route("/community/api/pages/{id}/publish", post(boards_handlers::pages_publish).delete(boards_handlers::pages_unpublish))
        .route("/community/api/pages/{id}/hide", post(boards_handlers::pages_hide_post).delete(boards_handlers::pages_hide_delete))
        .route("/community/api/pages/{id}/tags", put(boards_handlers::pages_tags_put))
        // Comments, Mentions, Notifications, Page Reads
        .route("/community/api/pages/{id}/comments", get(comments_notify::comments_list).post(comments_notify::comments_create))
        .route("/community/api/comments/{id}", patch(comments_notify::comment_update).delete(comments_notify::comment_delete))
        .route("/community/api/comments/{id}/resolve", post(comments_notify::comment_resolve_post).delete(comments_notify::comment_resolve_delete))
        .route("/community/api/comments/{id}/helpful", post(comments_notify::comment_helpful_post).delete(comments_notify::comment_helpful_delete))
        .route("/community/api/comments/{id}/hide", post(comments_notify::comment_hide_post).delete(comments_notify::comment_hide_delete))
        .route("/community/api/mention-candidates", get(comments_notify::mention_candidates))
        .route("/community/api/notifications", get(comments_notify::notifications_list))
        .route("/community/api/notifications/read", post(comments_notify::notifications_read))
        .route("/community/api/pages/{id}/reads", get(comments_notify::page_reads))
        // Search
        .route("/community/api/search", get(search_handlers::search))
        // Moderation: Reports & Board Requests
        .route("/community/api/reports", get(moderation_handlers::reports_list).post(moderation_handlers::reports_create))
        .route("/community/api/reports/{id}/resolve", post(moderation_handlers::report_resolve))
        .route("/community/api/reports/{id}/reveal", post(moderation_handlers::report_reveal))
        .route("/community/api/board-requests", get(moderation_handlers::board_requests_list).post(moderation_handlers::board_requests_create))
        .route("/community/api/board-requests/{id}/decide", post(moderation_handlers::board_request_decide))
        // Palettes, Embed Domains, Popular
        .route("/community/api/palettes", get(admin_meta_handlers::palettes_list).post(admin_meta_handlers::palettes_add))
        .route("/community/api/palettes/{num}", patch(admin_meta_handlers::palettes_update).delete(admin_meta_handlers::palettes_remove))
        .route("/community/api/embed-domains", get(admin_meta_handlers::embed_domains_list).post(admin_meta_handlers::embed_domains_add))
        .route("/community/api/embed-domains/{num}", delete(admin_meta_handlers::embed_domains_remove))
        .route("/community/api/admin/popular", get(admin_meta_handlers::admin_popular))
        .with_state(state)
}
