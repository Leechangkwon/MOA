pub mod access;
pub mod admin;
pub mod atlas;
pub mod audit;
pub mod auth;
pub mod consents;
pub mod files;
pub mod mhub;
pub mod models;
pub mod p3;
pub mod passkeys;
pub mod push;
pub mod review;
pub mod sql;
pub mod tokens;

use std::time::Duration;

use moa_core::AppConfig;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::PgPool;

pub fn is_unique_violation(err: &sqlx::Error) -> bool {
    matches!(
        err,
        sqlx::Error::Database(db_err) if db_err.code().as_deref() == Some("23505")
    )
}

#[derive(Clone, Debug)]
pub struct Database {
    pool: PgPool,
    perm_pool: Option<PgPool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthState {
    Ok,
    ConnectFailed,
    QueryFailed,
}

impl Database {
    /// Creates a lazy PostgreSQL pool (matches `src/bootstrap.php` lazy connection semantics).
    /// Public routes and health endpoints remain responsive even if PostgreSQL is temporarily down.
    pub fn connect_lazy(cfg: &AppConfig) -> Result<Self, sqlx::Error> {
        let opts = PgConnectOptions::new()
            .host(&cfg.db_host)
            .port(cfg.db_port)
            .database(&cfg.db_name)
            .username(&cfg.db_user)
            .password(&cfg.db_pass);

        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(5))
            .connect_lazy_with(opts);

        let perm_pool = match (cfg.db_perm_user.as_deref(), cfg.db_perm_pass.as_deref()) {
            (Some(p_user), Some(p_pass)) => {
                let perm_opts = PgConnectOptions::new()
                    .host(&cfg.db_host)
                    .port(cfg.db_port)
                    .database(&cfg.db_name)
                    .username(p_user)
                    .password(p_pass);
                Some(
                    PgPoolOptions::new()
                        .max_connections(2)
                        .acquire_timeout(Duration::from_secs(5))
                        .connect_lazy_with(perm_opts),
                )
            }
            _ => None,
        };

        Ok(Self { pool, perm_pool })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn perm_pool(&self) -> Option<&PgPool> {
        self.perm_pool.as_ref()
    }

    /// Mirrors `src/handlers/health.php` by distinguishing connection failure from query failure.
    pub async fn check_health(&self) -> HealthState {
        let mut conn = match self.pool.acquire().await {
            Ok(c) => c,
            Err(_) => return HealthState::ConnectFailed,
        };

        match sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&mut *conn)
            .await
        {
            Ok(_) => HealthState::Ok,
            Err(_) => HealthState::QueryFailed,
        }
    }
}
