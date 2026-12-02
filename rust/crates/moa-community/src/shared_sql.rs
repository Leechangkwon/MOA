use std::collections::{HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Executor, PgPool, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use moa_core::authz::{
    can_admin, can_community_write, can_read_item, is_valid_role, PermissionSpec, ROLE_MANAGER,
};
use moa_db::models::UserRow;

/// Lateral subquery fragment resolving the highest inherited or direct share rank
/// (`0 = none`, `1 = view`, `2 = edit`) for viewer `$1` on page alias `p`.
/// Mirrors `COMMUNITY_SHARE_RANK_SQL` in `src/community/routes.php`.
pub const COMMUNITY_SHARE_RANK_SQL: &str = r#"
LEFT JOIN LATERAL (
    WITH RECURSIVE anc AS (
        SELECT p.id AS pid, 0 AS depth
        UNION ALL
        SELECT par.parent_page_id, anc.depth + 1
          FROM anc
          JOIN community.pages par ON par.id = anc.pid
         WHERE par.parent_page_id IS NOT NULL
           AND anc.depth < 16
           AND par.deleted_at IS NULL
    ),
    matched AS (
        SELECT ps.level,
               CASE ps.level WHEN 'edit' THEN 2 WHEN 'view' THEN 1 ELSE 0 END AS rnk,
               (anc.depth = 0) AS direct_user
          FROM anc
          JOIN community.page_shares ps ON ps.page_id = anc.pid
         WHERE ps.user_id = $1
        UNION ALL
        SELECT ps.level,
               CASE ps.level WHEN 'edit' THEN 2 WHEN 'view' THEN 1 ELSE 0 END AS rnk,
               false AS direct_user
          FROM anc
          JOIN community.page_shares ps ON ps.page_id = anc.pid
          JOIN community.share_group_members gm ON gm.group_id = ps.group_id
          JOIN community.share_groups g ON g.id = gm.group_id
         WHERE gm.user_id = $1
           AND g.deleted_at IS NULL
           AND (anc.depth = 0 OR p.form_view_id IS NULL)
    )
    SELECT CASE max(rnk) WHEN 2 THEN 'edit' WHEN 1 THEN 'view' ELSE NULL END AS share_level,
           COALESCE(max(rnk), 0)::int AS share_rank,
           CASE WHEN max(rnk) > 0 THEN $1::bigint ELSE NULL END AS share_user_id,
           COALESCE(bool_or(direct_user), false) AS form_direct_share
      FROM matched
) sr ON true
"#;

/// Pushes the same lateral share-rank join onto a `QueryBuilder` using bound `$N` parameters.
pub fn push_share_rank_join(qb: &mut QueryBuilder<'_, Postgres>, viewer_id: i64) {
    qb.push(
        " LEFT JOIN LATERAL (\
            WITH RECURSIVE anc AS (\
                SELECT p.id AS pid, 0 AS depth \
                UNION ALL \
                SELECT par.parent_page_id, anc.depth + 1 \
                  FROM anc JOIN community.pages par ON par.id = anc.pid \
                 WHERE par.parent_page_id IS NOT NULL AND anc.depth < 16 AND par.deleted_at IS NULL\
            ), matched AS (\
                SELECT ps.level, CASE ps.level WHEN 'edit' THEN 2 WHEN 'view' THEN 1 ELSE 0 END AS rnk, (anc.depth = 0) AS direct_user \
                  FROM anc JOIN community.page_shares ps ON ps.page_id = anc.pid \
                 WHERE ps.user_id = ",
    );
    qb.push_bind(viewer_id);
    qb.push(
        " UNION ALL \
                SELECT ps.level, CASE ps.level WHEN 'edit' THEN 2 WHEN 'view' THEN 1 ELSE 0 END AS rnk, false AS direct_user \
                  FROM anc \
                  JOIN community.page_shares ps ON ps.page_id = anc.pid \
                  JOIN community.share_group_members gm ON gm.group_id = ps.group_id \
                  JOIN community.share_groups g ON g.id = gm.group_id \
                 WHERE gm.user_id = ",
    );
    qb.push_bind(viewer_id);
    qb.push(
        " AND g.deleted_at IS NULL AND (anc.depth = 0 OR p.form_view_id IS NULL)\
            ) \
            SELECT CASE max(rnk) WHEN 2 THEN 'edit' WHEN 1 THEN 'view' ELSE NULL END AS share_level, \
                   COALESCE(max(rnk), 0)::int AS share_rank, \
                   CASE WHEN max(rnk) > 0 THEN ",
    );
    qb.push_bind(viewer_id);
    qb.push(
        "::bigint ELSE NULL END AS share_user_id, \
                   COALESCE(bool_or(direct_user), false) AS form_direct_share \
              FROM matched\
        ) sr ON true ",
    );
}

/// SQL expression computing a page's base visibility (`published` -> `published_from`).
pub const COMMUNITY_BASE_VISIBILITY_SQL: &str =
    "CASE WHEN p.visibility = 'published' THEN p.published_from ELSE p.visibility END";

/// Row returned from `community.spaces`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct SpaceRow {
    pub id: i64,
    pub kind: String,
    pub owner_user_id: Option<i64>,
    pub team_id: Option<i64>,
    pub name: String,
    pub description: String,
    pub access_level: String,
    pub notice: bool,
    pub board_kind: Option<String>,
    pub area: String,
    pub is_active: bool,
    pub web_publish_allowed: bool,
    pub post_count: i32,
    pub created_by: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Full hydrated page row matching `community_page_row_sql` in `src/community/routes.php`.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PageRow {
    pub id: i64,
    pub public_id: Uuid,
    pub space_id: i64,
    pub parent_page_id: Option<i64>,
    pub position: i32,
    pub title: String,
    pub icon: Option<String>,
    pub font: String,
    pub small_text: bool,
    pub full_width: bool,
    pub visibility: String,
    pub doc: Option<Value>,
    pub doc_version: i32,
    pub plain_text: String,
    pub block_count: i32,
    pub author_id: Option<i64>,
    pub last_edited_by: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub deleted_by: Option<i64>,
    pub purge_after: Option<DateTime<Utc>>,
    pub view_count: i32,
    pub status: Option<String>,
    pub assignee_id: Option<i64>,
    pub due_date: Option<NaiveDate>,
    pub start_date: Option<NaiveDate>,
    pub database_id: Option<i64>,
    pub properties: Option<Value>,
    pub purged_at: Option<DateTime<Utc>>,
    pub published_board_id: Option<i64>,
    pub published_from: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub published_by: Option<i64>,
    pub hidden_at: Option<DateTime<Utc>>,
    pub hidden_by: Option<i64>,
    pub resolved: bool,
    pub verified_by: Option<i64>,
    pub verified_at: Option<DateTime<Utc>>,
    pub verify_expires_at: Option<DateTime<Utc>>,
    pub page_kind: String,
    pub form_view_id: Option<String>,
    pub form_anonymous: Option<bool>,
    pub public_form_response: bool,
    pub external_key: Option<String>,
    pub external_missing: bool,
    pub external_connector_id: Option<i64>,
    pub ai_allowed_version: Option<i32>,
    pub work_item_type: String,
    pub approval_state: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
    // Joined space metadata
    pub space_kind: String,
    pub space_owner_user_id: Option<i64>,
    pub space_team_id: Option<i64>,
    pub space_name: String,
    pub space_access_level: String,
    pub space_notice: bool,
    pub space_board_kind: Option<String>,
    pub space_area: String,
    pub space_is_active: bool,
    pub web_publish_allowed: bool,
    // Joined owner/author/editor/assignee/verifier
    pub owner_team_id: Option<i64>,
    pub owner_username: Option<String>,
    pub owner_display_name: Option<String>,
    pub author_username: Option<String>,
    pub author_display_name: Option<String>,
    pub author_team_id: Option<i64>,
    pub editor_username: Option<String>,
    pub editor_display_name: Option<String>,
    pub assignee_username: Option<String>,
    pub assignee_display_name: Option<String>,
    pub verifier_username: Option<String>,
    pub verifier_display_name: Option<String>,
    pub verify_state: String,
    // Joined published board metadata
    pub pub_kind: Option<String>,
    pub pub_access_level: Option<String>,
    pub pub_team_id: Option<i64>,
    pub pub_name: Option<String>,
    pub pub_is_active: Option<bool>,
    pub pub_board_kind: Option<String>,
    pub pub_area: Option<String>,
    // Joined database metadata
    pub db_self_id: Option<i64>,
    pub db_self_public_id: Option<Uuid>,
    pub db_self_schema: Option<Value>,
    pub db_self_views: Option<Value>,
    pub db_self_purpose: Option<String>,
    pub db_self_color: Option<String>,
    pub db_row_public_id: Option<Uuid>,
    pub db_row_page_public_id: Option<Uuid>,
    pub db_row_title: Option<String>,
    pub db_row_schema: Option<Value>,
    pub db_row_purpose: Option<String>,
    // Viewer share/favorite state
    pub share_rank: i32,
    pub share_level: Option<String>,
    pub share_user_id: Option<i64>,
    pub form_direct_share: bool,
    pub is_favorite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BreadcrumbItem {
    pub public_id: Uuid,
    pub title: String,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PageSummaryRow {
    pub id: i64,
    pub public_id: Uuid,
    pub space_id: i64,
    pub parent_page_id: Option<i64>,
    pub position: i32,
    pub title: String,
    pub icon: Option<String>,
    pub visibility: String,
    pub status: Option<String>,
    pub page_kind: String,
    pub updated_at: DateTime<Utc>,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ShareEntry {
    pub user_id: Option<i64>,
    pub group_id: Option<i64>,
    pub level: String,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub group_name: Option<String>,
    pub group_public_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct WorkProjectSummary {
    pub database_id: i64,
    pub database_public_id: Uuid,
    pub page_id: i64,
    pub public_id: Uuid,
    pub title: String,
    pub icon: Option<String>,
    pub space_id: i64,
    pub space_name: String,
    pub space_kind: String,
    pub color: Option<String>,
    pub open_count: i64,
    pub done_count: i64,
    pub total_count: i64,
    pub latest_status: Option<String>,
    pub latest_note: Option<String>,
    pub latest_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct BacklinkRow {
    pub public_id: Uuid,
    pub title: String,
    pub icon: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct LinkTitleRow {
    pub public_id: Uuid,
    pub title: String,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct FileTitleInfo {
    pub public_id: Uuid,
    pub original_name: String,
    pub size_bytes: i64,
    pub mime: String,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub uploaded_by: i64,
    pub scan_status: String,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AttachmentInfo {
    pub id: i64,
    pub public_id: Uuid,
    pub page_id: i64,
    pub original_name: String,
    pub ext: String,
    pub mime: String,
    pub size_bytes: i64,
    pub scan_status: String,
    pub has_sensitive: bool,
    pub uploaded_by: Option<i64>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PaletteColorRow {
    pub name: String,
    pub light_hex: String,
    pub dark_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AssigneeCandidateRow {
    pub id: i64,
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub team_id: Option<i64>,
}

/// Loads effective `PermissionSpec` rows for `role` from `public.permissions`.
pub async fn load_user_permissions(
    pool: &PgPool,
    role: &str,
) -> Result<Vec<PermissionSpec>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        access_level: String,
        can_read: bool,
        can_upload: bool,
    }
    let rows = sqlx::query_as::<_, Row>(
        "SELECT access_level, can_read, can_upload FROM permissions WHERE role = $1",
    )
    .bind(role)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| PermissionSpec {
            access_level: r.access_level,
            can_read: r.can_read,
            can_upload: r.can_upload,
        })
        .collect())
}

/// Returns the canonical `SELECT ... FROM community.pages p ...` SQL statement.
/// Parameter `$1` is ALWAYS the viewer user id (`-1` when inactive).
pub fn community_page_row_sql(include_doc: bool) -> String {
    let doc_col = if include_doc {
        "p.doc AS doc"
    } else {
        "NULL::jsonb AS doc"
    };
    format!(
        r#"
SELECT p.id, p.public_id, p.space_id, p.parent_page_id, p.position,
       p.title, p.icon, p.font, p.small_text, p.full_width, p.visibility,
       {doc_col}, p.doc_version, p.plain_text, p.block_count,
       p.author_id, p.last_edited_by, p.created_at, p.updated_at,
       p.deleted_at, p.deleted_by, p.purge_after, p.view_count,
       p.status, p.assignee_id, p.due_date, p.start_date,
       p.database_id, p.properties, p.purged_at,
       p.published_board_id, p.published_from, p.published_at, p.published_by,
       p.hidden_at, p.hidden_by, p.resolved,
       p.verified_by, p.verified_at, p.verify_expires_at, p.page_kind,
       p.form_view_id, p.form_anonymous, p.public_form_response,
       p.external_key, p.external_missing, p.external_connector_id,
       aip.version AS ai_allowed_version,
       p.work_item_type, p.approval_state, p.completed_at,
       s.kind AS space_kind, s.owner_user_id AS space_owner_user_id, s.team_id AS space_team_id,
       s.name AS space_name, s.access_level AS space_access_level, s.notice AS space_notice,
       s.board_kind AS space_board_kind, s.area AS space_area, s.is_active AS space_is_active,
       s.web_publish_allowed AS web_publish_allowed,
       owner.team_id AS owner_team_id, owner.username AS owner_username, owner.display_name AS owner_display_name,
       author.username AS author_username, author.display_name AS author_display_name, author.team_id AS author_team_id,
       editor.username AS editor_username, editor.display_name AS editor_display_name,
       assignee.username AS assignee_username, assignee.display_name AS assignee_display_name,
       verifier.username AS verifier_username, verifier.display_name AS verifier_display_name,
       CASE WHEN p.verified_at IS NULL THEN 'none'
            WHEN p.verify_expires_at IS NOT NULL AND p.verify_expires_at <= now() THEN 'expired'
            ELSE 'verified' END AS verify_state,
       pb.kind AS pub_kind, pb.access_level AS pub_access_level, pb.team_id AS pub_team_id,
       pb.name AS pub_name, pb.is_active AS pub_is_active, pb.board_kind AS pub_board_kind, pb.area AS pub_area,
       dbself.id AS db_self_id, dbself.public_id AS db_self_public_id,
       dbself.schema AS db_self_schema, dbself.views AS db_self_views,
       dbself.purpose AS db_self_purpose, dbself.color AS db_self_color,
       dbrow.public_id AS db_row_public_id, dbpage.public_id AS db_row_page_public_id,
       dbpage.title AS db_row_title, dbrow.schema AS db_row_schema, dbrow.purpose AS db_row_purpose,
       COALESCE(sr.share_rank, 0)::int AS share_rank,
       sr.share_level AS share_level,
       sr.share_user_id AS share_user_id,
       COALESCE(sr.form_direct_share, false) AS form_direct_share,
       (pf.page_id IS NOT NULL) AS is_favorite
  FROM community.pages p
  JOIN community.spaces s ON s.id = p.space_id
  LEFT JOIN public.users owner ON owner.id = s.owner_user_id
  LEFT JOIN public.users author ON author.id = p.author_id
  LEFT JOIN public.users editor ON editor.id = p.last_edited_by
  LEFT JOIN public.users assignee ON assignee.id = p.assignee_id
  LEFT JOIN public.users verifier ON verifier.id = p.verified_by
  LEFT JOIN community.spaces pb ON pb.id = p.published_board_id
  LEFT JOIN community.databases dbself ON dbself.page_id = p.id
  LEFT JOIN community.databases dbrow ON dbrow.id = p.database_id
  LEFT JOIN community.pages dbpage ON dbpage.id = dbrow.page_id
  LEFT JOIN community.ai_page_permissions aip ON aip.page_id = p.id
  LEFT JOIN community.page_favorites pf ON pf.page_id = p.id AND pf.user_id = $1
  {COMMUNITY_SHARE_RANK_SQL}
"#
    )
}

pub fn effective_share_viewer_id(viewer: &UserRow) -> i64 {
    if viewer.is_active {
        viewer.id
    } else {
        -1
    }
}

/// Fetches a live page row (with `doc`) by UUID `public_id`.
pub async fn community_page_row(
    pool: &PgPool,
    public_id: Uuid,
    viewer: &UserRow,
) -> Result<Option<PageRow>, sqlx::Error> {
    let sql = format!(
        "{} WHERE p.public_id = $2 AND p.deleted_at IS NULL",
        community_page_row_sql(true)
    );
    sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(public_id)
        .fetch_optional(pool)
        .await
}

/// Fetches a live page row without `doc` (for view shells / metadata / checks).
pub async fn community_page_row_nodoc(
    pool: &PgPool,
    public_id: Uuid,
    viewer: &UserRow,
) -> Result<Option<PageRow>, sqlx::Error> {
    let sql = format!(
        "{} WHERE p.public_id = $2 AND p.deleted_at IS NULL",
        community_page_row_sql(false)
    );
    sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(public_id)
        .fetch_optional(pool)
        .await
}

/// Fetches a page row by internal numeric `id` (supports `include_deleted` and `FOR NO KEY UPDATE`).
pub async fn community_page_row_by_id<'e, E>(
    ex: E,
    page_id: i64,
    viewer: &UserRow,
    include_doc: bool,
    include_deleted: bool,
    for_no_key_update: bool,
) -> Result<Option<PageRow>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let del = if include_deleted {
        ""
    } else {
        " AND p.deleted_at IS NULL"
    };
    let lock = if for_no_key_update {
        " FOR NO KEY UPDATE OF p"
    } else {
        ""
    };
    let sql = format!(
        "{} WHERE p.id = $2{del}{lock}",
        community_page_row_sql(include_doc)
    );
    sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(page_id)
        .fetch_optional(ex)
        .await
}

/// Batch fetches live page rows without `doc` by internal numeric IDs.
pub async fn community_page_rows_nodoc(
    pool: &PgPool,
    ids: &[i64],
    viewer: &UserRow,
) -> Result<Vec<PageRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "{} WHERE p.id = ANY($2) AND p.deleted_at IS NULL",
        community_page_row_sql(false)
    );
    sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Batch fetches live page rows without `doc` by public UUIDs.
pub async fn community_page_rows_by_public_ids_nodoc(
    pool: &PgPool,
    public_ids: &[Uuid],
    viewer: &UserRow,
) -> Result<Vec<PageRow>, sqlx::Error> {
    if public_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "{} WHERE p.public_id = ANY($2) AND p.deleted_at IS NULL",
        community_page_row_sql(false)
    );
    sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(public_ids)
        .fetch_all(pool)
        .await
}

/// Pushes a SQL predicate matching readable spaces (`kind='board'`) onto `QueryBuilder`
/// (`b` alias) matching PHP `community_board_read_sql`.
pub fn push_board_read_sql(
    qb: &mut QueryBuilder<'_, Postgres>,
    alias: &str,
    user: &UserRow,
    perms: &[PermissionSpec],
) {
    let mut simple_levels: Vec<&'static str> = Vec::new();
    for lvl in ["public", "internal", "admin-only"] {
        if perms
            .iter()
            .any(|p| p.access_level == lvl && p.can_read)
        {
            simple_levels.push(lvl);
        }
    }
    let team_allowed = perms
        .iter()
        .any(|p| p.access_level == "team" && p.can_read)
        && (can_admin(&user.role) || user.team_id.is_some());

    qb.push("(");
    let mut wrote = false;
    if !simple_levels.is_empty() {
        qb.push(format!("{alias}.access_level = ANY("));
        let owned: Vec<String> = simple_levels.into_iter().map(str::to_string).collect();
        qb.push_bind(owned);
        qb.push(")");
        wrote = true;
    }
    if team_allowed {
        if wrote {
            qb.push(" OR ");
        }
        if can_admin(&user.role) {
            qb.push(format!("{alias}.access_level = 'team'"));
        } else {
            qb.push(format!("({alias}.access_level = 'team' AND {alias}.team_id = "));
            qb.push_bind(user.team_id);
            qb.push(")");
        }
        wrote = true;
    }
    if !wrote {
        qb.push("false");
    }
    qb.push(")");
}

/// Pushes board moderator SQL predicate onto `QueryBuilder` (`alias` is board `spaces` alias).
pub fn push_board_moderate_sql(
    qb: &mut QueryBuilder<'_, Postgres>,
    alias: &str,
    user: &UserRow,
    include_admin: bool,
) {
    if include_admin && can_admin(&user.role) {
        qb.push("true");
        return;
    }
    if user.role == ROLE_MANAGER {
        if let Some(tid) = user.team_id {
            qb.push(format!(
                "({alias}.access_level = 'team' AND {alias}.team_id = "
            ));
            qb.push_bind(tid);
            qb.push(")");
            return;
        }
    }
    qb.push("false");
}

/// Pushes the exact page visibility WHERE clause (`community_visible_pages_where` /
/// `community_search_pages_where`) onto `QueryBuilder`.
/// Assumes query defines aliases `p` (`community.pages`), `s` (`community.spaces`),
/// `owner` (`public.users`), `pb` (`community.spaces`), and `sr` (`COMMUNITY_SHARE_RANK_SQL`).
pub fn push_visible_pages_where(
    qb: &mut QueryBuilder<'_, Postgres>,
    user: &UserRow,
    perms: &[PermissionSpec],
    include_admin: bool,
) {
    let is_adm = include_admin && can_admin(&user.role);
    let can_write = can_community_write(&user.role);
    let viewer_active = user.is_active;
    let uid = user.id;
    let tid = user.team_id;

    qb.push("((");

    // 1. Personal space
    qb.push("s.kind = 'personal' AND (s.owner_user_id = ");
    qb.push_bind(uid);
    if is_adm {
        qb.push(" OR true");
    }
    qb.push(" OR (p.visibility IN ('private','team','internal') AND (");
    qb.push("(p.visibility = 'team' AND ");
    qb.push_bind(tid);
    qb.push("::bigint IS NOT NULL AND owner.team_id = ");
    qb.push_bind(tid);
    qb.push(") OR (p.visibility = 'internal' AND ");
    qb.push_bind(can_write);
    qb.push(") OR (COALESCE(sr.share_rank, 0) > 0 AND ");
    qb.push_bind(viewer_active);
    qb.push("))) OR (p.visibility = 'published' AND (");
    qb.push("(p.published_from = 'team' AND ");
    qb.push_bind(tid);
    qb.push("::bigint IS NOT NULL AND owner.team_id = ");
    qb.push_bind(tid);
    qb.push(") OR (p.published_from = 'internal' AND ");
    qb.push_bind(can_write);
    qb.push(") OR (COALESCE(sr.share_rank, 0) > 0 AND ");
    qb.push_bind(viewer_active);
    qb.push(") OR (p.hidden_at IS NULL AND pb.id IS NOT NULL AND pb.kind = 'board' AND ");
    push_board_read_sql(qb, "pb", user, perms);
    qb.push(") OR (p.hidden_at IS NOT NULL AND pb.id IS NOT NULL AND pb.kind = 'board' AND ");
    push_board_moderate_sql(qb, "pb", user, include_admin);
    qb.push("))))");

    // 2. Team space
    qb.push(" OR (s.kind = 'team' AND (");
    if is_adm {
        qb.push("true OR ");
    }
    qb.push("(");
    qb.push_bind(tid);
    qb.push("::bigint IS NOT NULL AND s.team_id = ");
    qb.push_bind(tid);
    qb.push(") OR (COALESCE(sr.share_rank, 0) > 0 AND ");
    qb.push_bind(viewer_active);
    qb.push(")))");

    // 3. Board space
    qb.push(" OR (s.kind = 'board' AND (");
    qb.push("(p.hidden_at IS NULL AND (");
    push_board_read_sql(qb, "s", user, perms);
    qb.push(" OR p.author_id = ");
    qb.push_bind(uid);
    qb.push(")) OR (p.hidden_at IS NOT NULL AND (p.author_id = ");
    qb.push_bind(uid);
    qb.push(" OR ");
    push_board_moderate_sql(qb, "s", user, include_admin);
    qb.push("))))");

    qb.push(")");

    // 4. Form response narrow scope
    qb.push(" AND (p.form_view_id IS NULL");
    if is_adm {
        qb.push(" OR true");
    }
    qb.push(" OR (s.kind = 'team' AND ");
    qb.push_bind(tid);
    qb.push("::bigint IS NOT NULL AND s.team_id = ");
    qb.push_bind(tid);
    qb.push(") OR (s.kind = 'personal' AND s.owner_user_id = ");
    qb.push_bind(uid);
    qb.push(") OR (COALESCE(sr.share_rank, 0) > 0 AND ");
    qb.push_bind(viewer_active);
    qb.push(" AND COALESCE(sr.form_direct_share, false))");
    qb.push(" OR (COALESCE(p.form_anonymous, false) = false AND p.public_form_response = false AND p.author_id = ");
    qb.push_bind(uid);
    qb.push(")))");
}

/// Shortcut for `push_visible_pages_where(..., include_admin = true)`.
pub fn community_visible_pages_where(
    qb: &mut QueryBuilder<'_, Postgres>,
    user: &UserRow,
    perms: &[PermissionSpec],
) {
    push_visible_pages_where(qb, user, perms, true);
}

/// Shortcut for `push_visible_pages_where(..., include_admin = false)` (search / recent / mentions).
pub fn community_search_pages_where(
    qb: &mut QueryBuilder<'_, Postgres>,
    user: &UserRow,
    perms: &[PermissionSpec],
) {
    push_visible_pages_where(qb, user, perms, false);
}

/// Fetches a single space row by id.
pub async fn community_space_row(
    pool: &PgPool,
    space_id: i64,
) -> Result<Option<SpaceRow>, sqlx::Error> {
    sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
         FROM community.spaces WHERE id = $1",
    )
    .bind(space_id)
    .fetch_optional(pool)
    .await
}

/// Fetches the current user's personal space if it already exists.
pub async fn community_my_personal_space(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<SpaceRow>, sqlx::Error> {
    sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
         FROM community.spaces WHERE kind = 'personal' AND owner_user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Ensures the user's personal space exists (race-safe via `spaces_personal_owner_uidx`).
/// Mirrors `community_create_personal_space` in `src/community/routes.php`.
pub async fn ensure_personal_space(
    pool: &PgPool,
    user: &UserRow,
) -> Result<(SpaceRow, bool), sqlx::Error> {
    if let Some(existing) = community_my_personal_space(pool, user.id).await? {
        return Ok((existing, false));
    }
    let trimmed_un: String = user.username.chars().take(40).collect();
    let space_name = format!("{trimmed_un} 의 공간");

    let inserted = sqlx::query_as::<_, SpaceRow>(
        "INSERT INTO community.spaces (kind, owner_user_id, name, description, access_level, notice, created_by) \
         VALUES ('personal', $1, $2, '나만 보는 개인 업무 공간입니다.', 'admin-only', false, $1) \
         ON CONFLICT (owner_user_id) WHERE kind = 'personal' DO NOTHING \
         RETURNING id, kind, owner_user_id, team_id, name, description, access_level, \
                   notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                   created_by, created_at, updated_at",
    )
    .bind(user.id)
    .bind(&space_name)
    .fetch_optional(pool)
    .await?;

    if let Some(row) = inserted {
        return Ok((row, true));
    }
    let row = community_my_personal_space(pool, user.id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    Ok((row, false))
}

/// Ensures a team space exists for `team_id` (race-safe via `spaces_team_uidx`).
pub async fn ensure_team_space(
    pool: &PgPool,
    team_id: i64,
    actor_id: i64,
) -> Result<Option<SpaceRow>, sqlx::Error> {
    if let Some(existing) = sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
         FROM community.spaces WHERE kind = 'team' AND team_id = $1",
    )
    .bind(team_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(Some(existing));
    }

    let team_name: Option<String> = sqlx::query_scalar("SELECT name FROM teams WHERE id = $1")
        .bind(team_id)
        .fetch_optional(pool)
        .await?;
    let Some(team_name) = team_name else {
        return Ok(None);
    };
    let name: String = team_name.chars().take(50).collect();

    let inserted = sqlx::query_as::<_, SpaceRow>(
        "INSERT INTO community.spaces (kind, team_id, name, description, access_level, notice, created_by) \
         VALUES ('team', $1, $2, '', 'team', false, $3) \
         ON CONFLICT DO NOTHING \
         RETURNING id, kind, owner_user_id, team_id, name, description, access_level, \
                   notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                   created_by, created_at, updated_at",
    )
    .bind(team_id)
    .bind(&name)
    .bind(actor_id)
    .fetch_optional(pool)
    .await?;

    if inserted.is_some() {
        return Ok(inserted);
    }

    sqlx::query_as::<_, SpaceRow>(
        "SELECT id, kind, owner_user_id, team_id, name, description, access_level, \
                notice, board_kind, area, is_active, web_publish_allowed, post_count, \
                created_by, created_at, updated_at \
         FROM community.spaces WHERE kind = 'team' AND team_id = $1",
    )
    .bind(team_id)
    .fetch_optional(pool)
    .await
}

/// Checks if a viewer can enter/list `space_id` (`community_space_gate`).
pub async fn community_space_gate(
    pool: &PgPool,
    space_id: i64,
    user: &UserRow,
    perms: &[PermissionSpec],
) -> Result<(Option<SpaceRow>, bool, &'static str), sqlx::Error> {
    let Some(space) = community_space_row(pool, space_id).await? else {
        return Ok((None, false, "not_found"));
    };
    match space.kind.as_str() {
        "personal" => {
            if space.owner_user_id == Some(user.id) {
                return Ok((Some(space), true, "owner"));
            }
            if can_admin(&user.role) {
                return Ok((Some(space), true, "admin_all"));
            }
            // Check if the user has any readable page in this personal space
            let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
                "SELECT 1 FROM community.pages p \
                 JOIN community.spaces s ON s.id = p.space_id \
                 LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
                 LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
            );
            push_share_rank_join(&mut qb, effective_share_viewer_id(user));
            qb.push(" WHERE p.space_id = ");
            qb.push_bind(space_id);
            qb.push(" AND p.deleted_at IS NULL AND ");
            push_visible_pages_where(&mut qb, user, perms, false);
            qb.push(" LIMIT 1");
            let has_visible: Option<i32> = qb.build_query_scalar().fetch_optional(pool).await?;
            if has_visible.is_some() {
                Ok((Some(space), true, "shared"))
            } else {
                Ok((Some(space), false, "not_owner"))
            }
        }
        "team" => {
            if user.team_id.is_some() && user.team_id == space.team_id {
                Ok((Some(space), true, "team_member"))
            } else if can_admin(&user.role) {
                Ok((Some(space), true, "admin_all"))
            } else {
                Ok((Some(space), false, "not_member"))
            }
        }
        "board" => {
            let ok = can_read_item(
                &user.role,
                user.id,
                user.team_id,
                perms,
                &space.access_level,
                space.team_id,
                0,
            );
            if ok {
                Ok((Some(space), true, "board"))
            } else {
                Ok((Some(space), false, "role_not_permitted"))
            }
        }
        _ => Ok((Some(space), false, "not_found")),
    }
}

/// Computes visible ancestor breadcrumbs from root down to `row` (excluding `row` itself).
pub async fn community_breadcrumb(
    pool: &PgPool,
    row: &PageRow,
    viewer: &UserRow,
) -> Result<Vec<BreadcrumbItem>, sqlx::Error> {
    let Some(parent_id) = row.parent_page_id else {
        return Ok(Vec::new());
    };
    let mut map = community_breadcrumbs_many(pool, &[parent_id], viewer).await?;
    Ok(map.remove(&parent_id).unwrap_or_default())
}

/// Batch computes ancestor breadcrumbs (inclusive of each requested `id`) for multiple page IDs.
pub async fn community_breadcrumbs_many(
    pool: &PgPool,
    page_ids: &[i64],
    viewer: &UserRow,
) -> Result<HashMap<i64, Vec<BreadcrumbItem>>, sqlx::Error> {
    if page_ids.is_empty() {
        return Ok(HashMap::new());
    }
    #[derive(sqlx::FromRow)]
    struct AncRow {
        start_id: i64,
        #[allow(dead_code)]
        depth: i32,
        id: i64,
        public_id: Uuid,
        title: String,
        icon: Option<String>,
    }
    let rows = sqlx::query_as::<_, AncRow>(
        r#"
WITH RECURSIVE walk AS (
    SELECT p.id AS start_id, 0 AS depth, p.id, p.parent_page_id, p.public_id, p.title, p.icon
      FROM community.pages p
     WHERE p.id = ANY($1) AND p.deleted_at IS NULL
    UNION ALL
    SELECT w.start_id, w.depth + 1, par.id, par.parent_page_id, par.public_id, par.title, par.icon
      FROM walk w
      JOIN community.pages par ON par.id = w.parent_page_id
     WHERE w.depth < 16 AND par.deleted_at IS NULL
)
SELECT start_id, depth, id, public_id, title, icon
  FROM walk
 ORDER BY start_id, depth DESC
"#,
    )
    .bind(page_ids)
    .fetch_all(pool)
    .await?;

    let all_anc_ids: Vec<i64> = rows
        .iter()
        .map(|r| r.id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let readable_rows = community_page_rows_nodoc(pool, &all_anc_ids, viewer).await?;
    let readable_ids: HashSet<i64> = readable_rows
        .into_iter()
        .filter(|r| community_authz::decide_page_read(viewer, r).0)
        .map(|r| r.id)
        .collect();

    let mut out: HashMap<i64, Vec<BreadcrumbItem>> = HashMap::new();
    for r in rows {
        if readable_ids.contains(&r.id) {
            out.entry(r.start_id).or_default().push(BreadcrumbItem {
                public_id: r.public_id,
                title: r.title,
                icon: r.icon,
            });
        }
    }
    Ok(out)
}

/// Lists readable non-database-row children under `parent_id`.
pub async fn community_children(
    pool: &PgPool,
    parent_id: i64,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Vec<PageSummaryRow>, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.id, p.public_id, p.space_id, p.parent_page_id, p.position, \
                p.title, p.icon, p.visibility, p.status, p.page_kind, p.updated_at, \
                EXISTS(SELECT 1 FROM community.pages ch WHERE ch.parent_page_id = p.id AND ch.deleted_at IS NULL AND ch.database_id IS NULL) AS has_children \
         FROM community.pages p \
         JOIN community.spaces s ON s.id = p.space_id \
         LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
         LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    qb.push(" WHERE p.parent_page_id = ");
    qb.push_bind(parent_id);
    qb.push(" AND p.deleted_at IS NULL AND p.database_id IS NULL AND ");
    community_visible_pages_where(&mut qb, viewer, perms);
    qb.push(" ORDER BY p.position ASC, p.id ASC");

    qb.build_query_as::<PageSummaryRow>().fetch_all(pool).await
}

/// Computes tree depth of `page_id` (0 for `None`, 1 for root page).
pub async fn community_page_depth<'e, E>(
    ex: E,
    page_id: Option<i64>,
) -> Result<i32, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let Some(pid) = page_id else {
        return Ok(0);
    };
    let d: Option<i32> = sqlx::query_scalar(
        r#"
WITH RECURSIVE anc AS (
    SELECT id, parent_page_id, 1 AS d FROM community.pages WHERE id = $1 AND deleted_at IS NULL
    UNION ALL
    SELECT p.id, p.parent_page_id, anc.d + 1
      FROM anc JOIN community.pages p ON p.id = anc.parent_page_id
     WHERE anc.d < 32 AND p.deleted_at IS NULL
)
SELECT max(d)::int FROM anc
"#,
    )
    .bind(pid)
    .fetch_one(ex)
    .await?;
    Ok(d.unwrap_or(0))
}

/// Computes next sibling `position` (`COALESCE(MAX(position), -1) + 1`).
pub async fn community_next_position<'e, E>(
    ex: E,
    space_id: i64,
    parent_page_id: Option<i64>,
) -> Result<i32, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    let pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), -1)::int + 1 \
         FROM community.pages \
         WHERE space_id = $1 AND parent_page_id IS NOT DISTINCT FROM $2 AND deleted_at IS NULL",
    )
    .bind(space_id)
    .bind(parent_page_id)
    .fetch_one(ex)
    .await?;
    Ok(pos)
}

