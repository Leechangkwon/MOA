use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::Database;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SqlAssetRow {
    pub id: i64,
    pub public_id: Uuid,
    pub title: String,
    pub description: String,
    pub dialect: String,
    pub category: String,
    pub body: String,
    pub params_json: Value,
    pub tags: Value,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub current_version: i32,
    pub is_starred: bool,
    pub created_by: i64,
    pub updated_by: i64,
    pub owner_username: String,
    pub owner_display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SqlAssetVersionRow {
    pub id: i64,
    pub asset_id: i64,
    pub version_no: i32,
    pub dialect: String,
    pub body: String,
    pub params_json: Value,
    pub change_summary: String,
    pub created_by: i64,
    pub creator_name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SqlGlossaryRow {
    pub id: i64,
    pub public_id: Uuid,
    pub term: String,
    pub code: String,
    pub domain: String,
    pub definition: String,
    pub formula_sql: String,
    pub owner_note: String,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub created_by: i64,
    pub updated_by: i64,
    pub owner_username: String,
    pub owner_display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SqlPipelineRow {
    pub id: i64,
    pub public_id: Uuid,
    pub title: String,
    pub description: String,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub dag_json: Value,
    pub created_by: i64,
    pub updated_by: i64,
    pub owner_username: String,
    pub owner_display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

pub struct NewSqlAssetInput<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub dialect: &'a str,
    pub category: &'a str,
    pub body: &'a str,
    pub params_json: &'a Value,
    pub tags: &'a Value,
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub is_starred: bool,
    pub change_summary: &'a str,
    pub actor_id: i64,
}

pub struct UpdateSqlAssetInput<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub dialect: &'a str,
    pub category: &'a str,
    pub body: &'a str,
    pub params_json: &'a Value,
    pub tags: &'a Value,
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub is_starred: bool,
    pub bump_version: bool,
    pub change_summary: &'a str,
    pub actor_id: i64,
}

pub struct NewSqlGlossaryInput<'a> {
    pub term: &'a str,
    pub code: &'a str,
    pub domain: &'a str,
    pub definition: &'a str,
    pub formula_sql: &'a str,
    pub owner_note: &'a str,
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub actor_id: i64,
}

pub struct NewSqlPipelineInput<'a> {
    pub title: &'a str,
    pub description: &'a str,
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub dag_json: &'a Value,
    pub actor_id: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SqlPipelineRunRow {
    pub id: i64,
    pub public_id: Uuid,
    pub pipeline_id: Option<i64>,
    pub pipeline_key: String,
    pub pipeline_title: String,
    pub report_month: String,
    pub status: String,
    pub node_count: i32,
    pub dq_passed: i32,
    pub dq_warned: i32,
    pub dq_failed: i32,
    pub had_unmasked_phi: bool,
    pub sources_json: Value,
    pub summary_json: Value,
    pub review_doc_public_id: Option<Uuid>,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub executed_by: i64,
    pub executor_username: String,
    pub executor_display_name: Option<String>,
    pub executed_at: DateTime<Utc>,
}

pub struct NewSqlPipelineRunInput<'a> {
    pub pipeline_id: Option<i64>,
    pub pipeline_key: &'a str,
    pub pipeline_title: &'a str,
    pub report_month: &'a str,
    pub status: &'a str,
    pub node_count: i32,
    pub dq_passed: i32,
    pub dq_warned: i32,
    pub dq_failed: i32,
    pub had_unmasked_phi: bool,
    pub sources_json: &'a Value,
    pub summary_json: &'a Value,
    pub review_doc_public_id: Option<Uuid>,
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub executed_by: i64,
}

