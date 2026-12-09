use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::Database;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewDocListRow {
    pub id: i64,
    pub public_id: Uuid,
    pub title: String,
    pub description: String,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub source_kind: String,
    pub source_ref: Option<String>,
    pub current_version: i32,
    pub created_by: i64,
    pub owner_username: String,
    pub owner_display_name: Option<String>,
    pub latest_file_kind: String,
    pub latest_page_count: i32,
    pub latest_render_status: String,
    pub feedback_pages: i64,
    pub open_comments: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewDocRow {
    pub id: i64,
    pub public_id: Uuid,
    pub title: String,
    pub description: String,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub team_name: Option<String>,
    pub source_kind: String,
    pub source_ref: Option<String>,
    pub current_version: i32,
    pub created_by: i64,
    pub owner_username: String,
    pub owner_display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewVersionRow {
    pub id: i64,
    pub doc_id: i64,
    pub version_no: i32,
    pub file_kind: String,
    pub original_name: String,
    pub stored_rel_path: String,
    pub sha256: String,
    pub byte_size: i64,
    pub page_count: i32,
    pub render_status: String,
    pub render_note: String,
    pub change_summary: String,
    pub created_by: i64,
    pub creator_name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewPageRow {
    pub id: i64,
    pub public_id: Uuid,
    pub version_id: i64,
    pub page_no: i32,
    pub label: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub image_rel_path: Option<String>,
    pub meta: Value,
    pub review_status: String,
    pub tags: Value,
    pub last_seq: i64,
    pub updated_at: DateTime<Utc>,
    pub element_count: i64,
    pub comment_count: i64,
    pub open_comment_count: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewElementRow {
    pub element_id: String,
    pub el_type: String,
    pub version: i32,
    pub version_nonce: i64,
    pub is_deleted: bool,
    pub data: Value,
    pub updated_seq: i64,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewCommentRow {
    pub id: i64,
    pub page_id: i64,
    pub parent_id: Option<i64>,
    pub author_id: i64,
    pub author_username: String,
    pub author_display_name: Option<String>,
    pub body: String,
    pub tags: Value,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolved_by: Option<i64>,
    pub resolved_by_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewVersionCommentRow {
    pub page_no: i32,
    pub id: i64,
    pub parent_id: Option<i64>,
    pub author_id: i64,
    pub author_name: String,
    pub body: String,
    pub tags: Value,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReviewEditLogRow {
    pub id: i64,
    pub doc_id: i64,
    pub from_version: i32,
    pub to_version: i32,
    pub page_no: i32,
    pub actor_id: i64,
    pub actor_name: String,
    pub diff_json: Value,
    pub summary: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewReviewDocInput<'a> {
    pub public_id: Uuid,
    pub title: &'a str,
    pub description: &'a str,
    pub visibility: &'a str,
    pub team_id: Option<i64>,
    pub source_kind: &'a str,
    pub source_ref: Option<&'a str>,
    pub created_by: i64,
}

#[derive(Debug, Clone)]
pub struct NewReviewVersionInput<'a> {
    pub file_kind: &'a str,
    pub original_name: &'a str,
    pub stored_rel_path: &'a str,
    pub sha256: &'a str,
    pub byte_size: i64,
    pub page_count: i32,
    pub render_status: &'a str,
    pub render_note: &'a str,
    pub change_summary: &'a str,
    pub created_by: i64,
}

#[derive(Debug, Clone)]
pub struct NewReviewPageInput {
    pub page_no: i32,
    pub label: String,
    pub title: String,
    pub width: i32,
    pub height: i32,
    pub image_rel_path: Option<String>,
    pub meta: Value,
}

#[derive(Debug, Clone)]
pub struct UpsertReviewElementInput {
    pub element_id: String,
    pub el_type: String,
    pub version: i32,
    pub version_nonce: i64,
    pub is_deleted: bool,
    pub data: Value,
}

#[derive(Debug, Clone)]
pub struct ReviewCommentTarget {
    pub comment_id: i64,
    pub page_id: i64,
    pub author_id: i64,
    pub doc_id: i64,
    pub doc_public_id: Uuid,
    pub doc_created_by: i64,
    pub visibility: String,
    pub team_id: Option<i64>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, sqlx::FromRow)]
struct CommentTargetSqlRow {
    comment_id: i64,
    page_id: i64,
    author_id: i64,
    doc_id: i64,
    doc_public_id: Uuid,
    doc_created_by: i64,
    visibility: String,
    team_id: Option<i64>,
    archived_at: Option<DateTime<Utc>>,
}

impl Database {
    pub async fn list_review_documents(
        &self,
        user_id: i64,
        is_admin: bool,
        is_guest: bool,
        team_id: Option<i64>,
    ) -> Result<Vec<ReviewDocListRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewDocListRow>(
            "SELECT d.id, d.public_id, d.title, d.description, d.visibility, d.team_id, \
                    t.name AS team_name, d.source_kind, d.source_ref, d.current_version, \
                    d.created_by, u.username AS owner_username, u.display_name AS owner_display_name, \
                    COALESCE(v.file_kind, 'pdf') AS latest_file_kind, \
                    COALESCE(v.page_count, 1) AS latest_page_count, \
                    COALESCE(v.render_status, 'ready') AS latest_render_status, \
                    COALESCE((SELECT count(*) FROM public.review_pages p \
                              WHERE p.version_id = v.id \
                                AND p.review_status IN ('feedback', 'changes_requested')), 0) AS feedback_pages, \
                    COALESCE((SELECT count(*) FROM public.review_comments c \
                              JOIN public.review_pages p ON p.id = c.page_id \
                              WHERE p.version_id = v.id AND c.resolved_at IS NULL), 0) AS open_comments, \
                    d.created_at, d.updated_at \
             FROM public.review_documents d \
             JOIN public.users u ON u.id = d.created_by \
             LEFT JOIN public.teams t ON t.id = d.team_id \
             LEFT JOIN public.review_versions v ON v.doc_id = d.id AND v.version_no = d.current_version \
             WHERE d.archived_at IS NULL \
               AND ( \
                 (d.visibility = 'private' AND d.created_by = $1) \
                 OR (d.visibility = 'team' AND (d.created_by = $1 OR $2 OR ($4::bigint IS NOT NULL AND d.team_id = $4))) \
                 OR (d.visibility = 'company' AND (d.created_by = $1 OR $2 OR NOT $3)) \
               ) \
             ORDER BY d.updated_at DESC, d.id DESC \
             LIMIT 200",
        )
        .bind(user_id)
        .bind(is_admin)
        .bind(is_guest)
        .bind(team_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_review_doc_by_public_id(
        &self,
        public_id: Uuid,
    ) -> Result<Option<ReviewDocRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewDocRow>(
            "SELECT d.id, d.public_id, d.title, d.description, d.visibility, d.team_id, \
                    t.name AS team_name, d.source_kind, d.source_ref, d.current_version, \
                    d.created_by, u.username AS owner_username, u.display_name AS owner_display_name, \
                    d.created_at, d.updated_at, d.archived_at \
             FROM public.review_documents d \
             JOIN public.users u ON u.id = d.created_by \
             LEFT JOIN public.teams t ON t.id = d.team_id \
             WHERE d.public_id = $1",
        )
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn insert_review_document_with_v1(
        &self,
        doc: &NewReviewDocInput<'_>,
        ver: &NewReviewVersionInput<'_>,
        pages: &[NewReviewPageInput],
    ) -> Result<(ReviewDocRow, ReviewVersionRow), sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let doc_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.review_documents \
                (public_id, title, description, visibility, team_id, source_kind, source_ref, current_version, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 1, $8) \
             RETURNING id",
        )
        .bind(doc.public_id)
        .bind(doc.title)
        .bind(doc.description)
        .bind(doc.visibility)
        .bind(doc.team_id)
        .bind(doc.source_kind)
        .bind(doc.source_ref)
        .bind(doc.created_by)
        .fetch_one(&mut *tx)
        .await?;

        let version_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.review_versions \
                (doc_id, version_no, file_kind, original_name, stored_rel_path, sha256, byte_size, \
                 page_count, render_status, render_note, change_summary, created_by) \
             VALUES ($1, 1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             RETURNING id",
        )
        .bind(doc_id)
        .bind(ver.file_kind)
        .bind(ver.original_name)
        .bind(ver.stored_rel_path)
        .bind(ver.sha256)
        .bind(ver.byte_size)
        .bind(ver.page_count)
        .bind(ver.render_status)
        .bind(ver.render_note)
        .bind(ver.change_summary)
        .bind(ver.created_by)
        .fetch_one(&mut *tx)
        .await?;

        for p in pages {
            sqlx::query(
                "INSERT INTO public.review_pages \
                    (version_id, page_no, label, title, width, height, image_rel_path, meta) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(version_id)
            .bind(p.page_no)
            .bind(&p.label)
            .bind(&p.title)
            .bind(p.width)
            .bind(p.height)
            .bind(&p.image_rel_path)
            .bind(&p.meta)
            .execute(&mut *tx)
            .await?;
        }

        let doc_row = sqlx::query_as::<_, ReviewDocRow>(
            "SELECT d.id, d.public_id, d.title, d.description, d.visibility, d.team_id, \
                    t.name AS team_name, d.source_kind, d.source_ref, d.current_version, \
                    d.created_by, u.username AS owner_username, u.display_name AS owner_display_name, \
                    d.created_at, d.updated_at, d.archived_at \
             FROM public.review_documents d \
             JOIN public.users u ON u.id = d.created_by \
             LEFT JOIN public.teams t ON t.id = d.team_id \
             WHERE d.id = $1",
        )
        .bind(doc_id)
        .fetch_one(&mut *tx)
        .await?;

        let ver_row = sqlx::query_as::<_, ReviewVersionRow>(
            "SELECT v.id, v.doc_id, v.version_no, v.file_kind, v.original_name, v.stored_rel_path, \
                    v.sha256, v.byte_size, v.page_count, v.render_status, v.render_note, \
                    v.change_summary, v.created_by, COALESCE(u.display_name, u.username) AS creator_name, \
                    v.created_at \
             FROM public.review_versions v \
             JOIN public.users u ON u.id = v.created_by \
             WHERE v.id = $1",
        )
        .bind(version_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok((doc_row, ver_row))
    }

    pub async fn update_review_document(
        &self,
        doc_id: i64,
        title: &str,
        description: &str,
        visibility: &str,
        team_id: Option<i64>,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.review_documents \
             SET title = $2, description = $3, visibility = $4, team_id = $5, updated_at = now() \
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(doc_id)
        .bind(title)
        .bind(description)
        .bind(visibility)
        .bind(team_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn archive_review_document(&self, doc_id: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE public.review_documents \
             SET archived_at = now(), updated_at = now() \
             WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(doc_id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_review_versions(&self, doc_id: i64) -> Result<Vec<ReviewVersionRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewVersionRow>(
            "SELECT v.id, v.doc_id, v.version_no, v.file_kind, v.original_name, v.stored_rel_path, \
                    v.sha256, v.byte_size, v.page_count, v.render_status, v.render_note, \
                    v.change_summary, v.created_by, COALESCE(u.display_name, u.username) AS creator_name, \
                    v.created_at \
             FROM public.review_versions v \
             JOIN public.users u ON u.id = v.created_by \
             WHERE v.doc_id = $1 \
             ORDER BY v.version_no DESC",
        )
        .bind(doc_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_review_version(
        &self,
        doc_id: i64,
        version_no: i32,
    ) -> Result<Option<ReviewVersionRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewVersionRow>(
            "SELECT v.id, v.doc_id, v.version_no, v.file_kind, v.original_name, v.stored_rel_path, \
                    v.sha256, v.byte_size, v.page_count, v.render_status, v.render_note, \
                    v.change_summary, v.created_by, COALESCE(u.display_name, u.username) AS creator_name, \
                    v.created_at \
             FROM public.review_versions v \
             JOIN public.users u ON u.id = v.created_by \
             WHERE v.doc_id = $1 AND v.version_no = $2",
        )
        .bind(doc_id)
        .bind(version_no)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn next_review_version_number(&self, doc_id: i64) -> Result<i32, sqlx::Error> {
        let cur: Option<i32> = sqlx::query_scalar(
            "SELECT max(version_no) FROM public.review_versions WHERE doc_id = $1",
        )
        .bind(doc_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(cur.unwrap_or(0) + 1)
    }

    pub async fn insert_next_review_version(
        &self,
        doc_id: i64,
        version_no: i32,
        ver: &NewReviewVersionInput<'_>,
        pages: &[NewReviewPageInput],
        edit_log: Option<(i32, i32, Value, &str)>,
    ) -> Result<ReviewVersionRow, sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let version_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.review_versions \
                (doc_id, version_no, file_kind, original_name, stored_rel_path, sha256, byte_size, \
                 page_count, render_status, render_note, change_summary, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             RETURNING id",
        )
        .bind(doc_id)
        .bind(version_no)
        .bind(ver.file_kind)
        .bind(ver.original_name)
        .bind(ver.stored_rel_path)
        .bind(ver.sha256)
        .bind(ver.byte_size)
        .bind(ver.page_count)
        .bind(ver.render_status)
        .bind(ver.render_note)
        .bind(ver.change_summary)
        .bind(ver.created_by)
        .fetch_one(&mut *tx)
        .await?;

        for p in pages {
            sqlx::query(
                "INSERT INTO public.review_pages \
                    (version_id, page_no, label, title, width, height, image_rel_path, meta) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(version_id)
            .bind(p.page_no)
            .bind(&p.label)
            .bind(&p.title)
            .bind(p.width)
            .bind(p.height)
            .bind(&p.image_rel_path)
            .bind(&p.meta)
            .execute(&mut *tx)
            .await?;
        }

        if let Some((from_ver, page_no, diff_json, summary)) = edit_log {
            sqlx::query(
                "INSERT INTO public.review_edit_logs \
                    (doc_id, from_version, to_version, page_no, actor_id, diff_json, summary) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(doc_id)
            .bind(from_ver)
            .bind(version_no)
            .bind(page_no)
            .bind(ver.created_by)
            .bind(diff_json)
            .bind(summary)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query(
            "UPDATE public.review_documents \
             SET current_version = GREATEST(current_version, $2), updated_at = now() \
             WHERE id = $1",
        )
        .bind(doc_id)
        .bind(version_no)
        .execute(&mut *tx)
        .await?;

        let ver_row = sqlx::query_as::<_, ReviewVersionRow>(
            "SELECT v.id, v.doc_id, v.version_no, v.file_kind, v.original_name, v.stored_rel_path, \
                    v.sha256, v.byte_size, v.page_count, v.render_status, v.render_note, \
                    v.change_summary, v.created_by, COALESCE(u.display_name, u.username) AS creator_name, \
                    v.created_at \
             FROM public.review_versions v \
             JOIN public.users u ON u.id = v.created_by \
             WHERE v.id = $1",
        )
        .bind(version_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(ver_row)
    }

    pub async fn update_version_html_in_place(
        &self,
        doc_id: i64,
        version_id: i64,
        version_no: i32,
        page_id: i64,
        page_no: i32,
        new_sha256: &str,
        new_byte_size: i64,
        new_page_title: Option<&str>,
        actor_id: i64,
        diff_json: &Value,
        summary: &str,
    ) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        sqlx::query(
            "UPDATE public.review_versions SET sha256 = $2, byte_size = $3 WHERE id = $1",
        )
        .bind(version_id)
        .bind(new_sha256)
        .bind(new_byte_size)
        .execute(&mut *tx)
        .await?;

        if let Some(title) = new_page_title {
            sqlx::query(
                "UPDATE public.review_pages SET title = $2, updated_at = now() WHERE id = $1",
            )
            .bind(page_id)
            .bind(title)
            .execute(&mut *tx)
            .await?;
        }

        sqlx::query(
            "INSERT INTO public.review_edit_logs \
                (doc_id, from_version, to_version, page_no, actor_id, diff_json, summary) \
             VALUES ($1, $2, $2, $3, $4, $5, $6)",
        )
        .bind(doc_id)
        .bind(version_no)
        .bind(page_no)
        .bind(actor_id)
        .bind(diff_json)
        .bind(summary)
        .execute(&mut *tx)
        .await?;

        sqlx::query("UPDATE public.review_documents SET updated_at = now() WHERE id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn list_review_edit_logs(
        &self,
        doc_id: i64,
    ) -> Result<Vec<ReviewEditLogRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewEditLogRow>(
            "SELECT l.id, l.doc_id, l.from_version, l.to_version, l.page_no, l.actor_id, \
                    COALESCE(u.display_name, u.username) AS actor_name, \
                    l.diff_json, l.summary, l.created_at \
             FROM public.review_edit_logs l \
             JOIN public.users u ON u.id = l.actor_id \
             WHERE l.doc_id = $1 \
             ORDER BY l.created_at DESC, l.id DESC \
             LIMIT 100",
        )
        .bind(doc_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_review_pages(
        &self,
        version_id: i64,
    ) -> Result<Vec<ReviewPageRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewPageRow>(
            "SELECT p.id, p.public_id, p.version_id, p.page_no, p.label, p.title, p.width, p.height, \
                    p.image_rel_path, p.meta, p.review_status, p.tags, p.last_seq, p.updated_at, \
                    COALESCE((SELECT count(*) FROM public.review_page_elements e \
                              WHERE e.page_id = p.id AND NOT e.is_deleted), 0) AS element_count, \
                    COALESCE((SELECT count(*) FROM public.review_comments c \
                              WHERE c.page_id = p.id), 0) AS comment_count, \
                    COALESCE((SELECT count(*) FROM public.review_comments c \
                              WHERE c.page_id = p.id AND c.resolved_at IS NULL), 0) AS open_comment_count \
             FROM public.review_pages p \
             WHERE p.version_id = $1 \
             ORDER BY p.page_no ASC",
        )
        .bind(version_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn find_review_page(
        &self,
        version_id: i64,
        page_no: i32,
    ) -> Result<Option<ReviewPageRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewPageRow>(
            "SELECT p.id, p.public_id, p.version_id, p.page_no, p.label, p.title, p.width, p.height, \
                    p.image_rel_path, p.meta, p.review_status, p.tags, p.last_seq, p.updated_at, \
                    COALESCE((SELECT count(*) FROM public.review_page_elements e \
                              WHERE e.page_id = p.id AND NOT e.is_deleted), 0) AS element_count, \
                    COALESCE((SELECT count(*) FROM public.review_comments c \
                              WHERE c.page_id = p.id), 0) AS comment_count, \
                    COALESCE((SELECT count(*) FROM public.review_comments c \
                              WHERE c.page_id = p.id AND c.resolved_at IS NULL), 0) AS open_comment_count \
             FROM public.review_pages p \
             WHERE p.version_id = $1 AND p.page_no = $2",
        )
        .bind(version_id)
        .bind(page_no)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn update_review_page_meta(
        &self,
        doc_id: i64,
        page_id: i64,
        review_status: &str,
        tags: &Value,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let res = sqlx::query(
            "UPDATE public.review_pages \
             SET review_status = $2, tags = $3, updated_at = now() \
             WHERE id = $1",
        )
        .bind(page_id)
        .bind(review_status)
        .bind(tags)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE public.review_documents SET updated_at = now() WHERE id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_review_elements(
        &self,
        page_id: i64,
        since_seq: Option<i64>,
    ) -> Result<Vec<ReviewElementRow>, sqlx::Error> {
        if let Some(seq) = since_seq {
            sqlx::query_as::<_, ReviewElementRow>(
                "SELECT element_id, el_type, version, version_nonce, is_deleted, data, updated_seq, updated_at \
                 FROM public.review_page_elements \
                 WHERE page_id = $1 AND updated_seq > $2 \
                 ORDER BY updated_seq ASC",
            )
            .bind(page_id)
            .bind(seq)
            .fetch_all(&self.pool)
            .await
        } else {
            sqlx::query_as::<_, ReviewElementRow>(
                "SELECT element_id, el_type, version, version_nonce, is_deleted, data, updated_seq, updated_at \
                 FROM public.review_page_elements \
                 WHERE page_id = $1 AND NOT is_deleted \
                 ORDER BY updated_seq ASC",
            )
            .bind(page_id)
            .fetch_all(&self.pool)
            .await
        }
    }

    pub async fn upsert_review_elements(
        &self,
        doc_id: i64,
        page_id: i64,
        user_id: i64,
        incoming: &[UpsertReviewElementInput],
    ) -> Result<(i64, Vec<ReviewElementRow>, Vec<ReviewElementRow>), sqlx::Error> {
        let mut tx = self.pool.begin().await?;

        let current_seq: i64 = sqlx::query_scalar(
            "SELECT last_seq FROM public.review_pages WHERE id = $1 FOR UPDATE",
        )
        .bind(page_id)
        .fetch_one(&mut *tx)
        .await?;

        #[derive(sqlx::FromRow)]
        struct ExistingElem {
            version: i32,
            version_nonce: i64,
            is_deleted: bool,
            data: Value,
            el_type: String,
            updated_seq: i64,
            updated_at: DateTime<Utc>,
        }

        let mut next_seq = current_seq;
        let mut accepted = Vec::new();
        let mut conflicts = Vec::new();

        for item in incoming {
            let existing = sqlx::query_as::<_, ExistingElem>(
                "SELECT version, version_nonce, is_deleted, data, el_type, updated_seq, updated_at \
                 FROM public.review_page_elements \
                 WHERE page_id = $1 AND element_id = $2",
            )
            .bind(page_id)
            .bind(&item.element_id)
            .fetch_optional(&mut *tx)
            .await?;

            if let Some(ex) = existing {
                if item.version < ex.version
                    || (item.version == ex.version && item.version_nonce < ex.version_nonce)
                {
                    conflicts.push(ReviewElementRow {
                        element_id: item.element_id.clone(),
                        el_type: ex.el_type,
                        version: ex.version,
                        version_nonce: ex.version_nonce,
                        is_deleted: ex.is_deleted,
                        data: ex.data,
                        updated_seq: ex.updated_seq,
                        updated_at: ex.updated_at,
                    });
                    continue;
                }
                if item.version == ex.version
                    && item.version_nonce == ex.version_nonce
                    && item.is_deleted == ex.is_deleted
                {
                    continue;
                }
            }

            next_seq += 1;
            let row = sqlx::query_as::<_, ReviewElementRow>(
                "INSERT INTO public.review_page_elements \
                    (page_id, element_id, el_type, version, version_nonce, is_deleted, data, \
                     created_by, updated_by, updated_seq) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8, $9) \
                 ON CONFLICT (page_id, element_id) DO UPDATE SET \
                    el_type = EXCLUDED.el_type, \
                    version = EXCLUDED.version, \
                    version_nonce = EXCLUDED.version_nonce, \
                    is_deleted = EXCLUDED.is_deleted, \
                    data = EXCLUDED.data, \
                    updated_by = EXCLUDED.updated_by, \
                    updated_seq = EXCLUDED.updated_seq, \
                    updated_at = now() \
                 RETURNING element_id, el_type, version, version_nonce, is_deleted, data, updated_seq, updated_at",
            )
            .bind(page_id)
            .bind(&item.element_id)
            .bind(&item.el_type)
            .bind(item.version)
            .bind(item.version_nonce)
            .bind(item.is_deleted)
            .bind(&item.data)
            .bind(user_id)
            .bind(next_seq)
            .fetch_one(&mut *tx)
            .await?;

            accepted.push(row);
        }

        if next_seq != current_seq {
            sqlx::query(
                "UPDATE public.review_pages \
                 SET last_seq = $2, \
                     review_status = CASE WHEN review_status = 'unreviewed' THEN 'feedback' ELSE review_status END, \
                     updated_at = now() \
                 WHERE id = $1",
            )
            .bind(page_id)
            .bind(next_seq)
            .execute(&mut *tx)
            .await?;

            sqlx::query("UPDATE public.review_documents SET updated_at = now() WHERE id = $1")
                .bind(doc_id)
                .execute(&mut *tx)
                .await?;
        }

        tx.commit().await?;
        Ok((next_seq, accepted, conflicts))
    }

    pub async fn list_review_comments(
        &self,
        page_id: i64,
    ) -> Result<Vec<ReviewCommentRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewCommentRow>(
            "SELECT c.id, c.page_id, c.parent_id, c.author_id, \
                    au.username AS author_username, au.display_name AS author_display_name, \
                    c.body, c.tags, c.resolved_at, c.resolved_by, \
                    COALESCE(ru.display_name, ru.username) AS resolved_by_name, \
                    c.created_at, c.updated_at \
             FROM public.review_comments c \
             JOIN public.users au ON au.id = c.author_id \
             LEFT JOIN public.users ru ON ru.id = c.resolved_by \
             WHERE c.page_id = $1 \
             ORDER BY c.created_at ASC, c.id ASC",
        )
        .bind(page_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_version_comments(
        &self,
        version_id: i64,
    ) -> Result<Vec<ReviewVersionCommentRow>, sqlx::Error> {
        sqlx::query_as::<_, ReviewVersionCommentRow>(
            "SELECT p.page_no, c.id, c.parent_id, c.author_id, \
                    COALESCE(au.display_name, au.username) AS author_name, \
                    c.body, c.tags, c.resolved_at, c.created_at \
             FROM public.review_comments c \
             JOIN public.review_pages p ON p.id = c.page_id \
             JOIN public.users au ON au.id = c.author_id \
             WHERE p.version_id = $1 \
             ORDER BY p.page_no ASC, c.created_at ASC, c.id ASC",
        )
        .bind(version_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn insert_review_comment(
        &self,
        doc_id: i64,
        page_id: i64,
        parent_id: Option<i64>,
        author_id: i64,
        body: &str,
        tags: &Value,
    ) -> Result<Option<ReviewCommentRow>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        if let Some(pid) = parent_id {
            let same_page: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM public.review_comments WHERE id = $1 AND page_id = $2)",
            )
            .bind(pid)
            .bind(page_id)
            .fetch_one(&mut *tx)
            .await?;
            if !same_page {
                tx.rollback().await?;
                return Ok(None);
            }
        }

        let cid: i64 = sqlx::query_scalar(
            "INSERT INTO public.review_comments (page_id, parent_id, author_id, body, tags) \
             VALUES ($1, $2, $3, $4, $5) RETURNING id",
        )
        .bind(page_id)
        .bind(parent_id)
        .bind(author_id)
        .bind(body)
        .bind(tags)
        .fetch_one(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE public.review_pages \
             SET review_status = CASE WHEN review_status = 'unreviewed' THEN 'feedback' ELSE review_status END, \
                 updated_at = now() \
             WHERE id = $1",
        )
        .bind(page_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query("UPDATE public.review_documents SET updated_at = now() WHERE id = $1")
            .bind(doc_id)
            .execute(&mut *tx)
            .await?;

        let row = sqlx::query_as::<_, ReviewCommentRow>(
            "SELECT c.id, c.page_id, c.parent_id, c.author_id, \
                    au.username AS author_username, au.display_name AS author_display_name, \
                    c.body, c.tags, c.resolved_at, c.resolved_by, \
                    COALESCE(ru.display_name, ru.username) AS resolved_by_name, \
                    c.created_at, c.updated_at \
             FROM public.review_comments c \
             JOIN public.users au ON au.id = c.author_id \
             LEFT JOIN public.users ru ON ru.id = c.resolved_by \
             WHERE c.id = $1",
        )
        .bind(cid)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(Some(row))
    }

    pub async fn find_review_comment_target(
        &self,
        comment_id: i64,
    ) -> Result<Option<ReviewCommentTarget>, sqlx::Error> {
        let row = sqlx::query_as::<_, CommentTargetSqlRow>(
            "SELECT c.id AS comment_id, c.page_id, c.author_id, d.id AS doc_id, \
                    d.public_id AS doc_public_id, d.created_by AS doc_created_by, \
                    d.visibility, d.team_id, d.archived_at \
             FROM public.review_comments c \
             JOIN public.review_pages p ON p.id = c.page_id \
             JOIN public.review_versions v ON v.id = p.version_id \
             JOIN public.review_documents d ON d.id = v.doc_id \
             WHERE c.id = $1",
        )
        .bind(comment_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| ReviewCommentTarget {
            comment_id: r.comment_id,
            page_id: r.page_id,
            author_id: r.author_id,
            doc_id: r.doc_id,
            doc_public_id: r.doc_public_id,
            doc_created_by: r.doc_created_by,
            visibility: r.visibility,
            team_id: r.team_id,
            archived_at: r.archived_at,
        }))
    }

    pub async fn update_review_comment(
        &self,
        comment_id: i64,
        body: Option<&str>,
        resolved: Option<(bool, i64)>,
    ) -> Result<Option<ReviewCommentRow>, sqlx::Error> {
        if let Some(b) = body {
            sqlx::query(
                "UPDATE public.review_comments SET body = $2, updated_at = now() WHERE id = $1",
            )
            .bind(comment_id)
            .bind(b)
            .execute(&self.pool)
            .await?;
        }
        if let Some((is_resolved, actor_id)) = resolved {
            if is_resolved {
                sqlx::query(
                    "UPDATE public.review_comments \
                     SET resolved_at = now(), resolved_by = $2, updated_at = now() \
                     WHERE id = $1",
                )
                .bind(comment_id)
                .bind(actor_id)
                .execute(&self.pool)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE public.review_comments \
                     SET resolved_at = NULL, resolved_by = NULL, updated_at = now() \
                     WHERE id = $1",
                )
                .bind(comment_id)
                .execute(&self.pool)
                .await?;
            }
        }

        sqlx::query_as::<_, ReviewCommentRow>(
            "SELECT c.id, c.page_id, c.parent_id, c.author_id, \
                    au.username AS author_username, au.display_name AS author_display_name, \
                    c.body, c.tags, c.resolved_at, c.resolved_by, \
                    COALESCE(ru.display_name, ru.username) AS resolved_by_name, \
                    c.created_at, c.updated_at \
             FROM public.review_comments c \
             JOIN public.users au ON au.id = c.author_id \
             LEFT JOIN public.users ru ON ru.id = c.resolved_by \
             WHERE c.id = $1",
        )
        .bind(comment_id)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn delete_review_comment(&self, comment_id: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query("DELETE FROM public.review_comments WHERE id = $1")
            .bind(comment_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }
}