/// Returns `(subtree_height, subtree_ids)` rooted at `root_id` (height >= 1).
pub async fn community_move_shape<'e, E>(
    ex: E,
    root_id: i64,
) -> Result<(i32, Vec<i64>), sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    #[derive(sqlx::FromRow)]
    struct Row {
        id: i64,
        d: i32,
    }
    let rows = sqlx::query_as::<_, Row>(
        r#"
WITH RECURSIVE sub AS (
    SELECT id, 1 AS d FROM community.pages WHERE id = $1 AND deleted_at IS NULL
    UNION ALL
    SELECT p.id, sub.d + 1
      FROM sub JOIN community.pages p ON p.parent_page_id = sub.id
     WHERE p.deleted_at IS NULL AND sub.d < 32
)
SELECT id, d FROM sub
"#,
    )
    .bind(root_id)
    .fetch_all(ex)
    .await?;

    let mut max_d = 0;
    let mut ids = Vec::with_capacity(rows.len());
    for r in rows {
        if r.d > max_d {
            max_d = r.d;
        }
        ids.push(r.id);
    }
    Ok((max_d, ids))
}

/// Counts live descendants whose base visibility differs from `target_vis`.
pub async fn community_descendants_differ(
    pool: &PgPool,
    root_id: i64,
    target_vis: &str,
) -> Result<i64, sqlx::Error> {
    let sql = format!(
        r#"
WITH RECURSIVE sub AS (
    SELECT id FROM community.pages WHERE parent_page_id = $1 AND deleted_at IS NULL
    UNION ALL
    SELECT p.id FROM sub JOIN community.pages p ON p.parent_page_id = sub.id WHERE p.deleted_at IS NULL
)
SELECT count(*)::bigint
  FROM sub JOIN community.pages p ON p.id = sub.id
 WHERE ({COMMUNITY_BASE_VISIBILITY_SQL}) <> $2
"#
    );
    sqlx::query_scalar(&sql)
        .bind(root_id)
        .bind(target_vis)
        .fetch_one(pool)
        .await
}

