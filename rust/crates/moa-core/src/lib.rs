pub mod atlas_collector;
pub mod atlas_connectors;
pub mod atlas_crypto;
pub mod atlas_deliverables;
pub mod atlas_profiler;
pub mod atlas_rag;
pub mod authz;
pub mod config;
pub mod error;
pub mod fetch_guard;
pub mod gemini;
pub mod mhub;
pub mod mhub_briefing;
pub mod search_text;
pub mod security;
pub mod sensitive;
pub mod storage;
pub mod totp;
pub mod upload;
pub mod webauthn;
pub mod webpush;

pub use config::{AppConfig, ConfigError};
pub use error::AppError;

#[derive(Clone, Debug)]
pub struct RequestContext {
    pub request_id: uuid::Uuid,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}