impl Database {
    pub async fn list_sql_assets(
        &self,
        user_id: i64,
        is_admin: bool,
        team_id: Option<i64>,
    ) -> Result<Vec<SqlAssetRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlAssetRow>(
            "SELECT a.id, a.public_id, a.title, a.description, a.dialect, a.category,
                    a.body, a.params_json, a.tags, a.visibility, a.team_id,
                    t.name AS team_name, a.current_version, a.is_starred,
                    a.created_by, a.updated_by,
                    u.username AS owner_username, u.display_name AS owner_display_name,
                    a.created_at, a.updated_at, a.archived_at
             FROM public.sql_assets a
             JOIN public.users u ON u.id = a.created_by
             LEFT JOIN public.teams t ON t.id = a.team_id
             WHERE a.archived_at IS NULL
               AND (
                    $2 = true
                    OR a.created_by = $1
                    OR a.visibility = 'company'
                    OR (a.visibility = 'team' AND $3::bigint IS NOT NULL AND a.team_id = $3)
               )
             ORDER BY a.is_starred DESC, a.updated_at DESC, a.id DESC
             LIMIT 500",
        )
        .bind(user_id)
        .bind(is_admin)
        .bind(team_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_sql_asset_by_public_id(
        &self,
        public_id: Uuid,
    ) -> Result<Option<SqlAssetRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlAssetRow>(
            "SELECT a.id, a.public_id, a.title, a.description, a.dialect, a.category,
                    a.body, a.params_json, a.tags, a.visibility, a.team_id,
                    t.name AS team_name, a.current_version, a.is_starred,
                    a.created_by, a.updated_by,
                    u.username AS owner_username, u.display_name AS owner_display_name,
                    a.created_at, a.updated_at, a.archived_at
             FROM public.sql_assets a
             JOIN public.users u ON u.id = a.created_by
             LEFT JOIN public.teams t ON t.id = a.team_id
             WHERE a.public_id = $1 AND a.archived_at IS NULL
             LIMIT 1",
        )
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn create_sql_asset(
        &self,
        input: &NewSqlAssetInput<'_>,
    ) -> Result<SqlAssetRow, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let (asset_id, public_id): (i64, Uuid) = sqlx::query_as(
            "INSERT INTO public.sql_assets
                (title, description, dialect, category, body, params_json, tags,
                 visibility, team_id, current_version, is_starred, created_by, updated_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 1, $10, $11, $11)
             RETURNING id, public_id",
        )
        .bind(input.title)
        .bind(input.description)
        .bind(input.dialect)
        .bind(input.category)
        .bind(input.body)
        .bind(input.params_json)
        .bind(input.tags)
        .bind(input.visibility)
        .bind(input.team_id)
        .bind(input.is_starred)
        .bind(input.actor_id)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO public.sql_asset_versions
                (asset_id, version_no, dialect, body, params_json, change_summary, created_by)
             VALUES ($1, 1, $2, $3, $4, $5, $6)",
        )
        .bind(asset_id)
        .bind(input.dialect)
        .bind(input.body)
        .bind(input.params_json)
        .bind(input.change_summary)
        .bind(input.actor_id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        self.find_sql_asset_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn update_sql_asset(
        &self,
        asset_id: i64,
        public_id: Uuid,
        input: &UpdateSqlAssetInput<'_>,
    ) -> Result<SqlAssetRow, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let next_ver: i32 = if input.bump_version {
            sqlx::query_scalar(
                "UPDATE public.sql_assets
                 SET title = $2,
                     description = $3,
                     dialect = $4,
                     category = $5,
                     body = $6,
                     params_json = $7,
                     tags = $8,
                     visibility = $9,
                     team_id = $10,
                     is_starred = $11,
                     current_version = current_version + 1,
                     updated_by = $12,
                     updated_at = now()
                 WHERE id = $1 AND archived_at IS NULL
                 RETURNING current_version",
            )
            .bind(asset_id)
            .bind(input.title)
            .bind(input.description)
            .bind(input.dialect)
            .bind(input.category)
            .bind(input.body)
            .bind(input.params_json)
            .bind(input.tags)
            .bind(input.visibility)
            .bind(input.team_id)
            .bind(input.is_starred)
            .bind(input.actor_id)
            .fetch_one(&mut *tx)
            .await?
        } else {
            sqlx::query_scalar(
                "UPDATE public.sql_assets
                 SET title = $2,
                     description = $3,
                     dialect = $4,
                     category = $5,
                     body = $6,
                     params_json = $7,
                     tags = $8,
                     visibility = $9,
                     team_id = $10,
                     is_starred = $11,
                     updated_by = $12,
                     updated_at = now()
                 WHERE id = $1 AND archived_at IS NULL
                 RETURNING current_version",
            )
            .bind(asset_id)
            .bind(input.title)
            .bind(input.description)
            .bind(input.dialect)
            .bind(input.category)
            .bind(input.body)
            .bind(input.params_json)
            .bind(input.tags)
            .bind(input.visibility)
            .bind(input.team_id)
            .bind(input.is_starred)
            .bind(input.actor_id)
            .fetch_one(&mut *tx)
            .await?
        };

        if input.bump_version {
            sqlx::query(
                "INSERT INTO public.sql_asset_versions
                    (asset_id, version_no, dialect, body, params_json, change_summary, created_by)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(asset_id)
            .bind(next_ver)
            .bind(input.dialect)
            .bind(input.body)
            .bind(input.params_json)
            .bind(input.change_summary)
            .bind(input.actor_id)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        self.find_sql_asset_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn archive_sql_asset(
        &self,
        asset_id: i64,
        actor_id: i64,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.sql_assets
             SET archived_at = now(), updated_by = $2, updated_at = now()
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(asset_id)
        .bind(actor_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_sql_asset_versions(
        &self,
        asset_id: i64,
    ) -> Result<Vec<SqlAssetVersionRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlAssetVersionRow>(
            "SELECT v.id, v.asset_id, v.version_no, v.dialect, v.body, v.params_json,
                    v.change_summary, v.created_by,
                    COALESCE(NULLIF(trim(u.display_name), ''), u.username) AS creator_name,
                    v.created_at
             FROM public.sql_asset_versions v
             JOIN public.users u ON u.id = v.created_by
             WHERE v.asset_id = $1
             ORDER BY v.version_no DESC
             LIMIT 100",
        )
        .bind(asset_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_sql_asset_version(
        &self,
        asset_id: i64,
        version_no: i32,
    ) -> Result<Option<SqlAssetVersionRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlAssetVersionRow>(
            "SELECT v.id, v.asset_id, v.version_no, v.dialect, v.body, v.params_json,
                    v.change_summary, v.created_by,
                    COALESCE(NULLIF(trim(u.display_name), ''), u.username) AS creator_name,
                    v.created_at
             FROM public.sql_asset_versions v
             JOIN public.users u ON u.id = v.created_by
             WHERE v.asset_id = $1 AND v.version_no = $2
             LIMIT 1",
        )
        .bind(asset_id)
        .bind(version_no)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn list_sql_glossaries(
        &self,
        user_id: i64,
        is_admin: bool,
        team_id: Option<i64>,
    ) -> Result<Vec<SqlGlossaryRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlGlossaryRow>(
            "SELECT g.id, g.public_id, g.term, g.code, g.domain, g.definition,
                    g.formula_sql, g.owner_note, g.visibility, g.team_id,
                    t.name AS team_name, g.created_by, g.updated_by,
                    u.username AS owner_username, u.display_name AS owner_display_name,
                    g.created_at, g.updated_at, g.archived_at
             FROM public.sql_glossaries g
             JOIN public.users u ON u.id = g.created_by
             LEFT JOIN public.teams t ON t.id = g.team_id
             WHERE g.archived_at IS NULL
               AND (
                    $2 = true
                    OR g.created_by = $1
                    OR g.visibility = 'company'
                    OR (g.visibility = 'team' AND $3::bigint IS NOT NULL AND g.team_id = $3)
               )
             ORDER BY g.domain ASC, g.term ASC, g.id DESC
             LIMIT 500",
        )
        .bind(user_id)
        .bind(is_admin)
        .bind(team_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_sql_glossary_by_public_id(
        &self,
        public_id: Uuid,
    ) -> Result<Option<SqlGlossaryRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlGlossaryRow>(
            "SELECT g.id, g.public_id, g.term, g.code, g.domain, g.definition,
                    g.formula_sql, g.owner_note, g.visibility, g.team_id,
                    t.name AS team_name, g.created_by, g.updated_by,
                    u.username AS owner_username, u.display_name AS owner_display_name,
                    g.created_at, g.updated_at, g.archived_at
             FROM public.sql_glossaries g
             JOIN public.users u ON u.id = g.created_by
             LEFT JOIN public.teams t ON t.id = g.team_id
             WHERE g.public_id = $1 AND g.archived_at IS NULL
             LIMIT 1",
        )
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn create_sql_glossary(
        &self,
        input: &NewSqlGlossaryInput<'_>,
    ) -> Result<SqlGlossaryRow, sqlx::Error> {
        let public_id: Uuid = sqlx::query_scalar(
            "INSERT INTO public.sql_glossaries
                (term, code, domain, definition, formula_sql, owner_note,
                 visibility, team_id, created_by, updated_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)
             RETURNING public_id",
        )
        .bind(input.term)
        .bind(input.code)
        .bind(input.domain)
        .bind(input.definition)
        .bind(input.formula_sql)
        .bind(input.owner_note)
        .bind(input.visibility)
        .bind(input.team_id)
        .bind(input.actor_id)
        .fetch_one(&self.pool)
        .await?;

        self.find_sql_glossary_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn update_sql_glossary(
        &self,
        glossary_id: i64,
        public_id: Uuid,
        input: &NewSqlGlossaryInput<'_>,
    ) -> Result<SqlGlossaryRow, sqlx::Error> {
        sqlx::query(
            "UPDATE public.sql_glossaries
             SET term = $2,
                 code = $3,
                 domain = $4,
                 definition = $5,
                 formula_sql = $6,
                 owner_note = $7,
                 visibility = $8,
                 team_id = $9,
                 updated_by = $10,
                 updated_at = now()
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(glossary_id)
        .bind(input.term)
        .bind(input.code)
        .bind(input.domain)
        .bind(input.definition)
        .bind(input.formula_sql)
        .bind(input.owner_note)
        .bind(input.visibility)
        .bind(input.team_id)
        .bind(input.actor_id)
        .execute(&self.pool)
        .await?;

        self.find_sql_glossary_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn archive_sql_glossary(
        &self,
        glossary_id: i64,
        actor_id: i64,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.sql_glossaries
             SET archived_at = now(), updated_by = $2, updated_at = now()
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(glossary_id)
        .bind(actor_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_sql_pipelines(
        &self,
        user_id: i64,
        is_admin: bool,
        team_id: Option<i64>,
    ) -> Result<Vec<SqlPipelineRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlPipelineRow>(
            "SELECT p.id, p.public_id, p.title, p.description, p.visibility, p.team_id,
                    t.name AS team_name, p.dag_json, p.created_by, p.updated_by,
                    u.username AS owner_username, u.display_name AS owner_display_name,
                    p.created_at, p.updated_at, p.archived_at
             FROM public.sql_pipelines p
             JOIN public.users u ON u.id = p.created_by
             LEFT JOIN public.teams t ON t.id = p.team_id
             WHERE p.archived_at IS NULL
               AND (
                    $2 = true
                    OR p.created_by = $1
                    OR p.visibility = 'company'
                    OR (p.visibility = 'team' AND $3::bigint IS NOT NULL AND p.team_id = $3)
               )
             ORDER BY p.updated_at DESC, p.id DESC
             LIMIT 200",
        )
        .bind(user_id)
        .bind(is_admin)
        .bind(team_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_sql_pipeline_by_public_id(
        &self,
        public_id: Uuid,
    ) -> Result<Option<SqlPipelineRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlPipelineRow>(
            "SELECT p.id, p.public_id, p.title, p.description, p.visibility, p.team_id,
                    t.name AS team_name, p.dag_json, p.created_by, p.updated_by,
                    u.username AS owner_username, u.display_name AS owner_display_name,
                    p.created_at, p.updated_at, p.archived_at
             FROM public.sql_pipelines p
             JOIN public.users u ON u.id = p.created_by
             LEFT JOIN public.teams t ON t.id = p.team_id
             WHERE p.public_id = $1 AND p.archived_at IS NULL
             LIMIT 1",
        )
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn create_sql_pipeline(
        &self,
        input: &NewSqlPipelineInput<'_>,
    ) -> Result<SqlPipelineRow, sqlx::Error> {
        let public_id: Uuid = sqlx::query_scalar(
            "INSERT INTO public.sql_pipelines
                (title, description, visibility, team_id, dag_json, created_by, updated_by)
             VALUES ($1, $2, $3, $4, $5, $6, $6)
             RETURNING public_id",
        )
        .bind(input.title)
        .bind(input.description)
        .bind(input.visibility)
        .bind(input.team_id)
        .bind(input.dag_json)
        .bind(input.actor_id)
        .fetch_one(&self.pool)
        .await?;

        self.find_sql_pipeline_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn update_sql_pipeline(
        &self,
        pipeline_id: i64,
        public_id: Uuid,
        input: &NewSqlPipelineInput<'_>,
    ) -> Result<SqlPipelineRow, sqlx::Error> {
        sqlx::query(
            "UPDATE public.sql_pipelines
             SET title = $2,
                 description = $3,
                 visibility = $4,
                 team_id = $5,
                 dag_json = $6,
                 updated_by = $7,
                 updated_at = now()
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(pipeline_id)
        .bind(input.title)
        .bind(input.description)
        .bind(input.visibility)
        .bind(input.team_id)
        .bind(input.dag_json)
        .bind(input.actor_id)
        .execute(&self.pool)
        .await?;

        self.find_sql_pipeline_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn archive_sql_pipeline(
        &self,
        pipeline_id: i64,
        actor_id: i64,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.sql_pipelines
             SET archived_at = now(), updated_by = $2, updated_at = now()
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(pipeline_id)
        .bind(actor_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_sql_pipeline_runs(
        &self,
        viewer_id: i64,
        is_admin: bool,
        team_id: Option<i64>,
        limit: i64,
    ) -> Result<Vec<SqlPipelineRunRow>, sqlx::Error> {
        let capped = limit.clamp(1, 200);
        sqlx::query_as::<_, SqlPipelineRunRow>(
            "SELECT r.id, r.public_id, r.pipeline_id, r.pipeline_key, r.pipeline_title,
                    r.report_month, r.status, r.node_count, r.dq_passed, r.dq_warned,
                    r.dq_failed, r.had_unmasked_phi, r.sources_json, r.summary_json,
                    r.review_doc_public_id, r.visibility, r.team_id,
                    t.name AS team_name, r.executed_by,
                    u.username AS executor_username, u.display_name AS executor_display_name,
                    r.executed_at
             FROM public.sql_pipeline_runs r
             JOIN public.users u ON u.id = r.executed_by
             LEFT JOIN public.teams t ON t.id = r.team_id
             WHERE (
                    $2 = true
                    OR r.executed_by = $1
                    OR r.visibility = 'company'
                    OR (r.visibility = 'team' AND $3::bigint IS NOT NULL AND r.team_id = $3)
               )
             ORDER BY r.executed_at DESC, r.id DESC
             LIMIT $4",
        )
        .bind(viewer_id)
        .bind(is_admin)
        .bind(team_id)
        .bind(capped)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_sql_pipeline_run_by_public_id(
        &self,
        public_id: Uuid,
    ) -> Result<Option<SqlPipelineRunRow>, sqlx::Error> {
        sqlx::query_as::<_, SqlPipelineRunRow>(
            "SELECT r.id, r.public_id, r.pipeline_id, r.pipeline_key, r.pipeline_title,
                    r.report_month, r.status, r.node_count, r.dq_passed, r.dq_warned,
                    r.dq_failed, r.had_unmasked_phi, r.sources_json, r.summary_json,
                    r.review_doc_public_id, r.visibility, r.team_id,
                    t.name AS team_name, r.executed_by,
                    u.username AS executor_username, u.display_name AS executor_display_name,
                    r.executed_at
             FROM public.sql_pipeline_runs r
             JOIN public.users u ON u.id = r.executed_by
             LEFT JOIN public.teams t ON t.id = r.team_id
             WHERE r.public_id = $1",
        )
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn insert_sql_pipeline_run(
        &self,
        input: &NewSqlPipelineRunInput<'_>,
    ) -> Result<SqlPipelineRunRow, sqlx::Error> {
        let public_id: Uuid = sqlx::query_scalar(
            "INSERT INTO public.sql_pipeline_runs
                (pipeline_id, pipeline_key, pipeline_title, report_month, status,
                 node_count, dq_passed, dq_warned, dq_failed, had_unmasked_phi,
                 sources_json, summary_json, review_doc_public_id,
                 visibility, team_id, executed_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
             RETURNING public_id",
        )
        .bind(input.pipeline_id)
        .bind(input.pipeline_key)
        .bind(input.pipeline_title)
        .bind(input.report_month)
        .bind(input.status)
        .bind(input.node_count)
        .bind(input.dq_passed)
        .bind(input.dq_warned)
        .bind(input.dq_failed)
        .bind(input.had_unmasked_phi)
        .bind(input.sources_json)
        .bind(input.summary_json)
        .bind(input.review_doc_public_id)
        .bind(input.visibility)
        .bind(input.team_id)
        .bind(input.executed_by)
        .fetch_one(&self.pool)
        .await?;

        self.find_sql_pipeline_run_by_public_id(public_id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }
}