/// Counts live descendants whose base visibility is strictly wider than `target_vis`.
pub async fn community_descendants_wider(
    pool: &PgPool,
    root_id: i64,
    target_vis: &str,
) -> Result<i64, sqlx::Error> {
    let target_rank = community_authz::visibility_rank(target_vis).unwrap_or(0);
    let sql = format!(
        r#"
WITH RECURSIVE sub AS (
    SELECT id FROM community.pages WHERE parent_page_id = $1 AND deleted_at IS NULL
    UNION ALL
    SELECT p.id FROM sub JOIN community.pages p ON p.parent_page_id = sub.id WHERE p.deleted_at IS NULL
)
SELECT count(*)::bigint
  FROM sub JOIN community.pages p ON p.id = sub.id
 WHERE (CASE ({COMMUNITY_BASE_VISIBILITY_SQL})
            WHEN 'private' THEN 0
            WHEN 'team' THEN 1
            WHEN 'internal' THEN 2
            ELSE 99 END) > $2
"#
    );
    sqlx::query_scalar(&sql)
        .bind(root_id)
        .bind(target_rank)
        .fetch_one(pool)
        .await
}

/// Lists sorted tags attached to a page.
pub async fn community_page_tags(pool: &PgPool, page_id: i64) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT tag FROM community.page_tags WHERE page_id = $1 ORDER BY lower(tag), tag",
    )
    .bind(page_id)
    .fetch_all(pool)
    .await
}

