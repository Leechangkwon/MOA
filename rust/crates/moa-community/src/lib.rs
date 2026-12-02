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
pub mod ai_handlers;
pub mod anon;
pub mod attachments;
pub mod authz;
pub mod automations_handlers;
pub mod board_cursor;
pub mod boards_handlers;
pub mod comments_notify;
pub mod context;
pub mod databases_handlers;
pub mod db_props;
pub mod doc;
pub mod doc_export;
pub mod doc_markdown;
pub mod doc_render;
pub mod favorites_collections;
pub mod forms_handlers;
pub mod guide;
pub mod integrations_handlers;
pub mod memories_handlers;
pub mod moderation_handlers;
pub mod pages_handlers;
pub mod palette;
pub mod portfolios_templates;
pub mod project_rules_handlers;
pub mod publications_handlers;
pub mod save_doc;
pub mod search_handlers;
pub mod shared_sql;
pub mod shares_groups;
pub mod shell_views;
pub mod suggestions;
pub mod travel_cafe_handlers;
pub mod versions_trash;
pub mod whiteboards_handlers;
pub mod work_asana_handlers;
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
        .route("/community/inbox", get(shell_views::inbox_page))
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
        .route("/community/api/my-tasks/sections", get(work_asana_handlers::my_tasks_sections_list).post(work_asana_handlers::my_tasks_sections_create))
        .route("/community/api/my-tasks/sections/{id}", patch(work_asana_handlers::my_tasks_section_patch).delete(work_asana_handlers::my_tasks_section_delete))
        .route("/community/api/my-tasks/placements", patch(work_asana_handlers::my_tasks_placement_patch))
        .route("/community/api/inbox", get(work_asana_handlers::inbox_list))
        .route("/community/api/inbox/archive-read", post(work_asana_handlers::inbox_archive_read))
        .route("/community/api/notifications/{id}", patch(work_asana_handlers::notification_patch))
        .route("/community/api/me/view-prefs", get(work_asana_handlers::view_prefs_get).put(work_asana_handlers::view_prefs_put))
        .route("/community/api/work/home-widgets", get(work_asana_handlers::home_widgets))
        .route("/community/api/work/tasks/bulk", post(work_asana_handlers::work_tasks_bulk))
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
        .route("/community/api/pages/{id}/collaborators/{username}", put(work_asana_handlers::put_collaborator).delete(work_asana_handlers::delete_collaborator))
        .route("/community/api/pages/{id}/projects", post(work_asana_handlers::page_projects_add))
        .route("/community/api/pages/{id}/projects/{db_id}", patch(work_asana_handlers::page_projects_patch).delete(work_asana_handlers::page_projects_delete))
        .route("/community/api/pages/{id}/dependencies", post(work_asana_handlers::page_dependencies_add))
        .route("/community/api/pages/{id}/dependencies/{pred_id}", delete(work_asana_handlers::page_dependencies_delete))
        .route("/community/api/pages/{id}/duplicate", post(work_asana_handlers::page_duplicate))
        .route("/community/api/projects/{id}/messages", get(work_asana_handlers::project_messages_list).post(work_asana_handlers::project_messages_create))
        .route("/community/api/project-messages/{mid}", delete(work_asana_handlers::project_message_delete))
        .route("/community/api/projects/{id}/knowledge", get(work_asana_handlers::project_knowledge))
        .route("/community/api/projects/{id}/baseline", get(work_asana_handlers::project_baseline_get).put(work_asana_handlers::project_baseline_put))
        .route("/community/api/projects/{id}/rules", get(project_rules_handlers::project_rules_list).post(project_rules_handlers::project_rules_create))
        .route("/community/api/projects/{id}/rules/runs", get(project_rules_handlers::project_rule_runs_list))
        .route("/community/api/projects/{id}/rules/{rule_id}", patch(project_rules_handlers::project_rules_update).delete(project_rules_handlers::project_rules_delete))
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
        .route("/community/api/link-previews", get(comments_notify::link_previews_get))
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
        // P5-A: Databases & Forms
        .route("/community/f/{id}/{view}", get(forms_handlers::form_view))
        .route("/community/api/databases", get(databases_handlers::databases_list))
        .route("/community/api/databases/{id}/rows", get(databases_handlers::database_rows))
        .route("/community/api/databases/{id}/schema", patch(databases_handlers::database_schema))
        .route("/community/api/databases/{id}/views", patch(databases_handlers::database_views))
        .route("/community/api/databases/{id}/summary", get(databases_handlers::database_summary))
        .route("/community/api/databases/{id}/chart", get(databases_handlers::database_chart))
        .route("/community/api/pages/{id}/values", patch(databases_handlers::page_values))
        .route("/community/api/forms/{id}/{view}", get(forms_handlers::form_get))
        .route("/community/api/forms/{id}/{view}/submit", post(forms_handlers::form_submit))
        // P5-B: Portfolios, Project Status, Templates, Procedures & Automations
        .route("/community/portfolios/{id}", get(portfolios_templates::portfolio_page))
        .route("/community/procedures", get(workspace_page))
        .route("/community/automations", get(workspace_page))
        .route("/community/admin/community/automations", get(automations_handlers::admin_automations_page))
        .route("/community/api/projects/{id}/status", get(portfolios_templates::project_status_list).post(portfolios_templates::project_status_create))
        .route("/community/api/spaces/{num}/portfolios", get(portfolios_templates::portfolios_space_list))
        .route("/community/api/portfolios", post(portfolios_templates::portfolios_create))
        .route("/community/api/portfolios/{id}", get(portfolios_templates::portfolios_get).patch(portfolios_templates::portfolios_update).delete(portfolios_templates::portfolios_delete))
        .route("/community/api/portfolios/{id}/items", post(portfolios_templates::portfolio_item_add))
        .route("/community/api/portfolios/{id}/items/{project_id}", delete(portfolios_templates::portfolio_item_remove))
        .route("/community/api/templates", get(portfolios_templates::templates_list).post(portfolios_templates::templates_create))
        .route("/community/api/templates/{id}", get(portfolios_templates::templates_get).delete(portfolios_templates::templates_delete))
        .route("/community/api/procedures", get(automations_handlers::procedures_list))
        .route("/community/api/automations", get(automations_handlers::automations_list).post(automations_handlers::automations_create))
        .route("/community/api/automations/{id}", get(automations_handlers::automations_get).patch(automations_handlers::automations_update).delete(automations_handlers::automations_delete))
        .route("/community/api/automations/{id}/dry-run", post(automations_handlers::automations_dry_run))
        .route("/community/api/automations/{id}/run", post(automations_handlers::automations_run))
        .route("/community/api/automations/{id}/runs", get(automations_handlers::automations_runs))
        .route("/community/api/automation-runs/{id}/undo", post(automations_handlers::automation_runs_undo))
        .route("/community/api/admin/automations", get(automations_handlers::automations_admin_list))
        .route("/community/api/admin/automations/{id}/disable", post(automations_handlers::automations_admin_disable))
        // P5-C: Web Publications, Whiteboards & Integrations
        .route("/community/api/me/web-publications", get(publications_handlers::me_web_publications))
        .route("/community/api/admin/web-publications", get(publications_handlers::admin_web_publications))
        .route("/community/api/pages/{id}/web-publish", post(publications_handlers::pages_web_publish_create))
        .route("/community/api/pages/{id}/web-publish/{num}", patch(publications_handlers::pages_web_publish_patch).delete(publications_handlers::pages_web_publish_revoke))
        .route("/community/api/spaces/{num}/web-publish", patch(publications_handlers::space_web_publish_patch))
        .route("/community/pub/{pubtoken}", get(publications_handlers::pub_view_root))
        .route("/community/pub/{pubtoken}/p/{id}", get(publications_handlers::pub_view_page))
        .route("/community/pub/{pubtoken}/form/{viewid}", get(publications_handlers::pub_form_view))
        .route("/community/pub/{pubtoken}/form/{viewid}/submit", post(publications_handlers::pub_form_submit))
        .route("/community/p/{id}/whiteboard", get(whiteboards_handlers::whiteboard_page))
        .route("/community/api/pages/{id}/whiteboard", get(whiteboards_handlers::whiteboard_get).post(whiteboards_handlers::whiteboard_create))
        .route("/community/api/pages/{id}/whiteboard/changes", get(whiteboards_handlers::whiteboard_changes))
        .route("/community/api/pages/{id}/whiteboard/events", get(whiteboards_handlers::whiteboard_events))
        .route("/community/api/pages/{id}/whiteboard/elements", post(whiteboards_handlers::whiteboard_elements_push))
        .route("/community/api/pages/{id}/whiteboard/ticket", post(whiteboards_handlers::whiteboard_ticket))
        .route("/community/api/pages/{id}/whiteboard/confirm", post(whiteboards_handlers::whiteboard_confirm))
        .route("/community/api/pages/{id}/whiteboard/versions", post(whiteboards_handlers::whiteboard_versions_create))
        .route("/community/api/work/whiteboards", get(whiteboards_handlers::work_whiteboards_list))
        .route("/community/api/work/whiteboards/{id}", get(whiteboards_handlers::work_whiteboard_read))
        .route("/community/api/work/whiteboards/{id}/image", get(whiteboards_handlers::work_whiteboard_image))
        .route("/community/api/work/whiteboards/{id}/events", get(whiteboards_handlers::work_whiteboard_events))
        .route("/community/api/work/whiteboards/{id}/minutes", post(whiteboards_handlers::work_whiteboard_minutes))
        .route("/community/integrations", get(integrations_handlers::integrations_page))
        .route("/community/api/me/messenger", get(integrations_handlers::me_messenger_get).put(integrations_handlers::me_messenger_put))
        .route("/community/api/admin/messenger-hooks", get(integrations_handlers::admin_messenger_hooks_list).post(integrations_handlers::admin_messenger_hooks_create))
        .route("/community/api/admin/messenger-hooks/{num}", patch(integrations_handlers::admin_messenger_hooks_patch))
        .route("/community/api/admin/connectors", get(integrations_handlers::admin_connectors_list).post(integrations_handlers::admin_connectors_create))
        .route("/community/api/admin/connectors/{id}", patch(integrations_handlers::admin_connectors_patch))
        .route("/community/api/messenger/gpt", get(integrations_handlers::messenger_gpt_get).post(integrations_handlers::messenger_gpt_post))
        // P6-A: Cafe, Briefing, Travel Plans, Memories & Community AI
        .route("/community/cafe", get(travel_cafe_handlers::cafe_page))
        .route("/community/api/cafe", get(travel_cafe_handlers::cafe_home))
        .route("/community/api/briefing", get(travel_cafe_handlers::briefing_get))
        .route("/community/api/travel-plans", get(travel_cafe_handlers::travel_plans_list).post(travel_cafe_handlers::travel_plans_create))
        .route("/community/api/travel-plans/{id}", get(travel_cafe_handlers::travel_plans_get).patch(travel_cafe_handlers::travel_plans_update).delete(travel_cafe_handlers::travel_plans_delete))
        .route("/community/api/travel-plans/{id}/records", post(travel_cafe_handlers::travel_plans_records_post).delete(travel_cafe_handlers::travel_plans_records_delete))
        .route("/community/memories", get(memories_handlers::memories_page))
        .route("/community/memories/u/{username}", get(memories_handlers::memories_profile_page))
        .route("/community/memories/p/{id}", get(memories_handlers::memories_post_page))
        .route("/community/memories/s/{token}", get(memories_handlers::memories_shared_page))
        .route("/community/memories/s/{token}/feed", get(memories_handlers::memories_shared_feed))
        .route("/community/memories/s/{token}/media/{id}", get(memories_handlers::memories_shared_media))
        .route("/community/api/memories", get(memories_handlers::memories_feed).post(memories_handlers::memories_create))
        .route("/community/api/memories/media", post(memories_handlers::memories_media_upload))
        .route("/community/api/memories/media/{id}", get(memories_handlers::memories_media_get))
        .route("/community/api/memories/links", post(memories_handlers::memories_links_create).delete(memories_handlers::memories_links_delete))
        .route("/community/api/memories/social", get(memories_handlers::memories_social_list))
        .route("/community/api/memories/follow", post(memories_handlers::memories_follow_post).delete(memories_handlers::memories_follow_delete))
        .route("/community/api/memories/preferences", patch(memories_handlers::memories_preferences_patch))
        .route("/community/api/memories/ai", get(memories_handlers::memories_ai_status))
        .route("/community/api/memories/{id}/caption", post(memories_handlers::memories_ai_caption))
        .route("/community/api/memories/{id}", get(memories_handlers::memories_get).patch(memories_handlers::memories_update).delete(memories_handlers::memories_delete))
        .route("/community/api/memories/{id}/like", post(memories_handlers::memories_like_post).delete(memories_handlers::memories_like_delete))
        .route("/community/api/memories/{id}/comments", get(memories_handlers::memories_comments_list).post(memories_handlers::memories_comments_create))
        .route("/community/ai", get(ai_handlers::ai_page))
        .route("/community/api/ai/status", get(ai_handlers::ai_status))
        .route("/community/api/ai/assistant", post(ai_handlers::ai_assistant))
        .route("/community/api/ai/briefing", post(ai_handlers::ai_briefing))
        .route("/community/api/ai/search", post(ai_handlers::ai_search))
        .route("/community/api/ai/transcribe", post(ai_handlers::ai_transcribe))
        .route("/community/api/pages/{id}/ai-permission", get(ai_handlers::ai_permission_get).patch(ai_handlers::ai_permission_update))
        .route("/community/api/pages/{id}/ai-summary", post(ai_handlers::ai_summary))
        .route("/community/api/pages/{id}/ai-insert", post(ai_handlers::ai_insert))
        .route("/community/api/me/ai-log", get(ai_handlers::ai_my_log))
        .route("/community/api/admin/ai/settings", get(ai_handlers::ai_settings_get).patch(ai_handlers::ai_settings_update))
        .route("/community/api/admin/ai/key", post(ai_handlers::ai_key_update))
        .route("/community/api/admin/ai/health", post(ai_handlers::ai_health))
        .route("/community/api/admin/ai-log", get(ai_handlers::ai_admin_log))
        .with_state(state)
}
