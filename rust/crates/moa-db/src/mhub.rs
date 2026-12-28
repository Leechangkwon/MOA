#![forbid(unsafe_code)]

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::Database;

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MhubPlatformRow {
    pub platform: String,
    pub label: String,
    pub enabled: bool,
    pub mode: String,
    pub endpoint_url: String,
    pub webhook_url: String,
    #[serde(skip_serializing)]
    pub encrypted_secret: Option<Vec<u8>>,
    #[serde(skip_serializing)]
    pub secret_nonce: Option<Vec<u8>>,
    pub last_offset: i64,
    pub last_status: String,
    pub sort_order: i32,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MhubPlatformPublic {
    pub platform: String,
    pub label: String,
    pub enabled: bool,
    pub mode: String,
    pub endpoint_url: String,
    pub webhook_url: String,
    pub has_secret: bool,
    pub last_offset: i64,
    pub last_status: String,
    pub sort_order: i32,
    pub updated_at: DateTime<Utc>,
}

impl MhubPlatformRow {
    pub fn to_public(&self) -> MhubPlatformPublic {
        MhubPlatformPublic {
            platform: self.platform.clone(),
            label: self.label.clone(),
            enabled: self.enabled,
            mode: self.mode.clone(),
            endpoint_url: self.endpoint_url.clone(),
            webhook_url: self.webhook_url.clone(),
            has_secret: self
                .encrypted_secret
                .as_ref()
                .is_some_and(|b| !b.is_empty()),
            last_offset: self.last_offset,
            last_status: self.last_status.clone(),
            sort_order: self.sort_order,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MhubRoomRow {
    pub room_id: String,
    pub room_name: String,
    pub source: String,
    pub platform: String,
    pub room_kind: String,
    pub member_count: i32,
    pub last_preview: String,
    pub last_message_at: DateTime<Utc>,
    pub last_ts: i64,
    pub unread_count: i32,
    pub is_favorite: bool,
    pub room_note: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MhubMessageRow {
    pub id: i64,
    pub room_id: String,
    pub room_name: String,
    pub platform: String,
    pub direction: String,
    pub sender: String,
    pub msg_type: String,
    pub body: String,
    pub attachments_json: Value,
    pub raw_json: Value,
    pub msg_ts: i64,
    pub kakao_log_id: String,
    pub is_pinned: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct MhubPacketLogRow {
    pub id: i64,
    pub direction: String,
    pub method: String,
    pub endpoint: String,
    pub status_code: i32,
    pub payload_json: Value,
    pub created_at: DateTime<Utc>,
}

pub struct UpsertMhubRoomInput<'a> {
    pub room_id: &'a str,
    pub room_name: &'a str,
    pub source: &'a str,
    pub platform: &'a str,
    pub room_kind: &'a str,
    pub member_count: i32,
    pub last_preview: &'a str,
    pub last_ts: i64,
    pub unread_count: Option<i32>,
    pub inc_unread: i32,
    pub init_favorite: Option<bool>,
    pub preserve_name: bool,
}

pub struct InsertMhubMessageInput<'a> {
    pub room_id: &'a str,
    pub room_name: &'a str,
    pub platform: &'a str,
    pub direction: &'a str,
    pub sender: &'a str,
    pub msg_type: &'a str,
    pub body: &'a str,
    pub attachments_json: &'a Value,
    pub raw_json: &'a Value,
    pub msg_ts: i64,
    pub kakao_log_id: &'a str,
}

impl Database {
    pub async fn list_mhub_platforms(&self) -> Result<Vec<MhubPlatformRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubPlatformRow>(
            "SELECT platform, label, enabled, mode, endpoint_url, webhook_url, \
                    encrypted_secret, secret_nonce, last_offset, last_status, sort_order, updated_at \
             FROM public.mhub_platforms \
             ORDER BY sort_order ASC, platform ASC",
        )
        .fetch_all(self.pool())
        .await
    }

    pub async fn get_mhub_platform(
        &self,
        platform: &str,
    ) -> Result<Option<MhubPlatformRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubPlatformRow>(
            "SELECT platform, label, enabled, mode, endpoint_url, webhook_url, \
                    encrypted_secret, secret_nonce, last_offset, last_status, sort_order, updated_at \
             FROM public.mhub_platforms WHERE platform = $1",
        )
        .bind(platform)
        .fetch_optional(self.pool())
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_mhub_platform(
        &self,
        platform: &str,
        label: &str,
        enabled: bool,
        mode: &str,
        endpoint_url: &str,
        webhook_url: &str,
        encrypted_secret: Option<&[u8]>,
        secret_nonce: Option<&[u8]>,
        last_offset: Option<i64>,
        last_status: &str,
        sort_order: i32,
    ) -> Result<MhubPlatformRow, sqlx::Error> {
        sqlx::query_as::<_, MhubPlatformRow>(
            "INSERT INTO public.mhub_platforms \
               (platform, label, enabled, mode, endpoint_url, webhook_url, \
                encrypted_secret, secret_nonce, last_offset, last_status, sort_order, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, COALESCE($9, 0), $10, $11, now()) \
             ON CONFLICT (platform) DO UPDATE SET \
               label = EXCLUDED.label, \
               enabled = EXCLUDED.enabled, \
               mode = EXCLUDED.mode, \
               endpoint_url = EXCLUDED.endpoint_url, \
               webhook_url = EXCLUDED.webhook_url, \
               encrypted_secret = COALESCE($7, public.mhub_platforms.encrypted_secret), \
               secret_nonce = COALESCE($8, public.mhub_platforms.secret_nonce), \
               last_offset = COALESCE($9, public.mhub_platforms.last_offset), \
               last_status = EXCLUDED.last_status, \
               updated_at = now() \
             RETURNING platform, label, enabled, mode, endpoint_url, webhook_url, \
                       encrypted_secret, secret_nonce, last_offset, last_status, sort_order, updated_at",
        )
        .bind(platform)
        .bind(label)
        .bind(enabled)
        .bind(mode)
        .bind(endpoint_url)
        .bind(webhook_url)
        .bind(encrypted_secret)
        .bind(secret_nonce)
        .bind(last_offset)
        .bind(last_status)
        .bind(sort_order)
        .fetch_one(self.pool())
        .await
    }

    pub async fn update_mhub_platform_offset(
        &self,
        platform: &str,
        offset: i64,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE public.mhub_platforms SET last_offset = $2, updated_at = now() WHERE platform = $1",
        )
        .bind(platform)
        .bind(offset)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn update_mhub_platform_status(
        &self,
        platform: &str,
        status: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE public.mhub_platforms SET last_status = $2, updated_at = now() WHERE platform = $1",
        )
        .bind(platform)
        .bind(status)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn list_mhub_rooms(&self, limit: i64) -> Result<Vec<MhubRoomRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubRoomRow>(
            "SELECT room_id, room_name, source, platform, room_kind, member_count, \
                    last_preview, last_message_at, last_ts, unread_count, is_favorite, room_note, updated_at \
             FROM public.mhub_rooms \
             ORDER BY is_favorite DESC, last_ts DESC, last_message_at DESC \
             LIMIT $1",
        )
        .bind(limit.clamp(1, 300))
        .fetch_all(self.pool())
        .await
    }

    pub async fn get_mhub_room(&self, room_id: &str) -> Result<Option<MhubRoomRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubRoomRow>(
            "SELECT room_id, room_name, source, platform, room_kind, member_count, \
                    last_preview, last_message_at, last_ts, unread_count, is_favorite, room_note, updated_at \
             FROM public.mhub_rooms WHERE room_id = $1",
        )
        .bind(room_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn upsert_mhub_room(&self, inp: &UpsertMhubRoomInput<'_>) -> Result<MhubRoomRow, sqlx::Error> {
        let fav_init = inp.init_favorite.unwrap_or(false);
        let init_unread = inp.unread_count.unwrap_or(inp.inc_unread.max(0));
        sqlx::query_as::<_, MhubRoomRow>(
            "INSERT INTO public.mhub_rooms \
               (room_id, room_name, source, platform, room_kind, member_count, \
                last_preview, last_message_at, last_ts, unread_count, is_favorite, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, \
                     CASE WHEN $8 > 0 THEN to_timestamp($8) ELSE now() END, \
                     $8, $9, $10, now()) \
             ON CONFLICT (room_id) DO UPDATE SET \
               room_name = CASE WHEN $11 AND public.mhub_rooms.room_name <> '' THEN public.mhub_rooms.room_name ELSE EXCLUDED.room_name END, \
               source = EXCLUDED.source, \
               platform = EXCLUDED.platform, \
               room_kind = CASE WHEN EXCLUDED.room_kind <> '' THEN EXCLUDED.room_kind ELSE public.mhub_rooms.room_kind END, \
               member_count = CASE WHEN EXCLUDED.member_count > 0 THEN EXCLUDED.member_count ELSE public.mhub_rooms.member_count END, \
               last_preview = CASE WHEN EXCLUDED.last_preview <> '' THEN EXCLUDED.last_preview ELSE public.mhub_rooms.last_preview END, \
               last_ts = GREATEST(public.mhub_rooms.last_ts, EXCLUDED.last_ts), \
               last_message_at = CASE WHEN EXCLUDED.last_ts > public.mhub_rooms.last_ts THEN to_timestamp(EXCLUDED.last_ts) ELSE GREATEST(public.mhub_rooms.last_message_at, now()) END, \
               unread_count = CASE WHEN $12::int IS NOT NULL THEN $12::int ELSE public.mhub_rooms.unread_count + $13 END, \
               updated_at = now() \
             RETURNING room_id, room_name, source, platform, room_kind, member_count, \
                       last_preview, last_message_at, last_ts, unread_count, is_favorite, room_note, updated_at",
        )
        .bind(inp.room_id)
        .bind(inp.room_name)
        .bind(inp.source)
        .bind(inp.platform)
        .bind(inp.room_kind)
        .bind(inp.member_count)
        .bind(inp.last_preview)
        .bind(inp.last_ts)
        .bind(init_unread)
        .bind(fav_init)
        .bind(inp.preserve_name)
        .bind(inp.unread_count)
        .bind(inp.inc_unread)
        .fetch_one(self.pool())
        .await
    }

    pub async fn clear_mhub_room_unread(&self, room_id: &str) -> Result<(), sqlx::Error> {
        sqlx::query("UPDATE public.mhub_rooms SET unread_count = 0 WHERE room_id = $1 AND unread_count > 0")
            .bind(room_id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn set_mhub_room_favorite(
        &self,
        room_id: &str,
        is_favorite: bool,
    ) -> Result<Option<MhubRoomRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubRoomRow>(
            "UPDATE public.mhub_rooms SET is_favorite = $2, updated_at = now() \
             WHERE room_id = $1 \
             RETURNING room_id, room_name, source, platform, room_kind, member_count, \
                       last_preview, last_message_at, last_ts, unread_count, is_favorite, room_note, updated_at",
        )
        .bind(room_id)
        .bind(is_favorite)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn set_mhub_room_note(
        &self,
        room_id: &str,
        note: &str,
    ) -> Result<Option<MhubRoomRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubRoomRow>(
            "UPDATE public.mhub_rooms SET room_note = $2, updated_at = now() \
             WHERE room_id = $1 \
             RETURNING room_id, room_name, source, platform, room_kind, member_count, \
                       last_preview, last_message_at, last_ts, unread_count, is_favorite, room_note, updated_at",
        )
        .bind(room_id)
        .bind(note)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn mhub_message_exists_by_log_id(
        &self,
        room_id: &str,
        kakao_log_id: &str,
    ) -> Result<bool, sqlx::Error> {
        if kakao_log_id.trim().is_empty() {
            return Ok(false);
        }
        let exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM public.mhub_messages WHERE room_id = $1 AND kakao_log_id = $2)",
        )
        .bind(room_id)
        .bind(kakao_log_id)
        .fetch_one(self.pool())
        .await?;
        Ok(exists)
    }

    pub async fn count_mhub_room_messages(&self, room_id: &str) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM public.mhub_messages WHERE room_id = $1",
        )
        .bind(room_id)
        .fetch_one(self.pool())
        .await
    }

    pub async fn insert_mhub_message(
        &self,
        inp: &InsertMhubMessageInput<'_>,
    ) -> Result<MhubMessageRow, sqlx::Error> {
        sqlx::query_as::<_, MhubMessageRow>(
            "INSERT INTO public.mhub_messages \
               (room_id, room_name, platform, direction, sender, msg_type, body, \
                attachments_json, raw_json, msg_ts, kakao_log_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, \
                     CASE WHEN $10 > 0 THEN to_timestamp($10) ELSE now() END) \
             RETURNING id, room_id, room_name, platform, direction, sender, msg_type, body, \
                       attachments_json, raw_json, msg_ts, kakao_log_id, is_pinned, created_at",
        )
        .bind(inp.room_id)
        .bind(inp.room_name)
        .bind(inp.platform)
        .bind(inp.direction)
        .bind(inp.sender)
        .bind(inp.msg_type)
        .bind(inp.body)
        .bind(inp.attachments_json)
        .bind(inp.raw_json)
        .bind(inp.msg_ts)
        .bind(inp.kakao_log_id)
        .fetch_one(self.pool())
        .await
    }

    pub async fn list_mhub_messages(
        &self,
        room_id: &str,
        after_id: i64,
        limit: i64,
    ) -> Result<Vec<MhubMessageRow>, sqlx::Error> {
        let mut rows = if after_id > 0 {
            sqlx::query_as::<_, MhubMessageRow>(
                "SELECT id, room_id, room_name, platform, direction, sender, msg_type, body, \
                        attachments_json, raw_json, msg_ts, kakao_log_id, is_pinned, created_at \
                 FROM public.mhub_messages \
                 WHERE room_id = $1 AND id > $2 \
                 ORDER BY id ASC LIMIT $3",
            )
            .bind(room_id)
            .bind(after_id)
            .bind(limit.clamp(1, 200))
            .fetch_all(self.pool())
            .await?
        } else {
            let mut desc = sqlx::query_as::<_, MhubMessageRow>(
                "SELECT id, room_id, room_name, platform, direction, sender, msg_type, body, \
                        attachments_json, raw_json, msg_ts, kakao_log_id, is_pinned, created_at \
                 FROM public.mhub_messages \
                 WHERE room_id = $1 \
                 ORDER BY id DESC LIMIT $2",
            )
            .bind(room_id)
            .bind(limit.clamp(1, 200))
            .fetch_all(self.pool())
            .await?;
            desc.reverse();
            desc
        };
        if after_id == 0 {
            rows.sort_by_key(|m| (m.msg_ts, m.id));
        }
        Ok(rows)
    }

    pub async fn get_mhub_message(&self, msg_id: i64) -> Result<Option<MhubMessageRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubMessageRow>(
            "SELECT id, room_id, room_name, platform, direction, sender, msg_type, body, \
                    attachments_json, raw_json, msg_ts, kakao_log_id, is_pinned, created_at \
             FROM public.mhub_messages WHERE id = $1",
        )
        .bind(msg_id)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn set_mhub_message_pinned(
        &self,
        msg_id: i64,
        is_pinned: bool,
    ) -> Result<Option<MhubMessageRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubMessageRow>(
            "UPDATE public.mhub_messages SET is_pinned = $2 WHERE id = $1 \
             RETURNING id, room_id, room_name, platform, direction, sender, msg_type, body, \
                       attachments_json, raw_json, msg_ts, kakao_log_id, is_pinned, created_at",
        )
        .bind(msg_id)
        .bind(is_pinned)
        .fetch_optional(self.pool())
        .await
    }

    pub async fn log_mhub_packet(
        &self,
        direction: &str,
        method: &str,
        endpoint: &str,
        status_code: i32,
        payload_json: &Value,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO public.mhub_packet_logs (direction, method, endpoint, status_code, payload_json) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(direction)
        .bind(method)
        .bind(endpoint)
        .bind(status_code)
        .bind(payload_json)
        .execute(self.pool())
        .await?;
        // Keep table compact (retain last 200 packet logs)
        let _ = sqlx::query(
            "DELETE FROM public.mhub_packet_logs \
             WHERE id < COALESCE((SELECT id FROM public.mhub_packet_logs ORDER BY id DESC OFFSET 200 LIMIT 1), 0)",
        )
        .execute(self.pool())
        .await;
        Ok(())
    }

    pub async fn list_mhub_packets(&self, limit: i64) -> Result<Vec<MhubPacketLogRow>, sqlx::Error> {
        sqlx::query_as::<_, MhubPacketLogRow>(
            "SELECT id, direction, method, endpoint, status_code, payload_json, created_at \
             FROM public.mhub_packet_logs ORDER BY id DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 50))
        .fetch_all(self.pool())
        .await
    }
}