/// Lists direct user and group shares on a page.
pub async fn community_page_shares(
    pool: &PgPool,
    page_id: i64,
) -> Result<Vec<ShareEntry>, sqlx::Error> {
    sqlx::query_as::<_, ShareEntry>(
        r#"
SELECT ps.user_id, ps.group_id, ps.level,
       u.username, u.display_name,
       g.name AS group_name, g.public_id AS group_public_id,
       ps.created_at
  FROM community.page_shares ps
  LEFT JOIN public.users u ON u.id = ps.user_id
  LEFT JOIN community.share_groups g ON g.id = ps.group_id AND g.deleted_at IS NULL
 WHERE ps.page_id = $1
 ORDER BY ps.created_at ASC, ps.id ASC
"#,
    )
    .bind(page_id)
    .fetch_all(pool)
    .await
}

/// Records a unique daily view in `community.page_views` (SELECT/INSERT only table).
pub async fn community_record_view(
    pool: &PgPool,
    page_id: i64,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO community.page_views (page_id, user_id, day) \
         VALUES ($1, $2, (now() AT TIME ZONE 'Asia/Seoul')::date) \
         ON CONFLICT DO NOTHING",
    )
    .bind(page_id)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Returns total unique daily view count for a page.
pub async fn community_view_count(pool: &PgPool, page_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*)::bigint FROM community.page_views WHERE page_id = $1")
        .bind(page_id)
        .fetch_one(pool)
        .await
}

/// Records or bumps a page in the viewer's `community.page_recent` history.
pub async fn community_record_recent(
    pool: &PgPool,
    page_id: i64,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO community.page_recent (user_id, page_id) \
         VALUES ($1, $2) \
         ON CONFLICT (user_id, page_id) DO UPDATE SET last_viewed_at = now()",
    )
    .bind(user_id)
    .bind(page_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records a notice read receipt in `community.page_reads`.
pub async fn community_record_read(
    pool: &PgPool,
    page_id: i64,
    user_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO community.page_reads (page_id, user_id, read_at) \
         VALUES ($1, $2, now()) \
         ON CONFLICT (page_id, user_id) DO UPDATE SET read_at = now()",
    )
    .bind(page_id)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Checks whether all referenced `tbox:<uuid>` files fit under `target_vis` (or `board_row`).
pub async fn community_file_refs_ok(
    pool: &PgPool,
    refs: &[Uuid],
    target_vis: &str,
    owner_team_id: Option<i64>,
    board_row: Option<&SpaceRow>,
) -> Result<(bool, Vec<Uuid>), sqlx::Error> {
    if refs.is_empty() {
        return Ok((true, Vec::new()));
    }
    #[derive(sqlx::FromRow)]
    struct FRow {
        public_id: Uuid,
        access_level: String,
        team_id: Option<i64>,
    }
    let rows = sqlx::query_as::<_, FRow>(
        "SELECT public_id, access_level, team_id \
         FROM files \
         WHERE public_id = ANY($1) AND deleted_at IS NULL",
    )
    .bind(refs)
    .fetch_all(pool)
    .await?;

    let by_id: HashMap<Uuid, FRow> = rows.into_iter().map(|r| (r.public_id, r)).collect();
    let mut bad = Vec::new();
    for id in refs {
        let Some(f) = by_id.get(id) else {
            bad.push(*id);
            continue;
        };
        if !community_authz::fits_file_level(
            target_vis,
            owner_team_id,
            board_row,
            &f.access_level,
            f.team_id,
        ) {
            bad.push(*id);
        }
    }
    Ok((bad.is_empty(), bad))
}

/// Checks whether a private page's newly referenced `tbox:<uuid>` files are readable by `actor`.
pub async fn community_file_refs_private_readable(
    pool: &PgPool,
    refs: &[Uuid],
    actor: &UserRow,
    perms: &[PermissionSpec],
) -> Result<(bool, Vec<Uuid>), sqlx::Error> {
    if refs.is_empty() {
        return Ok((true, Vec::new()));
    }
    #[derive(sqlx::FromRow)]
    struct FRow {
        public_id: Uuid,
        access_level: String,
        team_id: Option<i64>,
        uploaded_by: i64,
    }
    let rows = sqlx::query_as::<_, FRow>(
        "SELECT public_id, access_level, team_id, uploaded_by \
         FROM files WHERE public_id = ANY($1) AND deleted_at IS NULL",
    )
    .bind(refs)
    .fetch_all(pool)
    .await?;
    let by_id: HashMap<Uuid, FRow> = rows.into_iter().map(|r| (r.public_id, r)).collect();
    let mut bad = Vec::new();
    for id in refs {
        let Some(f) = by_id.get(id) else {
            bad.push(*id);
            continue;
        };
        if !can_read_item(
            &actor.role,
            actor.id,
            actor.team_id,
            perms,
            &f.access_level,
            f.team_id,
            f.uploaded_by,
        ) {
            bad.push(*id);
        }
    }
    Ok((bad.is_empty(), bad))
}

/// Resolves readable `tbox:<uuid>` file metadata keyed by lowercase UUID string.
pub async fn community_file_titles(
    pool: &PgPool,
    refs: &[Uuid],
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<HashMap<Uuid, FileTitleInfo>, sqlx::Error> {
    if refs.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query_as::<_, FileTitleInfo>(
        "SELECT public_id, original_name, size_bytes, mime, access_level, team_id, uploaded_by, scan_status, deleted_at \
         FROM files WHERE public_id = ANY($1) AND deleted_at IS NULL",
    )
    .bind(refs)
    .fetch_all(pool)
    .await?;
    let mut out = HashMap::new();
    for r in rows {
        if can_read_item(
            &viewer.role,
            viewer.id,
            viewer.team_id,
            perms,
            &r.access_level,
            r.team_id,
            r.uploaded_by,
        ) {
            out.insert(r.public_id, r);
        }
    }
    Ok(out)
}

/// Fetches a single attachment row by `public_id`.
pub async fn community_attachment_row(
    pool: &PgPool,
    public_id: Uuid,
) -> Result<Option<AttachmentInfo>, sqlx::Error> {
    sqlx::query_as::<_, AttachmentInfo>(
        "SELECT id, public_id, page_id, original_name, ext, mime, size_bytes, \
                scan_status, has_sensitive, uploaded_by, deleted_at, purged_at \
         FROM community.page_attachments \
         WHERE public_id = $1 AND deleted_at IS NULL AND purged_at IS NULL",
    )
    .bind(public_id)
    .fetch_optional(pool)
    .await
}

/// Verifies all `att:<uuid>` refs belong to `page_id` and are live.
pub async fn community_attachment_refs_ok(
    pool: &PgPool,
    refs: &[Uuid],
    page_id: i64,
) -> Result<bool, sqlx::Error> {
    if refs.is_empty() {
        return Ok(true);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint \
         FROM community.page_attachments \
         WHERE public_id = ANY($1) AND page_id = $2 AND deleted_at IS NULL AND purged_at IS NULL",
    )
    .bind(refs)
    .bind(page_id)
    .fetch_one(pool)
    .await?;
    Ok(count == refs.len() as i64)
}

/// Checks if any live attachment on `page_id` has `has_sensitive = true`.
pub async fn community_attachments_sensitive(
    pool: &PgPool,
    page_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community.page_attachments \
         WHERE page_id = $1 AND deleted_at IS NULL AND purged_at IS NULL AND has_sensitive = true)",
    )
    .bind(page_id)
    .fetch_one(pool)
    .await
}

