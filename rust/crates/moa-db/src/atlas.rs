#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use moa_core::atlas_profiler::CANONICAL_TOPICS;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::Database;

#[derive(Debug, Clone, Copy)]
pub struct AtlasViewer {
    pub user_id: i64,
    pub is_admin: bool,
    pub team_id: Option<i64>,
    pub is_acting: bool,
    pub include_reference: bool,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasDepartmentOverview {
    pub dept_code: String,
    pub dept_name: String,
    pub domain: String,
    pub mission_summary: String,
    pub past_work_summary: String,
    pub current_focus_summary: String,
    pub notion_root_id: String,
    pub drive_folder_id: String,
    pub bq_dataset_id: String,
    pub sort_order: i32,
    pub last_collected_at: Option<DateTime<Utc>>,
    pub total_assets: i64,
    pub sheet_bq_assets: i64,
    pub doc_slide_assets: i64,
    pub looker_assets: i64,
    pub reference_assets: i64,
    pub latest_period_max: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasAssetSummary {
    pub id: i64,
    pub public_id: Uuid,
    pub source_system: String,
    pub external_id: String,
    pub external_url: String,
    pub folder_trail: String,
    pub title: String,
    pub summary: String,
    pub dept_code: String,
    pub doc_genre: String,
    pub work_status: String,
    pub is_reference_archive: bool,
    pub owner_user_id: i64,
    pub visibility: String,
    pub sensitivity_flags: Value,
    pub period_min: String,
    pub period_max: String,
    pub covered_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub sheet_or_tab_names: Vec<String>,
    pub row_count: i32,
    pub block_count: i32,
    pub file_ext: String,
    pub last_collected_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasColumnRow {
    pub id: i64,
    pub asset_id: i64,
    pub sheet_or_section: String,
    pub col_ordinal: i32,
    pub col_name: String,
    pub normalized_metric: String,
    pub data_type: String,
    pub unit_hint: String,
    pub sample_values: Value,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasBlockRow {
    pub id: i64,
    pub public_id: Uuid,
    pub asset_id: i64,
    pub block_index: i32,
    pub block_kind: String,
    pub block_title: String,
    pub location_label: String,
    pub headers_json: Value,
    pub rows_json: Value,
    pub plain_text: String,
    pub period_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub row_count: i32,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasLineageEdgeView {
    pub id: i64,
    pub upstream_public_id: Uuid,
    pub upstream_title: String,
    pub upstream_source: String,
    pub downstream_public_id: Uuid,
    pub downstream_title: String,
    pub downstream_source: String,
    pub relation_kind: String,
    pub evidence_note: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasConnectionPublic {
    pub id: i64,
    pub public_id: Uuid,
    pub owner_user_id: i64,
    pub provider: String,
    pub label: String,
    pub default_dept_code: String,
    pub account_hint: String,
    pub config_json: Value,
    pub has_secret: bool,
    pub status: String,
    pub items_synced: i32,
    pub last_tested_at: Option<DateTime<Utc>>,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub last_error: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AtlasConnectionSecretRow {
    pub id: i64,
    pub public_id: Uuid,
    pub owner_user_id: i64,
    pub provider: String,
    pub label: String,
    pub default_dept_code: String,
    pub account_hint: String,
    pub config_json: Value,
    pub encrypted_secret: Option<Vec<u8>>,
    pub secret_nonce: Option<Vec<u8>>,
    pub cursor_value: String,
    pub status: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AtlasOAuthStateRow {
    pub state_hash: String,
    pub user_id: i64,
    pub provider: String,
    pub label: String,
    pub default_dept_code: String,
    pub config_json: Value,
    pub encrypted_verifier: Vec<u8>,
    pub verifier_nonce: Vec<u8>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AtlasOAuthAppRow {
    pub provider: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub encrypted_secret: Vec<u8>,
    pub secret_nonce: Vec<u8>,
    pub updated_by: Option<i64>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AtlasCoverageCell {
    pub month: String,
    pub status: String,
    pub asset_count: i64,
    pub structured_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AtlasCoverageRow {
    pub topic: String,
    pub label: String,
    pub cells: Vec<AtlasCoverageCell>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct CoverageRawAgg {
    pub topic: String,
    pub month: String,
    pub total_count: i64,
    pub structured_count: i64,
}

pub struct UpsertAtlasAssetInput<'a> {
    pub connection_id: Option<i64>,
    pub source_system: &'a str,
    pub external_id: &'a str,
    pub external_url: &'a str,
    pub folder_trail: &'a str,
    pub title: &'a str,
    pub summary: &'a str,
    pub dept_code: &'a str,
    pub doc_genre: &'a str,
    pub work_status: &'a str,
    pub is_reference_archive: bool,
    pub owner_user_id: i64,
    pub team_id: Option<i64>,
    pub visibility: &'a str,
    pub sensitivity_flags: &'a Value,
    pub period_min: &'a str,
    pub period_max: &'a str,
    pub covered_months: &'a [String],
    pub topic_tags: &'a [String],
    pub sheet_or_tab_names: &'a [String],
    pub row_count: i32,
    pub block_count: i32,
    pub byte_size: i64,
    pub file_ext: &'a str,
    pub content_sha256: &'a str,
}

pub struct UpsertAtlasColumnInput<'a> {
    pub sheet_or_section: &'a str,
    pub col_ordinal: i32,
    pub col_name: &'a str,
    pub normalized_metric: &'a str,
    pub data_type: &'a str,
    pub unit_hint: &'a str,
    pub sample_values: &'a Value,
}

pub struct UpsertAtlasBlockInput<'a> {
    pub block_index: i32,
    pub block_kind: &'a str,
    pub block_title: &'a str,
    pub location_label: &'a str,
    pub headers_json: &'a Value,
    pub rows_json: &'a Value,
    pub plain_text: &'a str,
    pub period_months: &'a [String],
    pub topic_tags: &'a [String],
    pub row_count: i32,
    pub block_sha256: &'a str,
}

impl Database {
    pub async fn count_user_reference_assets(&self, owner_user_id: i64) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM public.atlas_assets WHERE is_reference_archive = true AND owner_user_id = $1",
        )
        .bind(owner_user_id)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_atlas_departments_overview(
        &self,
        v: AtlasViewer,
    ) -> Result<Vec<AtlasDepartmentOverview>, sqlx::Error> {
        sqlx::query_as::<_, AtlasDepartmentOverview>(
            "SELECT d.dept_code, d.dept_name, d.domain, d.mission_summary, d.past_work_summary, \
                    d.current_focus_summary, d.notion_root_id, d.drive_folder_id, d.bq_dataset_id, \
                    d.sort_order, d.last_collected_at, \
                    COUNT(a.id)::BIGINT AS total_assets, \
                    COUNT(a.id) FILTER (WHERE a.source_system IN ('google_sheets','bigquery_table','bigquery_view','bigquery_query','notion_db'))::BIGINT AS sheet_bq_assets, \
                    COUNT(a.id) FILTER (WHERE a.source_system IN ('notion_page','google_slides','google_docs','google_drive_file'))::BIGINT AS doc_slide_assets, \
                    COUNT(a.id) FILTER (WHERE a.source_system = 'looker_studio')::BIGINT AS looker_assets, \
                    COUNT(a.id) FILTER (WHERE a.is_reference_archive)::BIGINT AS reference_assets, \
                    COALESCE(MAX(NULLIF(a.period_max, '')), '') AS latest_period_max \
             FROM public.atlas_departments d \
             LEFT JOIN public.atlas_assets a \
               ON a.dept_code = d.dept_code \
              AND ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
              ) \
             GROUP BY d.dept_code \
             ORDER BY d.sort_order ASC, d.dept_code ASC",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .fetch_all(self.pool())
        .await
    }

    pub async fn update_atlas_department_summary(
        &self,
        dept_code: &str,
        mission_summary: &str,
        past_work_summary: &str,
        current_focus_summary: &str,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.atlas_departments \
             SET mission_summary = $2, past_work_summary = $3, current_focus_summary = $4, updated_at = now() \
             WHERE dept_code = $1",
        )
        .bind(dept_code)
        .bind(mission_summary)
        .bind(past_work_summary)
        .bind(current_focus_summary)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn get_atlas_coverage_matrix(
        &self,
        v: AtlasViewer,
        months: &[String],
        dept_filter: Option<&str>,
    ) -> Result<Vec<AtlasCoverageRow>, sqlx::Error> {
        let raw = sqlx::query_as::<_, CoverageRawAgg>(
            "SELECT t.topic, m.month, \
                    COUNT(DISTINCT a.id)::BIGINT AS total_count, \
                    COUNT(DISTINCT a.id) FILTER (WHERE a.source_system IN ('google_sheets','bigquery_table','bigquery_view','bigquery_query','notion_db') OR a.doc_genre IN ('sheet_ledger','kpi_mart'))::BIGINT AS structured_count \
             FROM public.atlas_assets a \
             CROSS JOIN LATERAL unnest(a.topic_tags) AS t(topic) \
             CROSS JOIN LATERAL unnest(a.covered_months) AS m(month) \
             WHERE ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
             ) \
             AND ($6::TEXT IS NULL OR $6 = '' OR a.dept_code = $6) \
             AND m.month = ANY($7) \
             GROUP BY t.topic, m.month",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(dept_filter)
        .bind(months)
        .fetch_all(self.pool())
        .await?;

        let mut rows = Vec::with_capacity(CANONICAL_TOPICS.len());
        for (topic_key, topic_label) in CANONICAL_TOPICS {
            let mut cells = Vec::with_capacity(months.len());
            for m in months {
                let agg = raw
                    .iter()
                    .find(|r| r.topic == *topic_key && r.month == *m);
                let (total, structured) = agg
                    .map(|a| (a.total_count, a.structured_count))
                    .unwrap_or((0, 0));
                let status = if structured > 0 {
                    "confirmed"
                } else if total > 0 {
                    "scattered"
                } else {
                    "missing"
                };
                cells.push(AtlasCoverageCell {
                    month: m.clone(),
                    status: status.to_string(),
                    asset_count: total,
                    structured_count: structured,
                });
            }
            rows.push(AtlasCoverageRow {
                topic: (*topic_key).to_string(),
                label: (*topic_label).to_string(),
                cells,
            });
        }
        Ok(rows)
    }

    pub async fn search_atlas_assets(
        &self,
        v: AtlasViewer,
        q: Option<&str>,
        dept: Option<&str>,
        source: Option<&str>,
        topic: Option<&str>,
        month: Option<&str>,
        limit: i64,
        offset: i64,
    ) -> Result<(Vec<AtlasAssetSummary>, i64), sqlx::Error> {
        let q_trim = q.unwrap_or("").trim();
        let like_pat = if q_trim.is_empty() {
            String::new()
        } else {
            format!("%{q_trim}%")
        };
        let dept_val = dept.unwrap_or("").trim();
        let src_val = source.unwrap_or("").trim();
        let topic_val = topic.unwrap_or("").trim();
        let month_val = month.unwrap_or("").trim();

        let total = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM public.atlas_assets a \
             WHERE ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
             ) \
             AND ($6 = '' OR a.dept_code = $6) \
             AND ($7 = '' OR a.source_system = $7) \
             AND ($8 = '' OR $8 = ANY(a.topic_tags)) \
             AND ($9 = '' OR $9 = ANY(a.covered_months)) \
             AND ( \
                $10 = '' OR \
                a.title ILIKE $11 OR a.summary ILIKE $11 OR a.folder_trail ILIKE $11 OR \
                a.search_tsv @@ plainto_tsquery('simple', $10) OR \
                EXISTS ( \
                    SELECT 1 FROM public.atlas_blocks b \
                    WHERE b.asset_id = a.id \
                      AND (b.search_tsv @@ plainto_tsquery('simple', $10) OR b.plain_text ILIKE $11) \
                ) \
             )",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(dept_val)
        .bind(src_val)
        .bind(topic_val)
        .bind(month_val)
        .bind(q_trim)
        .bind(&like_pat)
        .fetch_one(self.pool())
        .await?;

        let items = sqlx::query_as::<_, AtlasAssetSummary>(
            "SELECT a.id, a.public_id, a.source_system, a.external_id, a.external_url, a.folder_trail, \
                    a.title, a.summary, a.dept_code, a.doc_genre, a.work_status, a.is_reference_archive, \
                    a.owner_user_id, a.visibility, a.sensitivity_flags, a.period_min, a.period_max, \
                    a.covered_months, a.topic_tags, a.sheet_or_tab_names, a.row_count, a.block_count, \
                    a.file_ext, a.last_collected_at, a.updated_at \
             FROM public.atlas_assets a \
             WHERE ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
             ) \
             AND ($6 = '' OR a.dept_code = $6) \
             AND ($7 = '' OR a.source_system = $7) \
             AND ($8 = '' OR $8 = ANY(a.topic_tags)) \
             AND ($9 = '' OR $9 = ANY(a.covered_months)) \
             AND ( \
                $10 = '' OR \
                a.title ILIKE $11 OR a.summary ILIKE $11 OR a.folder_trail ILIKE $11 OR \
                a.search_tsv @@ plainto_tsquery('simple', $10) OR \
                EXISTS ( \
                    SELECT 1 FROM public.atlas_blocks b \
                    WHERE b.asset_id = a.id \
                      AND (b.search_tsv @@ plainto_tsquery('simple', $10) OR b.plain_text ILIKE $11) \
                ) \
             ) \
             ORDER BY a.is_reference_archive ASC, a.updated_at DESC, a.id DESC \
             LIMIT $12 OFFSET $13",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(dept_val)
        .bind(src_val)
        .bind(topic_val)
        .bind(month_val)
        .bind(q_trim)
        .bind(&like_pat)
        .bind(limit.clamp(1, 200))
        .bind(offset.max(0))
        .fetch_all(self.pool())
        .await?;

        Ok((items, total))
    }

    pub async fn get_atlas_asset_detail(
        &self,
        v: AtlasViewer,
        public_id: Uuid,
    ) -> Result<
        Option<(
            AtlasAssetSummary,
            Vec<AtlasColumnRow>,
            Vec<AtlasBlockRow>,
            Vec<AtlasLineageEdgeView>,
        )>,
        sqlx::Error,
    > {
        let asset = sqlx::query_as::<_, AtlasAssetSummary>(
            "SELECT a.id, a.public_id, a.source_system, a.external_id, a.external_url, a.folder_trail, \
                    a.title, a.summary, a.dept_code, a.doc_genre, a.work_status, a.is_reference_archive, \
                    a.owner_user_id, a.visibility, a.sensitivity_flags, a.period_min, a.period_max, \
                    a.covered_months, a.topic_tags, a.sheet_or_tab_names, a.row_count, a.block_count, \
                    a.file_ext, a.last_collected_at, a.updated_at \
             FROM public.atlas_assets a \
             WHERE a.public_id = $6 \
               AND ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
               )",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(public_id)
        .fetch_optional(self.pool())
        .await?;

        let Some(asset) = asset else {
            return Ok(None);
        };

        let columns = sqlx::query_as::<_, AtlasColumnRow>(
            "SELECT id, asset_id, sheet_or_section, col_ordinal, col_name, normalized_metric, \
                    data_type, unit_hint, sample_values \
             FROM public.atlas_columns \
             WHERE asset_id = $1 \
             ORDER BY sheet_or_section ASC, col_ordinal ASC",
        )
        .bind(asset.id)
        .fetch_all(self.pool())
        .await?;

        let blocks = sqlx::query_as::<_, AtlasBlockRow>(
            "SELECT id, public_id, asset_id, block_index, block_kind, block_title, location_label, \
                    headers_json, rows_json, plain_text, period_months, topic_tags, row_count, updated_at \
             FROM public.atlas_blocks \
             WHERE asset_id = $1 \
             ORDER BY block_index ASC \
             LIMIT 200",
        )
        .bind(asset.id)
        .fetch_all(self.pool())
        .await?;

        let lineage = sqlx::query_as::<_, AtlasLineageEdgeView>(
            "SELECT e.id, \
                    up.public_id AS upstream_public_id, up.title AS upstream_title, up.source_system AS upstream_source, \
                    dn.public_id AS downstream_public_id, dn.title AS downstream_title, dn.source_system AS downstream_source, \
                    e.relation_kind, e.evidence_note, e.created_at \
             FROM public.atlas_lineage_edges e \
             JOIN public.atlas_assets up ON up.id = e.upstream_asset_id \
             JOIN public.atlas_assets dn ON dn.id = e.downstream_asset_id \
             WHERE (e.upstream_asset_id = $6 OR e.downstream_asset_id = $6) \
               AND (CASE WHEN up.is_reference_archive OR up.visibility = 'owner_only' THEN (NOT $4 AND up.owner_user_id = $1 AND (NOT up.is_reference_archive OR $5)) WHEN up.visibility = 'private' THEN ((NOT $4 AND up.owner_user_id = $1) OR ($2 AND NOT $4)) WHEN up.visibility = 'team' THEN (up.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND up.team_id = $3)) WHEN up.visibility = 'company' THEN true ELSE false END) \
               AND (CASE WHEN dn.is_reference_archive OR dn.visibility = 'owner_only' THEN (NOT $4 AND dn.owner_user_id = $1 AND (NOT dn.is_reference_archive OR $5)) WHEN dn.visibility = 'private' THEN ((NOT $4 AND dn.owner_user_id = $1) OR ($2 AND NOT $4)) WHEN dn.visibility = 'team' THEN (dn.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND dn.team_id = $3)) WHEN dn.visibility = 'company' THEN true ELSE false END) \
             ORDER BY e.id DESC",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(asset.id)
        .fetch_all(self.pool())
        .await?;

        Ok(Some((asset, columns, blocks, lineage)))
    }

    pub async fn list_atlas_lineage_graph(
        &self,
        v: AtlasViewer,
        dept_filter: Option<&str>,
    ) -> Result<Vec<AtlasLineageEdgeView>, sqlx::Error> {
        let dept_val = dept_filter.unwrap_or("").trim();
        sqlx::query_as::<_, AtlasLineageEdgeView>(
            "SELECT e.id, \
                    up.public_id AS upstream_public_id, up.title AS upstream_title, up.source_system AS upstream_source, \
                    dn.public_id AS downstream_public_id, dn.title AS downstream_title, dn.source_system AS downstream_source, \
                    e.relation_kind, e.evidence_note, e.created_at \
             FROM public.atlas_lineage_edges e \
             JOIN public.atlas_assets up ON up.id = e.upstream_asset_id \
             JOIN public.atlas_assets dn ON dn.id = e.downstream_asset_id \
             WHERE ($6 = '' OR up.dept_code = $6 OR dn.dept_code = $6) \
               AND (CASE WHEN up.is_reference_archive OR up.visibility = 'owner_only' THEN (NOT $4 AND up.owner_user_id = $1 AND (NOT up.is_reference_archive OR $5)) WHEN up.visibility = 'private' THEN ((NOT $4 AND up.owner_user_id = $1) OR ($2 AND NOT $4)) WHEN up.visibility = 'team' THEN (up.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND up.team_id = $3)) WHEN up.visibility = 'company' THEN true ELSE false END) \
               AND (CASE WHEN dn.is_reference_archive OR dn.visibility = 'owner_only' THEN (NOT $4 AND dn.owner_user_id = $1 AND (NOT dn.is_reference_archive OR $5)) WHEN dn.visibility = 'private' THEN ((NOT $4 AND dn.owner_user_id = $1) OR ($2 AND NOT $4)) WHEN dn.visibility = 'team' THEN (dn.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND dn.team_id = $3)) WHEN dn.visibility = 'company' THEN true ELSE false END) \
             ORDER BY e.id DESC \
             LIMIT 300",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(dept_val)
        .fetch_all(self.pool())
        .await
    }

    pub async fn find_atlas_asset_id_by_external(
        &self,
        source_system: &str,
        external_id: &str,
    ) -> Result<Option<i64>, sqlx::Error> {
        sqlx::query_scalar::<_, i64>(
            "SELECT id FROM public.atlas_assets WHERE source_system = $1 AND external_id = $2 AND is_reference_archive = false LIMIT 1",
        )
        .bind(source_system)
        .bind(external_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn upsert_atlas_lineage_edge(
        &self,
        upstream_asset_id: i64,
        downstream_asset_id: i64,
        relation_kind: &str,
        evidence_note: &str,
        created_by: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.atlas_lineage_edges (upstream_asset_id, downstream_asset_id, relation_kind, evidence_note, created_by) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (upstream_asset_id, downstream_asset_id, relation_kind) \
             DO UPDATE SET evidence_note = EXCLUDED.evidence_note",
        )
        .bind(upstream_asset_id)
        .bind(downstream_asset_id)
        .bind(relation_kind)
        .bind(evidence_note)
        .bind(created_by)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn upsert_atlas_asset_with_children(
        &self,
        asset: &UpsertAtlasAssetInput<'_>,
        columns: &[UpsertAtlasColumnInput<'_>],
        blocks: &[UpsertAtlasBlockInput<'_>],
    ) -> Result<i64, sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        let asset_id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO public.atlas_assets ( \
                connection_id, source_system, external_id, external_url, folder_trail, \
                title, summary, dept_code, doc_genre, work_status, is_reference_archive, \
                owner_user_id, team_id, visibility, sensitivity_flags, period_min, period_max, \
                covered_months, topic_tags, sheet_or_tab_names, row_count, block_count, \
                byte_size, file_ext, content_sha256, last_collected_at, updated_at \
             ) VALUES ( \
                $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, now(), now() \
             ) \
             ON CONFLICT (source_system, external_id, is_reference_archive) \
             DO UPDATE SET \
                connection_id = COALESCE(EXCLUDED.connection_id, public.atlas_assets.connection_id), \
                external_url = EXCLUDED.external_url, \
                folder_trail = EXCLUDED.folder_trail, \
                title = EXCLUDED.title, \
                summary = EXCLUDED.summary, \
                dept_code = EXCLUDED.dept_code, \
                doc_genre = EXCLUDED.doc_genre, \
                work_status = EXCLUDED.work_status, \
                owner_user_id = EXCLUDED.owner_user_id, \
                visibility = EXCLUDED.visibility, \
                sensitivity_flags = EXCLUDED.sensitivity_flags, \
                period_min = EXCLUDED.period_min, \
                period_max = EXCLUDED.period_max, \
                covered_months = EXCLUDED.covered_months, \
                topic_tags = EXCLUDED.topic_tags, \
                sheet_or_tab_names = EXCLUDED.sheet_or_tab_names, \
                row_count = EXCLUDED.row_count, \
                block_count = EXCLUDED.block_count, \
                byte_size = EXCLUDED.byte_size, \
                file_ext = EXCLUDED.file_ext, \
                content_sha256 = EXCLUDED.content_sha256, \
                last_collected_at = now(), \
                updated_at = now() \
             RETURNING id",
        )
        .bind(asset.connection_id)
        .bind(asset.source_system)
        .bind(asset.external_id)
        .bind(asset.external_url)
        .bind(asset.folder_trail)
        .bind(asset.title)
        .bind(asset.summary)
        .bind(asset.dept_code)
        .bind(asset.doc_genre)
        .bind(asset.work_status)
        .bind(asset.is_reference_archive)
        .bind(asset.owner_user_id)
        .bind(asset.team_id)
        .bind(asset.visibility)
        .bind(asset.sensitivity_flags)
        .bind(asset.period_min)
        .bind(asset.period_max)
        .bind(asset.covered_months)
        .bind(asset.topic_tags)
        .bind(asset.sheet_or_tab_names)
        .bind(asset.row_count)
        .bind(asset.block_count)
        .bind(asset.byte_size)
        .bind(asset.file_ext)
        .bind(asset.content_sha256)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM public.atlas_columns WHERE asset_id = $1")
            .bind(asset_id)
            .execute(&mut *tx)
            .await?;

        for c in columns {
            sqlx::query(
                "INSERT INTO public.atlas_columns (asset_id, sheet_or_section, col_ordinal, col_name, normalized_metric, data_type, unit_hint, sample_values) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 ON CONFLICT (asset_id, sheet_or_section, col_ordinal) DO UPDATE SET \
                    col_name = EXCLUDED.col_name, \
                    normalized_metric = EXCLUDED.normalized_metric, \
                    data_type = EXCLUDED.data_type, \
                    unit_hint = EXCLUDED.unit_hint, \
                    sample_values = EXCLUDED.sample_values",
            )
            .bind(asset_id)
            .bind(c.sheet_or_section)
            .bind(c.col_ordinal)
            .bind(c.col_name)
            .bind(c.normalized_metric)
            .bind(c.data_type)
            .bind(c.unit_hint)
            .bind(c.sample_values)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query("DELETE FROM public.atlas_blocks WHERE asset_id = $1")
            .bind(asset_id)
            .execute(&mut *tx)
            .await?;

        for b in blocks {
            sqlx::query(
                "INSERT INTO public.atlas_blocks (asset_id, block_index, block_kind, block_title, location_label, headers_json, rows_json, plain_text, period_months, topic_tags, row_count, block_sha256, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())",
            )
            .bind(asset_id)
            .bind(b.block_index)
            .bind(b.block_kind)
            .bind(b.block_title)
            .bind(b.location_label)
            .bind(b.headers_json)
            .bind(b.rows_json)
            .bind(b.plain_text)
            .bind(b.period_months)
            .bind(b.topic_tags)
            .bind(b.row_count)
            .bind(b.block_sha256)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(asset_id)
    }

    pub async fn get_atlas_asset_public_id(&self, asset_id: i64) -> Result<Option<Uuid>, sqlx::Error> {
        sqlx::query_scalar::<_, Uuid>("SELECT public_id FROM public.atlas_assets WHERE id = $1")
            .bind(asset_id)
            .fetch_optional(self.pool())
            .await
    }

    pub async fn get_atlas_asset_editor_meta(
        &self,
        asset_id: i64,
    ) -> Result<(Option<Value>, i32), sqlx::Error> {
        sqlx::query_as::<_, (Option<Value>, i32)>(
            "SELECT editor_payload_json, COALESCE(editor_version, 1) \
             FROM public.atlas_assets WHERE id = $1",
        )
        .bind(asset_id)
        .fetch_one(self.pool())
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn save_atlas_asset_editor_update(
        &self,
        asset_id: i64,
        title: &str,
        summary: &str,
        editor_payload_json: Option<&Value>,
        period_min: &str,
        period_max: &str,
        covered_months: &[String],
        topic_tags: &[String],
        sheet_or_tab_names: &[String],
        row_count: i32,
        block_count: i32,
        byte_size: i64,
        content_sha256: &str,
        columns: &[UpsertAtlasColumnInput<'_>],
        blocks: &[UpsertAtlasBlockInput<'_>],
    ) -> Result<i32, sqlx::Error> {
        let mut tx = self.pool().begin().await?;
        let next_ver = sqlx::query_scalar::<_, i32>(
            "UPDATE public.atlas_assets \
             SET title = $2, summary = $3, editor_payload_json = COALESCE($4, editor_payload_json), \
                 period_min = $5, period_max = $6, covered_months = $7, topic_tags = $8, \
                 sheet_or_tab_names = $9, row_count = $10, block_count = $11, byte_size = $12, \
                 content_sha256 = $13, editor_version = COALESCE(editor_version, 1) + 1, updated_at = now() \
             WHERE id = $1 \
             RETURNING editor_version",
        )
        .bind(asset_id)
        .bind(title)
        .bind(summary)
        .bind(editor_payload_json)
        .bind(period_min)
        .bind(period_max)
        .bind(covered_months)
        .bind(topic_tags)
        .bind(sheet_or_tab_names)
        .bind(row_count)
        .bind(block_count)
        .bind(byte_size)
        .bind(content_sha256)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM public.atlas_columns WHERE asset_id = $1")
            .bind(asset_id)
            .execute(&mut *tx)
            .await?;

        for c in columns {
            sqlx::query(
                "INSERT INTO public.atlas_columns (asset_id, sheet_or_section, col_ordinal, col_name, normalized_metric, data_type, unit_hint, sample_values) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
                 ON CONFLICT (asset_id, sheet_or_section, col_ordinal) DO UPDATE SET \
                    col_name = EXCLUDED.col_name, \
                    normalized_metric = EXCLUDED.normalized_metric, \
                    data_type = EXCLUDED.data_type, \
                    unit_hint = EXCLUDED.unit_hint, \
                    sample_values = EXCLUDED.sample_values",
            )
            .bind(asset_id)
            .bind(c.sheet_or_section)
            .bind(c.col_ordinal)
            .bind(c.col_name)
            .bind(c.normalized_metric)
            .bind(c.data_type)
            .bind(c.unit_hint)
            .bind(c.sample_values)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query("DELETE FROM public.atlas_blocks WHERE asset_id = $1")
            .bind(asset_id)
            .execute(&mut *tx)
            .await?;

        for b in blocks {
            sqlx::query(
                "INSERT INTO public.atlas_blocks (asset_id, block_index, block_kind, block_title, location_label, headers_json, rows_json, plain_text, period_months, topic_tags, row_count, block_sha256, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())",
            )
            .bind(asset_id)
            .bind(b.block_index)
            .bind(b.block_kind)
            .bind(b.block_title)
            .bind(b.location_label)
            .bind(b.headers_json)
            .bind(b.rows_json)
            .bind(b.plain_text)
            .bind(b.period_months)
            .bind(b.topic_tags)
            .bind(b.row_count)
            .bind(b.block_sha256)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(next_ver)
    }

    pub async fn list_atlas_connections(
        &self,
        user_id: i64,
        is_admin: bool,
    ) -> Result<Vec<AtlasConnectionPublic>, sqlx::Error> {
        sqlx::query_as::<_, AtlasConnectionPublic>(
            "SELECT id, public_id, owner_user_id, provider, label, default_dept_code, account_hint, \
                    config_json, (encrypted_secret IS NOT NULL) AS has_secret, status, items_synced, \
                    last_tested_at, last_synced_at, last_error, created_at, updated_at \
             FROM public.atlas_connections \
             WHERE ($2 = true OR owner_user_id = $1) \
             ORDER BY updated_at DESC, id DESC",
        )
        .bind(user_id)
        .bind(is_admin)
        .fetch_all(self.pool())
        .await
    }

    pub async fn find_atlas_connection_secret_by_public_id(
        &self,
        public_id: Uuid,
    ) -> Result<Option<AtlasConnectionSecretRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasConnectionSecretRow>(
            "SELECT id, public_id, owner_user_id, provider, label, default_dept_code, account_hint, \
                    config_json, encrypted_secret, secret_nonce, cursor_value, status \
             FROM public.atlas_connections WHERE public_id = $1",
        )
        .bind(public_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn create_atlas_connection(
        &self,
        owner_user_id: i64,
        provider: &str,
        label: &str,
        default_dept_code: &str,
        account_hint: &str,
        config_json: &Value,
        encrypted_secret: Option<&[u8]>,
        secret_nonce: Option<&[u8]>,
    ) -> Result<AtlasConnectionPublic, sqlx::Error> {
        sqlx::query_as::<_, AtlasConnectionPublic>(
            "INSERT INTO public.atlas_connections ( \
                owner_user_id, provider, label, default_dept_code, account_hint, config_json, \
                encrypted_secret, secret_nonce, status \
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'ready') \
             RETURNING id, public_id, owner_user_id, provider, label, default_dept_code, account_hint, \
                       config_json, (encrypted_secret IS NOT NULL) AS has_secret, status, items_synced, \
                       last_tested_at, last_synced_at, last_error, created_at, updated_at",
        )
        .bind(owner_user_id)
        .bind(provider)
        .bind(label)
        .bind(default_dept_code)
        .bind(account_hint)
        .bind(config_json)
        .bind(encrypted_secret)
        .bind(secret_nonce)
        .fetch_one(self.pool())
        .await
    }

    pub async fn update_atlas_connection_status(
        &self,
        id: i64,
        status: &str,
        items_synced: Option<i32>,
        last_error: &str,
        tested_only: bool,
    ) -> Result<(), sqlx::Error> {
        if tested_only {
            sqlx::query(
                "UPDATE public.atlas_connections SET status = $2, last_error = $3, last_tested_at = now(), updated_at = now() WHERE id = $1",
            )
            .bind(id)
            .bind(status)
            .bind(last_error)
            .execute(self.pool())
            .await?;
        } else {
            sqlx::query(
                "UPDATE public.atlas_connections SET status = $2, items_synced = COALESCE($3, items_synced), last_error = $4, last_synced_at = now(), updated_at = now() WHERE id = $1",
            )
            .bind(id)
            .bind(status)
            .bind(items_synced)
            .bind(last_error)
            .execute(self.pool())
            .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_atlas_connection(
        &self,
        id: i64,
        label: &str,
        default_dept_code: &str,
        account_hint: &str,
        config_json: &Value,
        encrypted_secret: Option<&[u8]>,
        secret_nonce: Option<&[u8]>,
    ) -> Result<Option<AtlasConnectionPublic>, sqlx::Error> {
        sqlx::query_as::<_, AtlasConnectionPublic>(
            "UPDATE public.atlas_connections \
             SET label = $2, \
                 default_dept_code = $3, \
                 account_hint = $4, \
                 config_json = $5, \
                 encrypted_secret = COALESCE($6, encrypted_secret), \
                 secret_nonce = COALESCE($7, secret_nonce), \
                 last_error = '', \
                 updated_at = now() \
             WHERE id = $1 \
             RETURNING id, public_id, owner_user_id, provider, label, default_dept_code, \
                       account_hint, config_json, (encrypted_secret IS NOT NULL) AS has_secret, \
                       status, items_synced, last_tested_at, last_synced_at, last_error, \
                       created_at, updated_at",
        )
        .bind(id)
        .bind(label)
        .bind(default_dept_code)
        .bind(account_hint)
        .bind(config_json)
        .bind(encrypted_secret)
        .bind(secret_nonce)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn delete_atlas_connection(&self, id: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query("DELETE FROM public.atlas_connections WHERE id = $1")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn heal_atlas_connection_to_gemini(
        &self,
        id: i64,
        encrypted_secret: &[u8],
        secret_nonce: &[u8],
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE public.atlas_connections \
             SET provider = 'gemini', encrypted_secret = $2, secret_nonce = $3, \
                 status = 'active', last_error = '', updated_at = now() \
             WHERE id = $1",
        )
        .bind(id)
        .bind(encrypted_secret)
        .bind(secret_nonce)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn create_atlas_oauth_state(
        &self,
        state_hash: &str,
        user_id: i64,
        provider: &str,
        label: &str,
        default_dept_code: &str,
        config_json: &Value,
        encrypted_verifier: &[u8],
        verifier_nonce: &[u8],
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.atlas_oauth_states (state_hash, user_id, provider, label, default_dept_code, config_json, encrypted_verifier, verifier_nonce) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(state_hash)
        .bind(user_id)
        .bind(provider)
        .bind(label)
        .bind(default_dept_code)
        .bind(config_json)
        .bind(encrypted_verifier)
        .bind(verifier_nonce)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn consume_atlas_oauth_state(
        &self,
        state_hash: &str,
        user_id: i64,
    ) -> Result<Option<AtlasOAuthStateRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasOAuthStateRow>(
            "UPDATE public.atlas_oauth_states \
             SET used_at = now() \
             WHERE state_hash = $1 AND user_id = $2 AND used_at IS NULL AND expires_at > now() \
             RETURNING state_hash, user_id, provider, label, default_dept_code, config_json, encrypted_verifier, verifier_nonce",
        )
        .bind(state_hash)
        .bind(user_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn get_atlas_oauth_app(
        &self,
        provider: &str,
    ) -> Result<Option<AtlasOAuthAppRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasOAuthAppRow>(
            "SELECT provider, client_id, redirect_uri, encrypted_secret, secret_nonce, updated_by, updated_at \
             FROM public.atlas_oauth_apps \
             WHERE provider = $1",
        )
        .bind(provider)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn upsert_atlas_oauth_app(
        &self,
        provider: &str,
        client_id: &str,
        redirect_uri: &str,
        encrypted_secret: &[u8],
        secret_nonce: &[u8],
        updated_by: i64,
    ) -> Result<AtlasOAuthAppRow, sqlx::Error> {
        sqlx::query_as::<_, AtlasOAuthAppRow>(
            "INSERT INTO public.atlas_oauth_apps (provider, client_id, redirect_uri, encrypted_secret, secret_nonce, updated_by, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, now()) \
             ON CONFLICT (provider) DO UPDATE SET \
               client_id = EXCLUDED.client_id, \
               redirect_uri = EXCLUDED.redirect_uri, \
               encrypted_secret = EXCLUDED.encrypted_secret, \
               secret_nonce = EXCLUDED.secret_nonce, \
               updated_by = EXCLUDED.updated_by, \
               updated_at = now() \
             RETURNING provider, client_id, redirect_uri, encrypted_secret, secret_nonce, updated_by, updated_at",
        )
        .bind(provider)
        .bind(client_id)
        .bind(redirect_uri)
        .bind(encrypted_secret)
        .bind(secret_nonce)
        .bind(updated_by)
        .fetch_one(self.pool())
        .await
    }

    pub async fn delete_atlas_oauth_app(&self, provider: &str) -> Result<bool, sqlx::Error> {
        let res = sqlx::query("DELETE FROM public.atlas_oauth_apps WHERE provider = $1")
            .bind(provider)
            .execute(self.pool())
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn find_latest_atlas_gemini_connection(
        &self,
    ) -> Result<Option<AtlasConnectionSecretRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasConnectionSecretRow>(
            "SELECT id, public_id, owner_user_id, provider, label, default_dept_code, account_hint, \
                    config_json, encrypted_secret, secret_nonce, cursor_value, status \
             FROM public.atlas_connections \
             WHERE provider = 'gemini' AND encrypted_secret IS NOT NULL AND status <> 'disabled' \
             ORDER BY updated_at DESC, id DESC LIMIT 1",
        )
        .fetch_optional(self.pool())
        .await
    }

    pub async fn count_atlas_embedding_stats(
        &self,
        v: AtlasViewer,
    ) -> Result<(i64, i64), sqlx::Error> {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT COUNT(b.id)::BIGINT, COUNT(e.block_id)::BIGINT \
             FROM public.atlas_blocks b \
             JOIN public.atlas_assets a ON a.id = b.asset_id \
             LEFT JOIN public.atlas_block_embeddings e ON e.block_id = b.id \
             WHERE ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
             )",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_unembedded_atlas_blocks(
        &self,
        v: AtlasViewer,
        limit: i64,
    ) -> Result<Vec<AtlasUnembeddedBlock>, sqlx::Error> {
        sqlx::query_as::<_, AtlasUnembeddedBlock>(
            "SELECT b.id AS block_id, b.asset_id, a.title AS asset_title, b.block_title, \
                    b.location_label, b.plain_text, a.sensitivity_flags \
             FROM public.atlas_blocks b \
             JOIN public.atlas_assets a ON a.id = b.asset_id \
             LEFT JOIN public.atlas_block_embeddings e ON e.block_id = b.id \
             WHERE e.block_id IS NULL \
               AND ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
               ) \
             ORDER BY a.is_reference_archive ASC, b.id ASC \
             LIMIT $6",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(limit.clamp(1, 100))
        .fetch_all(self.pool())
        .await
    }

    pub async fn upsert_atlas_block_embedding(
        &self,
        block_id: i64,
        asset_id: i64,
        model_name: &str,
        dims: i32,
        vec: &[f32],
        text_sha256: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.atlas_block_embeddings (block_id, asset_id, model_name, dims, vec, text_sha256, embedded_at) \
             VALUES ($1, $2, $3, $4, $5, $6, now()) \
             ON CONFLICT (block_id) DO UPDATE SET \
                model_name = EXCLUDED.model_name, \
                dims = EXCLUDED.dims, \
                vec = EXCLUDED.vec, \
                text_sha256 = EXCLUDED.text_sha256, \
                embedded_at = now()",
        )
        .bind(block_id)
        .bind(asset_id)
        .bind(model_name)
        .bind(dims)
        .bind(vec)
        .bind(text_sha256)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn fetch_rag_candidate_blocks(
        &self,
        v: AtlasViewer,
        query_text: &str,
        topic: Option<&str>,
        dept: Option<&str>,
        limit: i64,
    ) -> Result<Vec<AtlasRagDbCandidate>, sqlx::Error> {
        let q_trim = query_text.trim();
        let kw_pats: Vec<String> = q_trim
            .split_whitespace()
            .filter(|w| !w.is_empty())
            .take(12)
            .map(|w| {
                let escaped = w
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                format!("%{escaped}%")
            })
            .collect();
        let topic_val = topic.unwrap_or("").trim();
        let dept_val = dept.unwrap_or("").trim();

        sqlx::query_as::<_, AtlasRagDbCandidate>(
            "SELECT b.id AS block_id, b.asset_id, a.public_id AS asset_public_id, \
                    a.source_system, a.title AS asset_title, a.dept_code, a.folder_trail, \
                    a.external_url, a.is_reference_archive, b.block_index, b.block_kind, \
                    b.block_title, b.location_label, b.headers_json, b.rows_json, b.plain_text, \
                    b.period_months, b.topic_tags, e.vec \
             FROM public.atlas_blocks b \
             JOIN public.atlas_assets a ON a.id = b.asset_id \
             LEFT JOIN public.atlas_block_embeddings e ON e.block_id = b.id \
             WHERE ( \
                CASE \
                  WHEN a.is_reference_archive OR a.visibility = 'owner_only' THEN \
                    (NOT $4 AND a.owner_user_id = $1 AND (NOT a.is_reference_archive OR $5)) \
                  WHEN a.visibility = 'private' THEN \
                    ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN \
                    (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
             ) \
             AND ($6 = '' OR a.dept_code = $6) \
             AND ( \
                ($7 <> '' AND ($7 = ANY(b.topic_tags) OR $7 = ANY(a.topic_tags))) \
                OR ($8 <> '' AND ( \
                    a.title ILIKE ANY($9) OR b.block_title ILIKE ANY($9) OR b.plain_text ILIKE ANY($9) OR \
                    a.search_tsv @@ plainto_tsquery('simple', $8) OR \
                    b.search_tsv @@ plainto_tsquery('simple', $8) \
                )) \
                OR ($7 = '' AND $8 = '') \
                OR e.vec IS NOT NULL \
             ) \
             ORDER BY \
                (CASE WHEN $7 <> '' AND ($7 = ANY(b.topic_tags) OR $7 = ANY(a.topic_tags)) THEN 0 ELSE 1 END), \
                (CASE WHEN $8 <> '' AND (a.title ILIKE ANY($9) OR b.block_title ILIKE ANY($9) OR b.plain_text ILIKE ANY($9)) THEN 0 ELSE 1 END), \
                (CASE WHEN jsonb_array_length(b.headers_json) > 0 THEN 0 ELSE 1 END), \
                a.is_reference_archive ASC, \
                a.updated_at DESC, \
                b.block_index ASC \
             LIMIT $10",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(dept_val)
        .bind(topic_val)
        .bind(q_trim)
        .bind(&kw_pats)
        .bind(limit.clamp(1, 300))
        .fetch_all(self.pool())
        .await
    }

    pub async fn create_atlas_rag_run(
        &self,
        actor_user_id: i64,
        run_kind: &str,
        query_text: &str,
        target_metric: &str,
        period_start: &str,
        period_end: &str,
        dept_code: &str,
        used_reference_archive: bool,
        visibility: &str,
        ai_mode: &str,
        result_json: &Value,
    ) -> Result<AtlasRagRunRow, sqlx::Error> {
        sqlx::query_as::<_, AtlasRagRunRow>(
            "INSERT INTO public.atlas_rag_runs ( \
                actor_user_id, run_kind, query_text, target_metric, period_start, period_end, \
                dept_code, used_reference_archive, visibility, ai_mode, result_json \
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             RETURNING id, public_id, actor_user_id, run_kind, query_text, target_metric, \
                       period_start, period_end, dept_code, used_reference_archive, visibility, \
                       ai_mode, result_json, review_doc_public_id, created_at",
        )
        .bind(actor_user_id)
        .bind(run_kind)
        .bind(query_text)
        .bind(target_metric)
        .bind(period_start)
        .bind(period_end)
        .bind(dept_code)
        .bind(used_reference_archive)
        .bind(visibility)
        .bind(ai_mode)
        .bind(result_json)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_atlas_rag_runs(
        &self,
        v: AtlasViewer,
        limit: i64,
    ) -> Result<Vec<AtlasRagRunSummary>, sqlx::Error> {
        sqlx::query_as::<_, AtlasRagRunSummary>(
            "SELECT id, public_id, actor_user_id, run_kind, query_text, target_metric, \
                    period_start, period_end, dept_code, used_reference_archive, visibility, \
                    ai_mode, review_doc_public_id, created_at \
             FROM public.atlas_rag_runs r \
             WHERE ( \
                CASE \
                  WHEN r.used_reference_archive OR r.visibility = 'owner_only' THEN \
                    (NOT $4 AND r.actor_user_id = $1 AND (NOT r.used_reference_archive OR $5)) \
                  WHEN r.visibility = 'private' THEN \
                    ((NOT $4 AND r.actor_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN r.visibility = 'company' THEN true \
                  ELSE false \
                END \
             ) \
             ORDER BY r.created_at DESC, r.id DESC \
             LIMIT $6",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(limit.clamp(1, 50))
        .fetch_all(self.pool())
        .await
    }

    pub async fn get_atlas_rag_run(
        &self,
        v: AtlasViewer,
        public_id: Uuid,
    ) -> Result<Option<AtlasRagRunRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasRagRunRow>(
            "SELECT id, public_id, actor_user_id, run_kind, query_text, target_metric, \
                    period_start, period_end, dept_code, used_reference_archive, visibility, \
                    ai_mode, result_json, review_doc_public_id, created_at \
             FROM public.atlas_rag_runs r \
             WHERE r.public_id = $6 \
               AND ( \
                CASE \
                  WHEN r.used_reference_archive OR r.visibility = 'owner_only' THEN \
                    (NOT $4 AND r.actor_user_id = $1 AND (NOT r.used_reference_archive OR $5)) \
                  WHEN r.visibility = 'private' THEN \
                    ((NOT $4 AND r.actor_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN r.visibility = 'company' THEN true \
                  ELSE false \
                END \
               )",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(public_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn set_atlas_rag_run_review_doc(
        &self,
        v: AtlasViewer,
        public_id: Uuid,
        review_doc_public_id: Uuid,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.atlas_rag_runs r \
             SET review_doc_public_id = $7 \
             WHERE r.public_id = $6 \
               AND ( \
                CASE \
                  WHEN r.used_reference_archive OR r.visibility = 'owner_only' THEN \
                    (NOT $4 AND r.actor_user_id = $1 AND (NOT r.used_reference_archive OR $5)) \
                  WHEN r.visibility = 'private' THEN \
                    ((NOT $4 AND r.actor_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN r.visibility = 'company' THEN true \
                  ELSE false \
                END \
               )",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(public_id)
        .bind(review_doc_public_id)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn update_atlas_rag_run_result_json(
        &self,
        v: AtlasViewer,
        public_id: Uuid,
        result_json: &Value,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.atlas_rag_runs r \
             SET result_json = $7 \
             WHERE r.public_id = $6 \
               AND ( \
                CASE \
                  WHEN r.used_reference_archive OR r.visibility = 'owner_only' THEN \
                    (NOT $4 AND r.actor_user_id = $1 AND (NOT r.used_reference_archive OR $5)) \
                  WHEN r.visibility = 'private' THEN \
                    ((NOT $4 AND r.actor_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN r.visibility = 'company' THEN true \
                  ELSE false \
                END \
               )",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .bind(v.include_reference)
        .bind(public_id)
        .bind(result_json)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Computes a deterministic SHA-256 fingerprint across all non-reference company assets.
    /// Used so workboard AI enrichment runs ONLY when synced company assets actually changed.
    pub async fn compute_company_assets_fingerprint(
        &self,
        v: AtlasViewer,
    ) -> Result<(String, i64), sqlx::Error> {
        let rows: Vec<(i64, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT a.id, COALESCE(a.content_sha256, ''), a.updated_at \
             FROM public.atlas_assets a \
             WHERE a.is_reference_archive = false \
               AND ( \
                CASE \
                  WHEN a.visibility = 'owner_only' THEN (NOT $4 AND a.owner_user_id = $1) \
                  WHEN a.visibility = 'private' THEN ((NOT $4 AND a.owner_user_id = $1) OR ($2 AND NOT $4)) \
                  WHEN a.visibility = 'team' THEN (a.owner_user_id = $1 OR ($2 AND NOT $4) OR ($3 IS NOT NULL AND a.team_id = $3)) \
                  WHEN a.visibility = 'company' THEN true \
                  ELSE false \
                END \
               ) \
             ORDER BY a.id ASC",
        )
        .bind(v.user_id)
        .bind(v.is_admin)
        .bind(v.team_id)
        .bind(v.is_acting)
        .fetch_all(self.pool())
        .await?;

        use std::fmt::Write as _;
        let mut raw = String::with_capacity(rows.len() * 48);
        for (id, sha, ts) in &rows {
            let _ = writeln!(raw, "{id}:{sha}:{}", ts.timestamp());
        }
        let fp = moa_core::security::sha256_hex(raw.as_bytes());
        Ok((fp, rows.len() as i64))
    }

    pub async fn get_atlas_workboard_snapshot(
        &self,
        scope_key: &str,
    ) -> Result<Option<AtlasWorkboardSnapshotRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasWorkboardSnapshotRow>(
            "SELECT id, scope_key, source_fingerprint, anchor_date, ai_mode, ai_model, \
                    asset_count, changed_asset_count, board_json, synced_at, updated_at \
             FROM public.atlas_workboard_snapshots \
             WHERE scope_key = $1",
        )
        .bind(scope_key)
        .fetch_optional(self.pool())
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_atlas_workboard_snapshot(
        &self,
        scope_key: &str,
        source_fingerprint: &str,
        anchor_date: &str,
        ai_mode: &str,
        ai_model: &str,
        asset_count: i32,
        changed_asset_count: i32,
        board_json: &Value,
    ) -> Result<AtlasWorkboardSnapshotRow, sqlx::Error> {
        sqlx::query_as::<_, AtlasWorkboardSnapshotRow>(
            "INSERT INTO public.atlas_workboard_snapshots ( \
                scope_key, source_fingerprint, anchor_date, ai_mode, ai_model, \
                asset_count, changed_asset_count, board_json, synced_at, updated_at \
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now(), now()) \
             ON CONFLICT (scope_key) DO UPDATE SET \
                source_fingerprint = EXCLUDED.source_fingerprint, \
                anchor_date = EXCLUDED.anchor_date, \
                ai_mode = EXCLUDED.ai_mode, \
                ai_model = EXCLUDED.ai_model, \
                asset_count = EXCLUDED.asset_count, \
                changed_asset_count = EXCLUDED.changed_asset_count, \
                board_json = EXCLUDED.board_json, \
                synced_at = now(), \
                updated_at = now() \
             RETURNING id, scope_key, source_fingerprint, anchor_date, ai_mode, ai_model, \
                       asset_count, changed_asset_count, board_json, synced_at, updated_at",
        )
        .bind(scope_key)
        .bind(source_fingerprint)
        .bind(anchor_date)
        .bind(ai_mode)
        .bind(ai_model)
        .bind(asset_count)
        .bind(changed_asset_count)
        .bind(board_json)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_atlas_workboard_checks(
        &self,
        user_id: i64,
    ) -> Result<Vec<(String, bool)>, sqlx::Error> {
        sqlx::query_as::<_, (String, bool)>(
            "SELECT item_key, checked FROM public.atlas_workboard_checks WHERE user_id = $1",
        )
        .bind(user_id)
        .fetch_all(self.pool())
        .await
    }

    pub async fn set_atlas_workboard_check(
        &self,
        user_id: i64,
        item_key: &str,
        checked: bool,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.atlas_workboard_checks (user_id, item_key, checked, updated_at) \
             VALUES ($1, $2, $3, now()) \
             ON CONFLICT (user_id, item_key) DO UPDATE SET \
                checked = EXCLUDED.checked, \
                updated_at = now()",
        )
        .bind(user_id)
        .bind(item_key)
        .bind(checked)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    // --- Department-Scoped Zero-Duplicate Data Collector ---

    pub async fn list_collector_departments(
        &self,
    ) -> Result<Vec<AtlasCollectorDepartmentRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorDepartmentRow>(
            "SELECT d.dept_code, d.dept_name, d.domain, d.notion_root_id, d.notion_root_label, \
                    d.exclude_keywords, d.default_sensitivity, d.sort_order, d.last_collected_at, \
                    (SELECT COUNT(*) FROM public.atlas_assets a WHERE a.dept_code = d.dept_code AND NOT a.is_reference_archive)::BIGINT AS asset_count, \
                    (SELECT COUNT(*) FROM public.atlas_collector_registry r WHERE r.owner_dept_code = d.dept_code)::BIGINT AS registry_count \
             FROM public.atlas_departments d \
             ORDER BY d.sort_order ASC, d.dept_code ASC",
        )
        .fetch_all(self.pool())
        .await
    }

    pub async fn get_collector_department(
        &self,
        dept_code: &str,
    ) -> Result<Option<AtlasCollectorDepartmentRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorDepartmentRow>(
            "SELECT d.dept_code, d.dept_name, d.domain, d.notion_root_id, d.notion_root_label, \
                    d.exclude_keywords, d.default_sensitivity, d.sort_order, d.last_collected_at, \
                    (SELECT COUNT(*) FROM public.atlas_assets a WHERE a.dept_code = d.dept_code AND NOT a.is_reference_archive)::BIGINT AS asset_count, \
                    (SELECT COUNT(*) FROM public.atlas_collector_registry r WHERE r.owner_dept_code = d.dept_code)::BIGINT AS registry_count \
             FROM public.atlas_departments d \
             WHERE d.dept_code = $1",
        )
        .bind(dept_code)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn find_dept_by_notion_root(
        &self,
        notion_root_id: &str,
    ) -> Result<Option<String>, sqlx::Error> {
        if notion_root_id.is_empty() {
            return Ok(None);
        }
        sqlx::query_scalar::<_, String>(
            "SELECT dept_code FROM public.atlas_departments WHERE notion_root_id = $1 LIMIT 1",
        )
        .bind(notion_root_id)
        .fetch_optional(self.pool())
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_collector_department(
        &self,
        dept_code: &str,
        dept_name: &str,
        domain: &str,
        notion_root_id: &str,
        notion_root_label: &str,
        exclude_keywords: &[String],
        default_sensitivity: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.atlas_departments \
               (dept_code, dept_name, domain, notion_root_id, notion_root_label, exclude_keywords, default_sensitivity, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, now()) \
             ON CONFLICT (dept_code) DO UPDATE SET \
               dept_name = EXCLUDED.dept_name, \
               domain = EXCLUDED.domain, \
               notion_root_id = EXCLUDED.notion_root_id, \
               notion_root_label = EXCLUDED.notion_root_label, \
               exclude_keywords = EXCLUDED.exclude_keywords, \
               default_sensitivity = EXCLUDED.default_sensitivity, \
               updated_at = now()",
        )
        .bind(dept_code)
        .bind(dept_name)
        .bind(domain)
        .bind(notion_root_id)
        .bind(notion_root_label)
        .bind(exclude_keywords)
        .bind(default_sensitivity)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn touch_department_collected_at(&self, dept_code: &str) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE public.atlas_departments SET last_collected_at = now(), updated_at = now() WHERE dept_code = $1",
        )
        .bind(dept_code)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn find_collector_registry_by_key(
        &self,
        canonical_key: &str,
    ) -> Result<Option<AtlasCollectorRegistryRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorRegistryRow>(
            "SELECT canonical_key, source_type, external_id, owner_dept_code, asset_id, \
                    content_sha256, title, status, first_collected_at, last_collected_at \
             FROM public.atlas_collector_registry WHERE canonical_key = $1",
        )
        .bind(canonical_key)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn find_collector_registry_by_sha(
        &self,
        content_sha256: &str,
    ) -> Result<Option<AtlasCollectorRegistryRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorRegistryRow>(
            "SELECT canonical_key, source_type, external_id, owner_dept_code, asset_id, \
                    content_sha256, title, status, first_collected_at, last_collected_at \
             FROM public.atlas_collector_registry WHERE content_sha256 = $1 LIMIT 1",
        )
        .bind(content_sha256)
        .fetch_optional(self.pool())
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_collector_registry(
        &self,
        canonical_key: &str,
        source_type: &str,
        external_id: &str,
        owner_dept_code: &str,
        asset_id: Option<i64>,
        content_sha256: &str,
        title: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.atlas_collector_registry \
               (canonical_key, source_type, external_id, owner_dept_code, asset_id, content_sha256, title, status, first_collected_at, last_collected_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', now(), now()) \
             ON CONFLICT (canonical_key) DO UPDATE SET \
               asset_id = COALESCE(EXCLUDED.asset_id, public.atlas_collector_registry.asset_id), \
               content_sha256 = EXCLUDED.content_sha256, \
               title = EXCLUDED.title, \
               last_collected_at = now()",
        )
        .bind(canonical_key)
        .bind(source_type)
        .bind(external_id)
        .bind(owner_dept_code)
        .bind(asset_id)
        .bind(content_sha256)
        .bind(title)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn insert_collector_run(
        &self,
        dept_code: &str,
        source_mode: &str,
        actor_user_id: i64,
        total_seen: i32,
        inserted_count: i32,
        updated_count: i32,
        skipped_unchanged: i32,
        skipped_cross_dept: i32,
        skipped_duplicate_content: i32,
        skipped_security: i32,
        detail_json: &Value,
    ) -> Result<AtlasCollectorRunRow, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorRunRow>(
            "INSERT INTO public.atlas_collector_runs \
               (dept_code, source_mode, actor_user_id, total_seen, inserted_count, updated_count, \
                skipped_unchanged, skipped_cross_dept, skipped_duplicate_content, skipped_security, detail_json) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             RETURNING id, public_id, dept_code, source_mode, actor_user_id, total_seen, inserted_count, \
                       updated_count, skipped_unchanged, skipped_cross_dept, skipped_duplicate_content, \
                       skipped_security, detail_json, created_at",
        )
        .bind(dept_code)
        .bind(source_mode)
        .bind(actor_user_id)
        .bind(total_seen)
        .bind(inserted_count)
        .bind(updated_count)
        .bind(skipped_unchanged)
        .bind(skipped_cross_dept)
        .bind(skipped_duplicate_content)
        .bind(skipped_security)
        .bind(detail_json)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_collector_runs(
        &self,
        limit: i64,
    ) -> Result<Vec<AtlasCollectorRunRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorRunRow>(
            "SELECT id, public_id, dept_code, source_mode, actor_user_id, total_seen, inserted_count, \
                    updated_count, skipped_unchanged, skipped_cross_dept, skipped_duplicate_content, \
                    skipped_security, detail_json, created_at \
             FROM public.atlas_collector_runs ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 50))
        .fetch_all(self.pool())
        .await
    }

    pub async fn list_collector_registry_recent(
        &self,
        limit: i64,
    ) -> Result<Vec<AtlasCollectorRegistryRow>, sqlx::Error> {
        sqlx::query_as::<_, AtlasCollectorRegistryRow>(
            "SELECT canonical_key, source_type, external_id, owner_dept_code, asset_id, \
                    content_sha256, title, status, first_collected_at, last_collected_at \
             FROM public.atlas_collector_registry ORDER BY last_collected_at DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 100))
        .fetch_all(self.pool())
        .await
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasCollectorDepartmentRow {
    pub dept_code: String,
    pub dept_name: String,
    pub domain: String,
    pub notion_root_id: String,
    pub notion_root_label: String,
    pub exclude_keywords: Vec<String>,
    pub default_sensitivity: String,
    pub sort_order: i32,
    pub last_collected_at: Option<DateTime<Utc>>,
    pub asset_count: i64,
    pub registry_count: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasCollectorRegistryRow {
    pub canonical_key: String,
    pub source_type: String,
    pub external_id: String,
    pub owner_dept_code: String,
    pub asset_id: Option<i64>,
    pub content_sha256: String,
    pub title: String,
    pub status: String,
    pub first_collected_at: DateTime<Utc>,
    pub last_collected_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasCollectorRunRow {
    pub id: i64,
    pub public_id: Uuid,
    pub dept_code: String,
    pub source_mode: String,
    pub actor_user_id: Option<i64>,
    pub total_seen: i32,
    pub inserted_count: i32,
    pub updated_count: i32,
    pub skipped_unchanged: i32,
    pub skipped_cross_dept: i32,
    pub skipped_duplicate_content: i32,
    pub skipped_security: i32,
    pub detail_json: Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasWorkboardSnapshotRow {
    pub id: i64,
    pub scope_key: String,
    pub source_fingerprint: String,
    pub anchor_date: String,
    pub ai_mode: String,
    pub ai_model: String,
    pub asset_count: i32,
    pub changed_asset_count: i32,
    pub board_json: Value,
    pub synced_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AtlasUnembeddedBlock {
    pub block_id: i64,
    pub asset_id: i64,
    pub asset_title: String,
    pub block_title: String,
    pub location_label: String,
    pub plain_text: String,
    pub sensitivity_flags: Value,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AtlasRagDbCandidate {
    pub block_id: i64,
    pub asset_id: i64,
    pub asset_public_id: Uuid,
    pub source_system: String,
    pub asset_title: String,
    pub dept_code: String,
    pub folder_trail: String,
    pub external_url: String,
    pub is_reference_archive: bool,
    pub block_index: i32,
    pub block_kind: String,
    pub block_title: String,
    pub location_label: String,
    pub headers_json: Value,
    pub rows_json: Value,
    pub plain_text: String,
    pub period_months: Vec<String>,
    pub topic_tags: Vec<String>,
    pub vec: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasRagRunSummary {
    pub id: i64,
    pub public_id: Uuid,
    pub actor_user_id: i64,
    pub run_kind: String,
    pub query_text: String,
    pub target_metric: String,
    pub period_start: String,
    pub period_end: String,
    pub dept_code: String,
    pub used_reference_archive: bool,
    pub visibility: String,
    pub ai_mode: String,
    pub review_doc_public_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct AtlasRagRunRow {
    pub id: i64,
    pub public_id: Uuid,
    pub actor_user_id: i64,
    pub run_kind: String,
    pub query_text: String,
    pub target_metric: String,
    pub period_start: String,
    pub period_end: String,
    pub dept_code: String,
    pub used_reference_archive: bool,
    pub visibility: String,
    pub ai_mode: String,
    pub result_json: Value,
    pub review_doc_public_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}
