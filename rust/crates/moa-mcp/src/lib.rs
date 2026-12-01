use std::sync::Arc;

use axum::routing::{any, delete, get, post};
use axum::Router;
use moa_core::AppConfig;
use moa_db::Database;

pub mod oauth;
pub mod rpc;
pub mod tools;

#[derive(Clone)]
pub struct McpState {
    pub db: Database,
    pub config: Arc<AppConfig>,
}

/// Mounts all Milestone P6-B Remote MCP OAuth 2.1 and stateless JSON-RPC 2.0 routes.
pub fn mcp_router(db: Database, config: Arc<AppConfig>) -> Router {
    let state = McpState { db, config };
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(oauth::well_known_protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource",
            get(oauth::well_known_protected_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth::well_known_authorization_server),
        )
        .route("/tbox/oauth/register", post(oauth::oauth_register))
        .route(
            "/tbox/oauth/authorize",
            get(oauth::oauth_authorize_get).post(oauth::oauth_authorize_post),
        )
        .route("/tbox/oauth/token", post(oauth::oauth_token))
        .route("/tbox/oauth/revoke", post(oauth::oauth_revoke))
        .route("/tbox/mcp-connect", get(oauth::mcp_connect_page))
        .route(
            "/tbox/api/mcp/connections",
            get(oauth::mcp_connections_list),
        )
        .route(
            "/tbox/api/mcp/connections/{id}",
            delete(oauth::mcp_connections_delete),
        )
        .route("/mcp", any(rpc::handle_mcp))
        .with_state(state)
}