/// Checks if `page_id` has attachments disallowed at `target_vis` (sensitive or wide-scope guard).
pub async fn community_attachment_wide(
    pool: &PgPool,
    page_id: i64,
    target_vis: &str,
) -> Result<bool, sqlx::Error> {
    if target_vis == "private" {
        return Ok(false);
    }
    community_attachments_sensitive(pool, page_id).await
}

/// Resolves attachment titles belonging to `page_id`.
pub async fn community_attachment_titles(
    pool: &PgPool,
    refs: &[Uuid],
    page_id: i64,
) -> Result<HashMap<Uuid, AttachmentInfo>, sqlx::Error> {
    if refs.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query_as::<_, AttachmentInfo>(
        "SELECT id, public_id, page_id, original_name, ext, mime, size_bytes, \
                scan_status, has_sensitive, uploaded_by, deleted_at, purged_at \
         FROM community.page_attachments \
         WHERE public_id = ANY($1) AND page_id = $2 AND deleted_at IS NULL AND purged_at IS NULL",
    )
    .bind(refs)
    .bind(page_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.public_id, r)).collect())
}

/// Resolves readable titles for `page:<uuid>` link blocks/mentions.
pub async fn community_link_titles(
    pool: &PgPool,
    target_ids: &[Uuid],
    viewer: &UserRow,
) -> Result<HashMap<Uuid, LinkTitleRow>, sqlx::Error> {
    if target_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "{} WHERE p.public_id = ANY($2) AND p.deleted_at IS NULL",
        community_page_row_sql(false)
    );
    let rows = sqlx::query_as::<_, PageRow>(&sql)
        .bind(effective_share_viewer_id(viewer))
        .bind(target_ids)
        .fetch_all(pool)
        .await?;
    let mut out = HashMap::new();
    for r in rows {
        let (ok, code) = community_authz::decide_page_read(viewer, &r);
        if ok && code != "admin_all" && code != "board_moderator" {
            out.insert(
                r.public_id,
                LinkTitleRow {
                    public_id: r.public_id,
                    title: r.title,
                    icon: r.icon,
                },
            );
        }
    }
    Ok(out)
}

/// Resolves readable display labels for inline user mentions (`@username`).
pub async fn community_mention_labels(
    pool: &PgPool,
    user_ids: &[i64],
    viewer: &UserRow,
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if user_ids.is_empty() || !can_community_write(&viewer.role) {
        return Ok(HashMap::new());
    }
    #[derive(sqlx::FromRow)]
    struct URow {
        id: i64,
        username: String,
        display_name: Option<String>,
    }
    let rows = sqlx::query_as::<_, URow>(
        "SELECT id, username, display_name FROM public.users WHERE id = ANY($1) AND is_active = true",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|u| {
            let label = u
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&u.username)
                .to_string();
            (u.id, label)
        })
        .collect())
}

/// Lists readable pages that link to `target_public_id` via `community.page_links`.
pub async fn community_backlinks(
    pool: &PgPool,
    target_public_id: Uuid,
    viewer: &UserRow,
) -> Result<Vec<BacklinkRow>, sqlx::Error> {
    let from_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT from_page_id FROM community.page_links WHERE to_page_id = $1",
    )
    .bind(target_public_id)
    .fetch_all(pool)
    .await?;
    if from_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = community_page_rows_nodoc(pool, &from_ids, viewer).await?;
    let mut out: Vec<BacklinkRow> = rows
        .into_iter()
        .filter(|r| {
            let (ok, code) = community_authz::decide_page_read(viewer, r);
            ok && code != "admin_all" && code != "board_moderator"
        })
        .map(|r| BacklinkRow {
            public_id: r.public_id,
            title: r.title,
            icon: r.icon,
            updated_at: r.updated_at,
        })
        .collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(out)
}

/// Returns allowed external embed hosts when `COMMUNITY_EMBED_FRAMES` is enabled.
pub async fn community_embed_hosts_allowed(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT host FROM community.embed_domains WHERE removed_at IS NULL ORDER BY host ASC",
    )
    .fetch_all(pool)
    .await
}

/// Builds a dynamic `frame-src` CSP value fragment if `embed_frames` is enabled and under 3000 bytes.
pub async fn community_embed_csp_header(
    pool: &PgPool,
    embed_frames_enabled: bool,
) -> Result<Option<String>, sqlx::Error> {
    if !embed_frames_enabled {
        return Ok(None);
    }
    let hosts = community_embed_hosts_allowed(pool).await?;
    let frame_src = if hosts.is_empty() {
        "frame-src 'none'".to_string()
    } else {
        let origins: Vec<String> = hosts.into_iter().map(|h| format!("https://{h}")).collect();
        format!("frame-src {}", origins.join(" "))
    };
    let full = format!(
        "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; {frame_src}"
    );
    if full.len() > 3000 {
        return Ok(None);
    }
    Ok(Some(full))
}

/// Lists active custom palette color names.
pub async fn community_palette_names(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT name FROM community.palettes WHERE removed_at IS NULL ORDER BY id ASC",
    )
    .fetch_all(pool)
    .await
}

/// Returns a deterministic version token for `/community/palette.css?v=...`.
pub async fn community_palette_css_version(pool: &PgPool) -> Result<String, sqlx::Error> {
    let ver: Option<String> = sqlx::query_scalar(
        "SELECT to_char(COALESCE(max(GREATEST(created_at, COALESCE(removed_at, created_at))), to_timestamp(0)), 'YYYYMMDDHH24MISSUS') \
         FROM community.palettes",
    )
    .fetch_optional(pool)
    .await?
    .flatten();
    Ok(ver.unwrap_or_else(|| "0".to_string()))
}

/// Validates that all automation button ids referenced in `doc` exist and belong to `page_id`.
pub async fn community_buttons_ok(
    pool: &PgPool,
    button_ids: &[Uuid],
    page_id: i64,
) -> Result<bool, sqlx::Error> {
    if button_ids.is_empty() {
        return Ok(true);
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint \
         FROM community.automations \
         WHERE public_id = ANY($1) AND page_id = $2 AND deleted_at IS NULL",
    )
    .bind(button_ids)
    .bind(page_id)
    .fetch_one(pool)
    .await?;
    Ok(count == button_ids.len() as i64)
}

/// Checks if the viewer can inspect page history (`version` / `events`).
pub fn community_history_gate(user: &UserRow, row: &PageRow) -> (bool, &'static str) {
    let (ok, code) = community_authz::decide_page_read(user, row);
    if !ok {
        return (false, code);
    }
    if row.space_kind == "personal" && code == "board" {
        if row.published_at.is_some() {
            return (true, code);
        }
    }
    (true, code)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct VersionSnapshotRow {
    pub id: i64,
    pub version: i32,
    pub edited_by: i64,
    pub edited_at: DateTime<Utc>,
    pub summary: Option<String>,
}

/// Fetches the latest version snapshot metadata for `page_id`.
pub async fn community_last_snapshot<'e, E>(
    ex: E,
    page_id: i64,
) -> Result<Option<VersionSnapshotRow>, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_as::<_, VersionSnapshotRow>(
        "SELECT id, version, edited_by, edited_at, summary \
         FROM community.page_versions \
         WHERE page_id = $1 \
         ORDER BY version DESC LIMIT 1",
    )
    .bind(page_id)
    .fetch_optional(ex)
    .await
}

/// Determines whether the previous snapshot should be squashed (same author within 5 minutes).
pub fn community_squash_snapshot(
    last: Option<&VersionSnapshotRow>,
    actor_id: i64,
    new_summary: Option<&str>,
) -> bool {
    let Some(prev) = last else {
        return false;
    };
    if prev.edited_by != actor_id {
        return false;
    }
    if prev.summary.is_some() || new_summary.is_some() {
        return false;
    }
    let elapsed = Utc::now().signed_duration_since(prev.edited_at);
    elapsed.num_seconds() >= 0 && elapsed.num_seconds() < 300
}

/// Inserts an immutable snapshot row into `community.page_versions` (SELECT/INSERT only).
pub async fn community_insert_snapshot(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    version: i32,
    title: &str,
    doc: &Value,
    edited_by: i64,
    summary: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO community.page_versions (page_id, version, title, doc, edited_by, summary) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (page_id, version) DO NOTHING",
    )
    .bind(page_id)
    .bind(version)
    .bind(title)
    .bind(doc)
    .bind(edited_by)
    .bind(summary)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Appends an immutable property change event to `community.page_property_events`.
pub async fn community_insert_property_event<'e, E>(
    ex: E,
    page_id: i64,
    prop: &str,
    from_value: Option<&str>,
    to_value: Option<&str>,
    by_user_id: i64,
) -> Result<i64, sqlx::Error>
where
    E: Executor<'e, Database = Postgres>,
{
    sqlx::query_scalar(
        "INSERT INTO community.page_property_events (page_id, prop, from_value, to_value, by_user_id) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(page_id)
    .bind(prop)
    .bind(from_value)
    .bind(to_value)
    .bind(by_user_id)
    .fetch_one(ex)
    .await
}

/// Computes `(block_id, new_checked)` diffs for `to_do` blocks between two doc states.
pub fn community_check_changes(
    old_todos: &HashMap<Uuid, (bool, String)>,
    new_todos: &HashMap<Uuid, (bool, String)>,
) -> Vec<(Uuid, bool, String)> {
    let mut out = Vec::new();
    for (bid, (new_checked, text)) in new_todos {
        match old_todos.get(bid) {
            Some((old_checked, _)) if *old_checked != *new_checked => {
                out.push((*bid, *new_checked, text.clone()));
            }
            None if *new_checked => {
                out.push((*bid, true, text.clone()));
            }
            _ => {}
        }
    }
    out
}

/// Appends immutable checklist events into `community.checklist_events`.
pub async fn community_insert_check_events(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    actor_id: i64,
    changes: &[(Uuid, bool, String)],
) -> Result<(), sqlx::Error> {
    for (block_id, checked, block_text) in changes {
        let truncated: String = block_text.chars().take(200).collect();
        sqlx::query(
            "INSERT INTO community.checklist_events (page_id, block_id, block_text, checked, by_user_id) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(page_id)
        .bind(block_id)
        .bind(truncated)
        .bind(*checked)
        .bind(actor_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Rewrites derived `community.page_blocks` and `community.page_links` rows inside `tx`.
pub async fn community_rewrite_derived(
    tx: &mut Transaction<'_, Postgres>,
    page_id: i64,
    blocks: &[(Uuid, String, String)],
    links: &[(Uuid, Uuid)],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM community.page_blocks WHERE page_id = $1")
        .bind(page_id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM community.page_links WHERE from_page_id = $1")
        .bind(page_id)
        .execute(&mut **tx)
        .await?;

    for (ord, (block_id, block_type, plain)) in blocks.iter().enumerate() {
        sqlx::query(
            "INSERT INTO community.page_blocks (page_id, block_id, block_type, ord, excerpt) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(page_id)
        .bind(block_id)
        .bind(block_type)
        .bind(ord as i32)
        .bind(plain)
        .execute(&mut **tx)
        .await?;
    }

    let mut seen_links = HashSet::new();
    for (from_block_id, to_page_id) in links {
        if seen_links.insert((*from_block_id, *to_page_id)) {
            sqlx::query(
                "INSERT INTO community.page_links (from_page_id, from_block_id, to_page_id) \
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            )
            .bind(page_id)
            .bind(from_block_id)
            .bind(to_page_id)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

/// Executes an async read query closure inside a transaction with `SET LOCAL jit = off`
/// matching `community_run_without_jit` in `src/community/routes.php`.
pub async fn community_run_without_jit<F, Fut, T>(pool: &PgPool, f: F) -> Result<T, sqlx::Error>
where
    F: FnOnce(Transaction<'static, Postgres>) -> Fut,
    Fut: std::future::Future<Output = Result<(T, Transaction<'static, Postgres>), sqlx::Error>>,
{
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL jit = off").execute(&mut *tx).await?;
    let (res, tx) = f(tx).await?;
    tx.commit().await?;
    Ok(res)
}

/// Deterministic project color palette (`peach`, `lilac`, `mint`, `sand`).
pub fn community_project_color(page_id: i64, stored_color: Option<&str>) -> &'static str {
    match stored_color {
        Some("peach") => "peach",
        Some("lilac") => "lilac",
        Some("mint") => "mint",
        Some("sand") => "sand",
        _ => match page_id.rem_euclid(4) {
            0 => "peach",
            1 => "lilac",
            2 => "mint",
            _ => "sand",
        },
    }
}

/// Lists readable work projects (`databases.purpose = 'project'`) with open/done task counts
/// and latest `project_status_updates` row.
pub async fn community_work_projects(
    pool: &PgPool,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Vec<WorkProjectSummary>, sqlx::Error> {
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT d.id AS database_id, d.public_id AS database_public_id, \
                p.id AS page_id, p.public_id, p.title, p.icon, \
                s.id AS space_id, s.name AS space_name, s.kind AS space_kind, \
                d.color, \
                0::bigint AS open_count, 0::bigint AS done_count, 0::bigint AS total_count, \
                psu.status AS latest_status, psu.note AS latest_note, psu.at AS latest_at \
         FROM community.databases d \
         JOIN community.pages p ON p.id = d.page_id \
         JOIN community.spaces s ON s.id = p.space_id \
         LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
         LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
         LEFT JOIN LATERAL ( \
             SELECT status, note, at FROM community.project_status_updates \
              WHERE page_id = p.id ORDER BY at DESC, id DESC LIMIT 1 \
         ) psu ON true ",
    );
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    qb.push(" WHERE d.purpose = 'project' AND p.deleted_at IS NULL AND ");
    community_visible_pages_where(&mut qb, viewer, perms);
    qb.push(" ORDER BY p.updated_at DESC, p.id DESC LIMIT 100");

    let mut projects = qb
        .build_query_as::<WorkProjectSummary>()
        .fetch_all(pool)
        .await?;
    if projects.is_empty() {
        return Ok(projects);
    }

    let db_ids: Vec<i64> = projects.iter().map(|pr| pr.database_id).collect();
    #[derive(sqlx::FromRow)]
    struct CountRow {
        database_id: i64,
        open_count: i64,
        done_count: i64,
        total_count: i64,
    }
    let mut cqb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT p.database_id, \
                count(*) FILTER (WHERE COALESCE(p.status, 'todo') <> 'done')::bigint AS open_count, \
                count(*) FILTER (WHERE p.status = 'done')::bigint AS done_count, \
                count(*)::bigint AS total_count \
         FROM community.pages p \
         JOIN community.spaces s ON s.id = p.space_id \
         LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
         LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
    );
    push_share_rank_join(&mut cqb, effective_share_viewer_id(viewer));
    cqb.push(" WHERE p.database_id = ANY(");
    cqb.push_bind(db_ids);
    cqb.push(") AND p.deleted_at IS NULL AND ");
    community_visible_pages_where(&mut cqb, viewer, perms);
    cqb.push(" GROUP BY p.database_id");

    let counts = cqb.build_query_as::<CountRow>().fetch_all(pool).await?;
    let cmap: HashMap<i64, CountRow> = counts.into_iter().map(|c| (c.database_id, c)).collect();
    for pr in &mut projects {
        let color = community_project_color(pr.page_id, pr.color.as_deref());
        pr.color = Some(color.to_string());
        if let Some(c) = cmap.get(&pr.database_id) {
            pr.open_count = c.open_count;
            pr.done_count = c.done_count;
            pr.total_count = c.total_count;
        }
    }
    Ok(projects)
}

#[derive(Debug, Clone)]
pub struct ShellWorkProject {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub purpose: String,
    pub favorite: bool,
    pub can_delete: bool,
    pub done: i64,
    pub total: i64,
}

/// 10% step progress class (`progress--p0` .. `progress--p100`) matching `community_progress_step` in `routes.php`.
pub fn community_progress_step(done: i64, total: i64) -> String {
    let pct = if total > 0 {
        (((done as f64 / total as f64) * 10.0).floor() as i64) * 10
    } else {
        0
    };
    format!("progress--p{}", pct.clamp(0, 100))
}

/// Exact port of `community_work_projects($u, $limit, $projectsOnly, $withProgress)` from `64cc21c:src/community/routes.php`.
/// Orders by favorites -> recently viewed -> recently updated, uses `community_search_pages_where` (no admin bypass).
pub async fn load_shell_work_projects(
    pool: &PgPool,
    viewer: &UserRow,
    perms: &[PermissionSpec],
    limit: i64,
    projects_only: bool,
    with_progress: bool,
) -> Result<(Vec<ShellWorkProject>, bool), sqlx::Error> {
    let lim = limit.clamp(1, 100);
    #[derive(sqlx::FromRow)]
    struct RawRow {
        db_id: i64,
        public_id: Uuid,
        title: String,
        icon: Option<String>,
        color: Option<String>,
        purpose: String,
        fav_page: Option<i64>,
        author_id: Option<i64>,
        space_kind: String,
        space_owner_user_id: Option<i64>,
        space_team_id: Option<i64>,
        space_is_active: bool,
    }
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
        "SELECT d.id AS db_id, p.public_id, p.title, p.icon, d.color, d.purpose, fav.page_id AS fav_page, \
                p.author_id, s.kind AS space_kind, s.owner_user_id AS space_owner_user_id, \
                s.team_id AS space_team_id, s.is_active AS space_is_active \
         FROM community.databases d \
         JOIN community.pages p ON p.id = d.page_id \
         JOIN community.spaces s ON s.id = p.space_id \
         LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
         LEFT JOIN community.spaces pb ON pb.id = p.published_board_id \
         LEFT JOIN community.page_favorites fav ON fav.page_id = p.id AND fav.user_id = ",
    );
    qb.push_bind(viewer.id);
    qb.push(" LEFT JOIN community.page_recent rec ON rec.page_id = p.id AND rec.user_id = ");
    qb.push_bind(viewer.id);
    qb.push(" ");
    push_share_rank_join(&mut qb, effective_share_viewer_id(viewer));
    qb.push(" WHERE d.purpose IS NOT NULL");
    if projects_only {
        qb.push(" AND d.purpose = 'project'");
    }
    qb.push(" AND p.deleted_at IS NULL AND ");
    community_search_pages_where(&mut qb, viewer, perms);
    qb.push(
        " ORDER BY (fav.page_id IS NULL), fav.position, rec.last_viewed_at DESC NULLS LAST, p.updated_at DESC, p.id DESC LIMIT ",
    );
    qb.push_bind(lim + 1);

    let mut rows = qb.build_query_as::<RawRow>().fetch_all(pool).await?;
    let more = rows.len() > lim as usize;
    rows.truncate(lim as usize);

    let mut progress_map: HashMap<i64, (i64, i64)> = HashMap::new();
    if with_progress && !rows.is_empty() {
        let db_ids: Vec<i64> = rows.iter().map(|r| r.db_id).collect();
        #[derive(sqlx::FromRow)]
        struct ProgRow {
            database_id: i64,
            total: i64,
            done: i64,
        }
        let mut pqb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
            "SELECT p.database_id, count(*)::bigint AS total, count(*) FILTER (WHERE p.status = 'done')::bigint AS done \
             FROM community.pages p \
             JOIN community.spaces s ON s.id = p.space_id \
             LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
             LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
        );
        push_share_rank_join(&mut pqb, effective_share_viewer_id(viewer));
        pqb.push(" WHERE p.database_id = ANY(");
        pqb.push_bind(db_ids);
        pqb.push(") AND p.deleted_at IS NULL AND ");
        community_search_pages_where(&mut pqb, viewer, perms);
        pqb.push(" GROUP BY p.database_id");
        for g in pqb.build_query_as::<ProgRow>().fetch_all(pool).await? {
            progress_map.insert(g.database_id, (g.done, g.total));
        }
    }

    let auth_u = crate::authz::AuthUser::from(viewer);
    let can_write = can_community_write(&viewer.role);
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let color = r
            .color
            .filter(|c| matches!(c.as_str(), "peach" | "lilac" | "mint" | "sand"));
        let auth_row = crate::authz::PageRow {
            author_id: r.author_id,
            space_kind: r.space_kind,
            space_owner_user_id: r.space_owner_user_id,
            space_team_id: r.space_team_id,
            space_is_active: r.space_is_active,
            ..Default::default()
        };
        let can_delete = can_write && crate::authz::decide_page_manage(&auth_u, &auth_row).0;
        let (done, total) = progress_map.get(&r.db_id).copied().unwrap_or((0, 0));
        items.push(ShellWorkProject {
            id: r.public_id.to_string(),
            title: r.title,
            icon: r.icon,
            color,
            purpose: r.purpose,
            favorite: r.fav_page.is_some(),
            can_delete,
            done,
            total,
        });
    }
    Ok((items, more))
}

/// Checks whether a page belongs to an anonymous cafe board.
pub fn community_page_is_anon(row: &PageRow) -> bool {
    row.space_kind == "board" && row.space_board_kind.as_deref() == Some("anonymous")
}

/// Masks author/editor identities on an anonymous cafe board page for API/view output.
pub fn community_mask_anon_page(row: &mut PageRow, viewer: &UserRow) {
    if !community_page_is_anon(row) {
        return;
    }
    let is_author = row.author_id == Some(viewer.id);
    if !is_author {
        row.author_id = None;
        row.author_username = Some("익명".to_string());
        row.author_display_name = Some("익명".to_string());
        row.author_team_id = None;
        row.last_edited_by = None;
        row.editor_username = Some("익명".to_string());
        row.editor_display_name = Some("익명".to_string());
    }
}

/// Row-level community authorization decisions mirroring `src/community/CommunityAuthz.php`.
pub mod community_authz {
    use super::*;

    pub const VISIBILITIES: [&str; 3] = ["private", "team", "internal"];

    pub fn is_valid_visibility(v: &str) -> bool {
        VISIBILITIES.contains(&v)
    }

    pub fn visibility_rank(v: &str) -> Option<i32> {
        match v {
            "private" => Some(0),
            "team" => Some(1),
            "internal" => Some(2),
            _ => None,
        }
    }

    pub fn base_visibility(row: &PageRow) -> Option<&str> {
        let v = if row.visibility == "published" {
            row.published_from.as_deref().unwrap_or("")
        } else {
            row.visibility.as_str()
        };
        if is_valid_visibility(v) {
            Some(v)
        } else {
            None
        }
    }

    pub fn fits_under_parent(child_vis: &str, parent_vis: &str) -> bool {
        let (Some(cr), Some(pr)) = (visibility_rank(child_vis), visibility_rank(parent_vis)) else {
            return false;
        };
        cr <= pr
    }

    pub fn board_of_row<'a>(row: &'a PageRow) -> Option<(i64, &'a str, Option<i64>, bool, &'a str)> {
        if row.space_kind == "board" {
            return Some((
                row.space_id,
                row.space_access_level.as_str(),
                row.space_team_id,
                row.space_is_active,
                row.space_area.as_str(),
            ));
        }
        if row.visibility == "published" {
            if let (Some(pid), Some("board"), Some(al), Some(act), Some(area)) = (
                row.published_board_id,
                row.pub_kind.as_deref(),
                row.pub_access_level.as_deref(),
                row.pub_is_active,
                row.pub_area.as_deref(),
            ) {
                return Some((pid, al, row.pub_team_id, act, area));
            }
        }
        None
    }

    pub fn share_level_for(viewer: &UserRow, row: &PageRow) -> Option<&'static str> {
        if !viewer.is_active {
            return None;
        }
        if row.share_user_id != Some(viewer.id) {
            return None;
        }
        if row.form_view_id.is_some() && !row.form_direct_share {
            return None;
        }
        match row.share_level.as_deref() {
            Some("edit") => Some("edit"),
            Some("view") => Some("view"),
            _ => None,
        }
    }

    fn is_owner(viewer: &UserRow, row: &PageRow) -> bool {
        row.space_owner_user_id == Some(viewer.id)
    }

    fn is_team_member(viewer: &UserRow, team_id: Option<i64>) -> bool {
        viewer.team_id.is_some() && viewer.team_id == team_id
    }

    fn is_board_moderator(viewer: &UserRow, access_level: &str, team_id: Option<i64>) -> bool {
        if can_admin(&viewer.role) {
            return true;
        }
        viewer.role == ROLE_MANAGER && access_level == "team" && is_team_member(viewer, team_id)
    }

    fn form_scope_ok(viewer: &UserRow, row: &PageRow, share: Option<&str>) -> bool {
        if row.form_view_id.is_none() {
            return true;
        }
        if can_admin(&viewer.role) {
            return true;
        }
        if row.space_kind == "team" && is_team_member(viewer, row.space_team_id) {
            return true;
        }
        if row.space_kind == "personal" && is_owner(viewer, row) {
            return true;
        }
        if share.is_some() && row.form_direct_share {
            return true;
        }
        row.form_anonymous == Some(false)
            && !row.public_form_response
            && row.author_id == Some(viewer.id)
    }

    /// Evaluates whether `viewer` can read `row` (`CommunityAuthz::decidePageRead`).
    pub fn decide_page_read(viewer: &UserRow, row: &PageRow) -> (bool, &'static str) {
        if !is_valid_role(&viewer.role) {
            return (false, "role_not_permitted");
        }
        let share = share_level_for(viewer, row);
        let res = match row.space_kind.as_str() {
            "personal" => {
                if is_owner(viewer, row) {
                    (true, "owner")
                } else {
                    let base = base_visibility(row);
                    match base {
                        Some("private") => {
                            if share.is_some() {
                                (true, "shared")
                            } else if can_admin(&viewer.role) {
                                (true, "admin_all")
                            } else {
                                (false, "not_owner")
                            }
                        }
                        Some("team") => {
                            if is_team_member(viewer, row.owner_team_id) {
                                (true, "same_team")
                            } else if share.is_some() {
                                (true, "shared")
                            } else if can_admin(&viewer.role) {
                                (true, "admin_all")
                            } else {
                                (false, "not_team")
                            }
                        }
                        Some("internal") => {
                            if can_community_write(&viewer.role) {
                                (true, "matrix")
                            } else if share.is_some() {
                                (true, "shared")
                            } else if can_admin(&viewer.role) {
                                (true, "admin_all")
                            } else {
                                (false, "role_not_permitted")
                            }
                        }
                        _ => (false, "role_not_permitted"),
                    }
                }
            }
            "team" => {
                if is_team_member(viewer, row.space_team_id) {
                    (true, "team_member")
                } else if share.is_some() {
                    (true, "shared")
                } else if can_admin(&viewer.role) {
                    (true, "admin_all")
                } else {
                    (false, "not_member")
                }
            }
            "board" => {
                let is_author = row.author_id == Some(viewer.id);
                if row.hidden_at.is_some() {
                    if is_author {
                        (true, "owner")
                    } else if is_board_moderator(viewer, &row.space_access_level, row.space_team_id)
                    {
                        (true, "board_moderator")
                    } else {
                        (false, "hidden")
                    }
                } else if is_author {
                    (true, "owner")
                } else if board_read_allowed(viewer, &row.space_access_level, row.space_team_id) {
                    (true, "board")
                } else {
                    (false, "role_not_permitted")
                }
            }
            _ => (false, "not_found"),
        };

        // Published personal page can also be unlocked by its published board when not hidden
        let final_res = if !res.0 && row.space_kind == "personal" && row.visibility == "published"
        {
            if let Some((_, b_al, b_tid, _, _)) = board_of_row(row) {
                if row.hidden_at.is_none() && board_read_allowed(viewer, b_al, b_tid) {
                    (true, "board")
                } else if row.hidden_at.is_some() && is_board_moderator(viewer, b_al, b_tid) {
                    (true, "board_moderator")
                } else {
                    res
                }
            } else {
                res
            }
        } else {
            res
        };

        if final_res.0 && !form_scope_ok(viewer, row, share) {
            return (false, "not_owner");
        }
        final_res
    }

    fn board_read_allowed(viewer: &UserRow, access_level: &str, team_id: Option<i64>) -> bool {
        if can_admin(&viewer.role) {
            return true;
        }
        match access_level {
            "public" => true,
            "internal" => can_community_write(&viewer.role),
            "team" => is_team_member(viewer, team_id),
            "admin-only" => can_admin(&viewer.role),
            _ => false,
        }
    }

    /// Evaluates whether `viewer` can edit contents/properties (`CommunityAuthz::decidePageChange`).
    pub fn decide_page_change(viewer: &UserRow, row: &PageRow) -> (bool, &'static str) {
        if !can_community_write(&viewer.role) {
            return (false, "role_not_permitted");
        }
        let share = share_level_for(viewer, row);
        if !form_scope_ok(viewer, row, share) {
            return (false, "not_owner");
        }
        match row.space_kind.as_str() {
            "personal" => {
                if is_owner(viewer, row) {
                    (true, "owner")
                } else if share == Some("edit") {
                    (true, "shared_edit")
                } else {
                    (false, "not_owner")
                }
            }
            "team" => {
                if is_team_member(viewer, row.space_team_id) {
                    (true, "team_member")
                } else if share == Some("edit") {
                    (true, "shared_edit")
                } else {
                    (false, "not_member")
                }
            }
            "board" => {
                if !row.space_is_active {
                    return (false, "inactive");
                }
                if row.author_id == Some(viewer.id) {
                    (true, "owner")
                } else {
                    (false, "not_writer")
                }
            }
            _ => (false, "not_found"),
        }
    }

    /// Evaluates whether `viewer` can manage page lifecycle (delete, move, visibility, share).
    pub fn decide_page_manage(viewer: &UserRow, row: &PageRow) -> (bool, &'static str) {
        if !can_community_write(&viewer.role) {
            return (false, "role_not_permitted");
        }
        match row.space_kind.as_str() {
            "personal" => {
                if is_owner(viewer, row) {
                    (true, "owner")
                } else {
                    (false, "not_owner")
                }
            }
            "team" => {
                if is_team_member(viewer, row.space_team_id) {
                    (true, "team_member")
                } else {
                    (false, "not_member")
                }
            }
            "board" => {
                if !row.space_is_active {
                    return (false, "inactive");
                }
                if row.author_id == Some(viewer.id) {
                    (true, "owner")
                } else {
                    (false, "not_writer")
                }
            }
            _ => (false, "not_found"),
        }
    }

    /// Evaluates whether `viewer` can export `row` (never grants export via admin-only exception).
    pub fn decide_page_export(viewer: &UserRow, row: &PageRow) -> (bool, &'static str) {
        let (ok, code) = decide_page_read(viewer, row);
        if !ok || code == "admin_all" || code == "board_moderator" {
            return (false, "not_found");
        }
        (true, code)
    }

    /// Evaluates whether `viewer` can create a root or child page in `space`.
    pub fn decide_space_create_page(viewer: &UserRow, space: &SpaceRow) -> (bool, &'static str) {
        if !can_community_write(&viewer.role) {
            return (false, "role_not_permitted");
        }
        match space.kind.as_str() {
            "personal" => {
                if space.owner_user_id == Some(viewer.id) {
                    (true, "owner")
                } else {
                    (false, "not_owner")
                }
            }
            "team" => {
                if is_team_member(viewer, space.team_id) {
                    (true, "team_member")
                } else {
                    (false, "not_member")
                }
            }
            "board" => {
                if !space.is_active {
                    return (false, "inactive");
                }
                if space.notice && !can_admin(&viewer.role) {
                    return (false, "role_not_permitted");
                }
                if board_read_allowed(viewer, &space.access_level, space.team_id) {
                    (true, "board")
                } else {
                    (false, "role_not_permitted")
                }
            }
            _ => (false, "not_found"),
        }
    }

    /// Evaluates whether `viewer` can change visibility of `row` to `next_vis`.
    pub fn decide_visibility_change(
        viewer: &UserRow,
        row: &PageRow,
        next_vis: &str,
    ) -> (bool, &'static str) {
        if !is_valid_visibility(next_vis) {
            return (false, "invalid_visibility");
        }
        if row.space_kind != "personal" {
            return (false, "space_governed");
        }
        if row.visibility == "published" {
            return (false, "published_locked");
        }
        decide_page_manage(viewer, row)
    }

    /// Evaluates whether a page `row` can be moved under `parent_row` (within the same space).
    pub fn decide_move_target(
        viewer: &UserRow,
        row: &PageRow,
        parent_row: Option<&PageRow>,
    ) -> (bool, &'static str) {
        let (ok, code) = decide_page_manage(viewer, row);
        if !ok {
            return (false, code);
        }
        if row.space_kind == "board" {
            return (false, "board_flat");
        }
        if let Some(par) = parent_row {
            if par.space_id != row.space_id {
                return (false, "cross_space");
            }
            if par.database_id.is_some() {
                return (false, "invalid_parent");
            }
            let (pok, pcode) = decide_page_change(viewer, par);
            if !pok {
                return (false, pcode);
            }
            if row.space_kind == "personal" {
                let Some(cv) = base_visibility(row) else {
                    return (false, "invalid_visibility");
                };
                let Some(pv) = base_visibility(par) else {
                    return (false, "invalid_visibility");
                };
                if !fits_under_parent(cv, pv) {
                    return (false, "wider_than_parent");
                }
            }
        }
        (true, code)
    }

    /// Checks whether a t-box file of `(file_level, file_team_id)` fits under page visibility / board.
    pub fn fits_file_level(
        target_vis: &str,
        owner_team_id: Option<i64>,
        board_row: Option<&SpaceRow>,
        file_level: &str,
        file_team_id: Option<i64>,
    ) -> bool {
        if let Some(b) = board_row {
            return match b.access_level.as_str() {
                "public" => file_level == "public",
                "internal" => matches!(file_level, "public" | "internal"),
                "team" => {
                    matches!(file_level, "public" | "internal")
                        || (file_level == "team" && b.team_id.is_some() && file_team_id == b.team_id)
                }
                "admin-only" => matches!(file_level, "public" | "internal" | "admin-only"),
                _ => false,
            };
        }
        match target_vis {
            "private" => true,
            "team" => {
                matches!(file_level, "public" | "internal")
                    || (file_level == "team"
                        && owner_team_id.is_some()
                        && file_team_id == owner_team_id)
            }
            "internal" => matches!(file_level, "public" | "internal"),
            _ => false,
        }
    }
}

/// Block document validator & derived-field extractor mirroring `src/community/Doc.php`
/// and `public/assets/community/doc-schema.json`.
pub mod doc {
    use super::*;

    pub const MAX_BLOCKS: usize = 3000;
    pub const MAX_SEGMENT_CHARS: usize = 2000;
    pub const MAX_TITLE_CHARS: usize = 200;
    pub const MAX_HREF_CHARS: usize = 2048;
    pub const MAX_ICON_CHARS: usize = 8;
    pub const MAX_EXCERPT_CHARS: usize = 200;
    pub const DEFAULT_TITLE: &str = "제목 없는 페이지";

    const BUILTIN_COLORS: &[&str] = &[
        "gray", "brown", "orange", "yellow", "green", "blue", "purple", "pink", "red",
    ];
    const VALID_FONTS: &[&str] = &["default", "serif", "mono"];
    const VALID_STATUSES: &[&str] = &["todo", "doing", "review", "done", "hold"];

    #[derive(Debug, Clone)]
    pub struct DocExtract {
        pub plain_text: String,
        pub excerpt: String,
        pub block_count: usize,
        pub block_rows: Vec<(Uuid, String, String)>,
        pub link_refs: Vec<(Uuid, Uuid)>,
        pub todo_states: HashMap<Uuid, (bool, String)>,
        pub tbox_file_refs: Vec<Uuid>,
        pub attachment_refs: Vec<Uuid>,
        pub button_ids: Vec<Uuid>,
        pub embed_hosts: Vec<String>,
        pub palette_names: Vec<String>,
        pub mention_user_ids: Vec<i64>,
        pub mention_page_ids: Vec<Uuid>,
        pub synced_sources: Vec<(Uuid, Value)>,
        pub synced_references: Vec<Uuid>,
    }

    pub fn empty_doc() -> Value {
        json!({ "schema": 1, "blocks": [] })
    }

    pub fn is_valid_font(f: &str) -> bool {
        VALID_FONTS.contains(&f)
    }

    pub fn is_valid_status(s: &str) -> bool {
        VALID_STATUSES.contains(&s)
    }

    pub fn is_valid_icon(s: &str) -> bool {
        let len = s.chars().count();
        (1..=MAX_ICON_CHARS).contains(&len)
            && !s.chars().any(|c| c.is_control())
    }

    pub fn is_valid_color(color: &str) -> bool {
        let base = color.strip_suffix("_bg").unwrap_or(color);
        if BUILTIN_COLORS.contains(&base) {
            return true;
        }
        // Custom palette names: [a-z0-9-]{1,32}
        !base.is_empty()
            && base.len() <= 32
            && base
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }

    pub fn embed_host(url: &str) -> Option<String> {
        let rest = url.strip_prefix("https://")?;
        let host_port = rest.split(['/', '?', '#']).next()?;
        if host_port.is_empty() || host_port.contains('@') {
            return None;
        }
        let host = host_port.split(':').next()?.to_ascii_lowercase();
        if host.is_empty() || !host.contains('.') {
            return None;
        }
        Some(host)
    }

    pub fn safe_href(href: &str) -> bool {
        if href.chars().count() > MAX_HREF_CHARS {
            return false;
        }
        let lower = href.trim().to_ascii_lowercase();
        lower.starts_with("https://")
            || lower.starts_with("http://")
            || lower.starts_with("mailto:")
            || lower.starts_with("page:")
    }

    /// Validates block document JSON structure against canonical `doc-schema.json`.
    pub fn validate_doc(doc: &Value) -> Result<(), &'static str> {
        let res = crate::doc::validate_doc(doc, 10);
        if res.ok {
            return Ok(());
        }
        let code = res
            .errors
            .first()
            .map(|e| e.reason.as_str())
            .unwrap_or("invalid_doc");
        Err(match code {
            "too_large" => "doc_too_large",
            "invalid_schema" => "invalid_schema",
            "invalid_blocks" => "invalid_blocks",
            "too_deep" => "depth_exceeded",
            "too_many_blocks" => "blocks_exceeded",
            "unknown_type" => "unknown_block_type",
            "bad_color" | "bad_palette_color" => "invalid_color",
            "bad_align" => "invalid_align",
            "bad_size" => "invalid_size",
            "bad_href" | "unsafe_scheme" => "invalid_link",
            "bad_embed" | "bad_embed_host" => "invalid_embed",
            "too_long" => "segment_too_long",
            _ => "invalid_doc",
        })
    }

    /// Extracts plain text, block rows, links, file/attachment refs, todo states,
    /// synced blocks, buttons, embeds, and custom palette names from a validated doc.
    pub fn extract_doc(doc: &Value) -> DocExtract {
        let ext = crate::doc::extract(doc);
        let excerpt: String = ext.plain_text.chars().take(MAX_EXCERPT_CHARS).collect();
        let mut block_rows = Vec::with_capacity(ext.blocks.len());
        for b in &ext.blocks {
            if let Ok(uid) = Uuid::parse_str(&b.block_id) {
                block_rows.push((uid, b.block_type.clone(), b.excerpt.clone()));
            }
        }
        let mut link_refs = Vec::with_capacity(ext.links.len());
        let mut mention_page_ids = Vec::new();
        for l in &ext.links {
            if let (Ok(fb), Ok(tp)) = (
                Uuid::parse_str(&l.from_block_id),
                Uuid::parse_str(&l.to_page_id),
            ) {
                link_refs.push((fb, tp));
                if !mention_page_ids.contains(&tp) {
                    mention_page_ids.push(tp);
                }
            }
        }
        let mut todo_states = HashMap::new();
        for td in &ext.todos {
            if let Ok(bid) = Uuid::parse_str(&td.block_id) {
                todo_states.insert(bid, (td.checked, td.text.clone()));
            }
        }
        let mut tbox_file_refs = Vec::new();
        for fr in &ext.files {
            if let Ok(u) = Uuid::parse_str(fr) {
                tbox_file_refs.push(u);
            }
        }
        let mut attachment_refs = Vec::new();
        for ar in &ext.atts {
            if let Ok(u) = Uuid::parse_str(ar) {
                attachment_refs.push(u);
            }
        }
        let mut mention_user_ids = Vec::new();
        for m in &ext.mentions {
            match m.kind.as_str() {
                "user" => {
                    if let crate::doc::MentionId::User(uid) = m.id {
                        if !mention_user_ids.contains(&uid) {
                            mention_user_ids.push(uid);
                        }
                    }
                }
                "page" => {
                    if let crate::doc::MentionId::Text(ref s) = m.id {
                        if let Ok(pid) = Uuid::parse_str(s) {
                            if !mention_page_ids.contains(&pid) {
                                mention_page_ids.push(pid);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let mut button_ids = Vec::new();
        let mut synced_sources = Vec::new();
        let mut synced_references = Vec::new();
        if let Some(blocks) = doc.get("blocks").and_then(|v| v.as_array()) {
            collect_extra_block_meta(
                blocks,
                &mut button_ids,
                &mut synced_sources,
                &mut synced_references,
            );
        }
        DocExtract {
            plain_text: ext.plain_text,
            excerpt,
            block_count: ext.blocks.len(),
            block_rows,
            link_refs,
            todo_states,
            tbox_file_refs,
            attachment_refs,
            button_ids,
            embed_hosts: ext.embeds,
            palette_names: ext.palette_names,
            mention_user_ids,
            mention_page_ids,
            synced_sources,
            synced_references,
        }
    }

    fn collect_extra_block_meta(
        blocks: &[Value],
        button_ids: &mut Vec<Uuid>,
        synced_sources: &mut Vec<(Uuid, Value)>,
        synced_references: &mut Vec<Uuid>,
    ) {
        for b in blocks {
            let Some(obj) = b.as_object() else { continue };
            let btype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            match btype {
                "button" => {
                    if let Some(aid) = obj
                        .get("automation_id")
                        .or_else(|| obj.get("button_id"))
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok())
                    {
                        if !button_ids.contains(&aid) {
                            button_ids.push(aid);
                        }
                    }
                }
                "synced_source" => {
                    if let Some(sid) = obj
                        .get("source_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok())
                    {
                        let kids = obj.get("children").cloned().unwrap_or_else(|| json!([]));
                        synced_sources.push((sid, kids));
                    }
                }
                "synced_ref" | "synced_block" => {
                    if let Some(sid) = obj
                        .get("source_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| Uuid::parse_str(s).ok())
                    {
                        if !synced_references.contains(&sid) {
                            synced_references.push(sid);
                        }
                    }
                }
                _ => {}
            }
            if let Some(children) = obj.get("children").and_then(|v| v.as_array()) {
                collect_extra_block_meta(children, button_ids, synced_sources, synced_references);
            }
        }
    }
}
