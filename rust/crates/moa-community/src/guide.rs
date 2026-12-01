use std::collections::HashMap;
use std::fmt;

use chrono::{DateTime, SecondsFormat, Utc};
use moa_core::authz::{
    can_admin, can_community_write, can_manage_users, uploadable_levels, PermissionSpec,
};
use moa_db::is_unique_violation;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;

// ─── BriefingText (BriefingText.php) ─────────────────────────────────────────

pub trait BriefingText {
    fn summary(&self, kind: &str) -> &'static str;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultBriefingText;

impl BriefingText for DefaultBriefingText {
    fn summary(&self, kind: &str) -> &'static str {
        briefing_summary(kind)
    }
}

/// Fixed inspectable Korean labels matching `DefaultBriefingText::LABELS` in `src/community/BriefingText.php`.
pub fn briefing_summary(kind: &str) -> &'static str {
    match kind {
        "overdue" => "기한이 지난 업무입니다.",
        "due_today" => "오늘까지 처리할 업무입니다.",
        "review" => "검토를 기다리는 업무입니다.",
        "mention" => "나를 부른 댓글에 아직 답하지 않았습니다.",
        "missed_comment" => "어제 받은 댓글에 아직 답하지 않았습니다.",
        "notice" => "아직 읽지 않은 공지입니다.",
        "verify_expired" => "문서의 검증 기한이 지났습니다.",
        "recurring" => "오늘 자동으로 만들어진 반복 업무입니다.",
        "unchecked" => "아직 끝내지 않은 체크 항목입니다.",
        "question" => "내 질문이 아직 해결되지 않았습니다.",
        "pending_file" => "올린 파일의 검사를 기다리고 있습니다.",
        "expiring_share" => "24시간 안에 공유 링크가 만료됩니다.",
        _ => "확인할 업무입니다.",
    }
}

// ─── Errors ──────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub enum GuideError {
    BadRequest(&'static str),
    Refused { status: u16, message: &'static str },
    NotReady(&'static str),
    Db(sqlx::Error),
}

impl fmt::Display for GuideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(code) => write!(f, "{code}"),
            Self::Refused { status, message } => write!(f, "{status}: {message}"),
            Self::NotReady(msg) => write!(f, "{msg}"),
            Self::Db(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for GuideError {}

impl From<sqlx::Error> for GuideError {
    fn from(err: sqlx::Error) -> Self {
        Self::Db(err)
    }
}

// ─── UsageGuide (UsageGuide.php) ─────────────────────────────────────────────

pub const USAGE_GUIDE_VERSION: i32 = 1;
pub const USAGE_GUIDE_CONTEXTS: [&str; 10] = [
    "overview",
    "threads",
    "workspace",
    "files",
    "account",
    "messenger",
    "composer",
    "story",
    "travel",
    "today",
];
pub const USAGE_GUIDE_STATUSES: [&str; 3] = ["active", "dismissed", "completed"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageGuideState {
    pub version: i32,
    pub status: String,
    pub context: String,
    pub step: i32,
    pub offer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageGuideUpdate {
    pub status: String,
    pub context: String,
    pub step: i32,
}

#[derive(Debug, sqlx::FromRow)]
struct UsageGuideRow {
    status: Option<String>,
    context: Option<String>,
    step: Option<i16>,
    eligible: Option<bool>,
}

pub async fn usage_guide_ready(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT to_regclass('community.usage_guides') IS NOT NULL \
         AND to_regclass('community.usage_guide_versions') IS NOT NULL",
    )
    .fetch_one(pool)
    .await
}

pub fn validate_usage_guide(body: &Value) -> Result<UsageGuideUpdate, &'static str> {
    let obj = body.as_object().ok_or("guide_state")?;
    if obj.len() != 3
        || !obj.contains_key("status")
        || !obj.contains_key("context")
        || !obj.contains_key("step")
    {
        return Err("guide_state");
    }
    let status = obj.get("status").and_then(Value::as_str).ok_or("guide_state")?;
    if !USAGE_GUIDE_STATUSES.contains(&status) {
        return Err("guide_state");
    }
    let context = obj.get("context").and_then(Value::as_str).ok_or("guide_state")?;
    if !USAGE_GUIDE_CONTEXTS.contains(&context) {
        return Err("guide_state");
    }
    let step_val = obj.get("step").ok_or("guide_state")?;
    let step_i64 = step_val.as_i64().ok_or("guide_state")?;
    if !(0..=30).contains(&step_i64) {
        return Err("guide_state");
    }
    Ok(UsageGuideUpdate {
        status: status.to_string(),
        context: context.to_string(),
        step: step_i64 as i32,
    })
}

pub async fn usage_guide_state(pool: &PgPool, user_id: i64) -> Result<UsageGuideState, GuideError> {
    let row = sqlx::query_as::<_, UsageGuideRow>(
        "SELECT g.status, g.context, g.step, u.created_at >= v.activated_at AS eligible \
           FROM public.users u CROSS JOIN community.usage_guide_versions v \
           LEFT JOIN community.usage_guides g ON g.user_id = u.id AND g.version = v.version \
          WHERE u.id = $1 AND v.version = $2",
    )
    .bind(user_id)
    .bind(USAGE_GUIDE_VERSION)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Err(GuideError::NotReady("Usage guide version missing"));
    };
    let offer = r.status.is_none() && r.eligible == Some(true);
    Ok(UsageGuideState {
        version: USAGE_GUIDE_VERSION,
        status: r.status.unwrap_or_else(|| "new".to_string()),
        context: r.context.unwrap_or_else(|| "overview".to_string()),
        step: i32::from(r.step.unwrap_or(0)),
        offer,
    })
}

pub async fn usage_guide_save(
    pool: &PgPool,
    user_id: i64,
    body: &Value,
) -> Result<UsageGuideState, GuideError> {
    let b = validate_usage_guide(body).map_err(GuideError::BadRequest)?;
    sqlx::query(
        "INSERT INTO community.usage_guides(user_id, version, status, context, step) \
         VALUES($1, $2, $3, $4, $5) \
         ON CONFLICT(user_id, version) DO UPDATE SET status = EXCLUDED.status, \
             context = EXCLUDED.context, step = EXCLUDED.step, updated_at = now()",
    )
    .bind(user_id)
    .bind(USAGE_GUIDE_VERSION)
    .bind(&b.status)
    .bind(&b.context)
    .bind(b.step as i16)
    .execute(pool)
    .await?;
    usage_guide_state(pool, user_id).await
}

// ─── GuideJourney (GuideJourney.php) ─────────────────────────────────────────

pub const GUIDE_JOURNEYS: [(&str, i16); 6] = [
    ("task-add", 1),
    ("file-share", 1),
    ("minutes-write", 2),
    ("notice-post", 3),
    ("message-send", 1),
    ("invite-colleague", 1),
];

pub const GUIDE_JOURNEY_STATUSES: [&str; 4] = ["active", "paused", "completed", "dismissed"];
pub const GUIDE_STEP_MAX: i16 = 30;
pub const MSG_NO_RESULT: &str = "아직 결과가 없어요 — 위 단계를 하고 다시 보기를 눌러 주세요";
pub const MSG_BUSY: &str = "다른 창에서 안내를 시작했어요. 다시 열어 주세요.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideJourneyInput {
    pub journey: String,
    pub status: String,
    pub page: i16,
    pub step: i16,
    pub restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideFact {
    pub ok: bool,
    pub r#ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveJourney {
    pub journey: String,
    pub status: String,
    pub page: i16,
    pub step: i16,
    pub started_at: String,
    pub fact: GuideFact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PausedJourney {
    pub journey: String,
    pub page: i16,
    pub step: i16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedJourney {
    pub journey: String,
    pub completed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideJourneysGroup {
    pub active: Option<ActiveJourney>,
    pub paused: Vec<PausedJourney>,
    pub completed: Vec<CompletedJourney>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuideJourneyState {
    pub journeys: GuideJourneysGroup,
    pub rows: usize,
}

#[derive(Debug, sqlx::FromRow)]
struct GuideJourneyDbRow {
    journey: String,
    status: String,
    page: i16,
    step: i16,
    started_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, sqlx::FromRow)]
struct GuideJourneyLockRow {
    journey: String,
    status: String,
    started_at: DateTime<Utc>,
}

fn journey_page_count(journey: &str) -> Option<i16> {
    GUIDE_JOURNEYS
        .iter()
        .find(|&&(j, _)| j == journey)
        .map(|&(_, pages)| pages)
}

pub async fn guide_journey_ready(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT to_regclass('community.guide_journeys') IS NOT NULL",
    )
    .fetch_one(pool)
    .await
}

/// Evaluates which task guide journeys the user may start using `moa_core::authz` helpers only.
/// Matches `GuideJourney::allowed()`.
pub fn guide_journey_allowed(
    role: &str,
    acting: bool,
    perms: &[PermissionSpec],
) -> HashMap<String, bool> {
    let write = can_community_write(role);
    let mut map = HashMap::with_capacity(6);
    map.insert("task-add".to_string(), write);
    map.insert(
        "file-share".to_string(),
        !uploadable_levels(perms).is_empty(),
    );
    map.insert("minutes-write".to_string(), write);
    map.insert("notice-post".to_string(), write && can_admin(role));
    map.insert("message-send".to_string(), write && !acting);
    map.insert("invite-colleague".to_string(), can_manage_users(role));
    map
}

pub fn validate_guide_journey(body: &Value) -> Result<GuideJourneyInput, &'static str> {
    let obj = body.as_object().ok_or("guide_journey_keys")?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "journey" | "status" | "page" | "step" | "restart"
        ) {
            return Err("guide_journey_keys");
        }
    }
    for req in ["journey", "status", "page", "step"] {
        if !obj.contains_key(req) {
            return Err("guide_journey_keys");
        }
    }

    let journey = obj
        .get("journey")
        .and_then(Value::as_str)
        .ok_or("guide_journey_id")?;
    let max_pages = journey_page_count(journey).ok_or("guide_journey_id")?;

    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .ok_or("guide_journey_status")?;
    if !GUIDE_JOURNEY_STATUSES.contains(&status) {
        return Err("guide_journey_status");
    }

    let page_i64 = obj
        .get("page")
        .and_then(Value::as_i64)
        .ok_or("guide_journey_page")?;
    if page_i64 < 0 || page_i64 >= i64::from(max_pages) {
        return Err("guide_journey_page");
    }

    let step_i64 = obj
        .get("step")
        .and_then(Value::as_i64)
        .ok_or("guide_journey_step")?;
    if step_i64 < 0 || step_i64 > i64::from(GUIDE_STEP_MAX) {
        return Err("guide_journey_step");
    }

    let restart = match obj.get("restart") {
        None => false,
        Some(v) => v.as_bool().ok_or("guide_journey_restart")?,
    };

    Ok(GuideJourneyInput {
        journey: journey.to_string(),
        status: status.to_string(),
        page: page_i64 as i16,
        step: step_i64 as i16,
        restart,
    })
}

pub async fn guide_journey_resume(
    pool: &PgPool,
    user_id: i64,
    role: &str,
    acting: bool,
    perms: &[PermissionSpec],
) -> Result<Option<String>, sqlx::Error> {
    let journey: Option<String> = sqlx::query_scalar(
        "SELECT journey \
           FROM community.guide_journeys \
          WHERE user_id = $1 AND status IN ('active', 'paused') \
          ORDER BY (status = 'active') DESC, updated_at DESC \
          LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let Some(j) = journey else {
        return Ok(None);
    };
    if journey_page_count(&j).is_none() {
        return Ok(None);
    }
    let allowed = guide_journey_allowed(role, acting, perms);
    Ok(if allowed.get(&j) == Some(&true) {
        Some(j)
    } else {
        None
    })
}

pub async fn guide_journey_fact(
    pool: &PgPool,
    user_id: i64,
    journey: &str,
    since: DateTime<Utc>,
) -> Result<GuideFact, sqlx::Error> {
    match journey {
        "task-add" => {
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS ( \
                    SELECT 1 FROM community.pages \
                     WHERE author_id = $1 AND status IS NOT NULL AND deleted_at IS NULL \
                       AND created_at >= $2)",
            )
            .bind(user_id)
            .bind(since)
            .fetch_one(pool)
            .await?;
            Ok(GuideFact { ok, r#ref: None })
        }
        "file-share" => {
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS ( \
                    SELECT 1 FROM public.files \
                     WHERE uploaded_by = $1 AND deleted_at IS NULL \
                       AND created_at >= $2)",
            )
            .bind(user_id)
            .bind(since)
            .fetch_one(pool)
            .await?;
            Ok(GuideFact { ok, r#ref: None })
        }
        "minutes-write" => {
            let public_id: Option<uuid::Uuid> = sqlx::query_scalar(
                "SELECT p.public_id \
                   FROM community.pages p \
                   JOIN community.spaces s ON s.id = p.space_id \
                  WHERE p.author_id = $1 AND p.status IS NULL AND p.database_id IS NULL \
                    AND NOT EXISTS (SELECT 1 FROM community.databases d WHERE d.page_id = p.id) \
                    AND s.kind <> 'board' AND p.deleted_at IS NULL \
                    AND p.created_at >= $2 \
                  ORDER BY p.created_at DESC, p.id DESC \
                  LIMIT 1",
            )
            .bind(user_id)
            .bind(since)
            .fetch_optional(pool)
            .await?;
            Ok(GuideFact {
                ok: public_id.is_some(),
                r#ref: public_id.map(|u| u.to_string()),
            })
        }
        "notice-post" => {
            let public_id: Option<uuid::Uuid> = sqlx::query_scalar(
                "SELECT p.public_id \
                   FROM community.pages p \
                   JOIN community.spaces s ON s.id = p.space_id \
                  WHERE p.author_id = $1 AND s.kind = 'board' AND s.area = 'work' AND p.deleted_at IS NULL \
                    AND p.created_at >= $2 \
                  ORDER BY p.created_at DESC, p.id DESC \
                  LIMIT 1",
            )
            .bind(user_id)
            .bind(since)
            .fetch_optional(pool)
            .await?;
            Ok(GuideFact {
                ok: public_id.is_some(),
                r#ref: public_id.map(|u| u.to_string()),
            })
        }
        "message-send" => {
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS ( \
                    SELECT 1 FROM public.member_messages \
                     WHERE sender_id = $1 AND sent_at >= $2)",
            )
            .bind(user_id)
            .bind(since)
            .fetch_one(pool)
            .await?;
            Ok(GuideFact { ok, r#ref: None })
        }
        "invite-colleague" => {
            let ok = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS ( \
                    SELECT 1 FROM public.member_invites \
                     WHERE created_by = $1 AND created_at >= $2)",
            )
            .bind(user_id)
            .bind(since)
            .fetch_one(pool)
            .await?;
            Ok(GuideFact { ok, r#ref: None })
        }
        _ => Ok(GuideFact {
            ok: false,
            r#ref: None,
        }),
    }
}

pub async fn guide_journey_state(
    pool: &PgPool,
    user_id: i64,
) -> Result<GuideJourneyState, sqlx::Error> {
    let rows = sqlx::query_as::<_, GuideJourneyDbRow>(
        "SELECT journey, status, page, step, started_at, completed_at \
           FROM community.guide_journeys \
          WHERE user_id = $1 \
          ORDER BY coalesce(completed_at, updated_at) DESC, journey",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    let row_count = rows.len();
    let mut active_meta: Option<(String, i16, i16, DateTime<Utc>)> = None;
    let mut paused = Vec::new();
    let mut completed = Vec::new();

    for r in rows {
        if journey_page_count(&r.journey).is_none() {
            continue;
        }
        match r.status.as_str() {
            "active" => {
                active_meta = Some((r.journey, r.page, r.step, r.started_at));
            }
            "paused" => {
                paused.push(PausedJourney {
                    journey: r.journey,
                    page: r.page,
                    step: r.step,
                });
            }
            "completed" => {
                if let Some(comp) = r.completed_at {
                    completed.push(CompletedJourney {
                        journey: r.journey,
                        completed_at: comp.to_rfc3339_opts(SecondsFormat::Micros, true),
                    });
                }
            }
            _ => {}
        }
    }

    let active = if let Some((journey, page, step, started_at)) = active_meta {
        let fact = guide_journey_fact(pool, user_id, &journey, started_at).await?;
        Some(ActiveJourney {
            journey,
            status: "active".to_string(),
            page,
            step,
            started_at: started_at.to_rfc3339_opts(SecondsFormat::Micros, true),
            fact,
        })
    } else {
        None
    };

    Ok(GuideJourneyState {
        journeys: GuideJourneysGroup {
            active,
            paused,
            completed,
        },
        rows: row_count,
    })
}

pub async fn guide_journey_save(
    pool: &PgPool,
    user_id: i64,
    role: &str,
    acting: bool,
    perms: &[PermissionSpec],
    body: &Value,
) -> Result<GuideJourneyState, GuideError> {
    let b = validate_guide_journey(body).map_err(GuideError::BadRequest)?;
    let allowed = guide_journey_allowed(role, acting, perms);
    if allowed.get(&b.journey) != Some(&true) {
        return Err(GuideError::Refused {
            status: 403,
            message: "권한이 없습니다",
        });
    }

    for attempt in 0..2 {
        let mut tx = pool.begin().await?;
        match apply_guide_journey(pool, &mut tx, user_id, &b).await {
            Ok(()) => {
                tx.commit().await?;
                break;
            }
            Err(GuideError::Db(err)) if is_unique_violation(&err) => {
                let _ = tx.rollback().await;
                if attempt == 0 {
                    continue;
                }
                return Err(GuideError::Refused {
                    status: 409,
                    message: MSG_BUSY,
                });
            }
            Err(e) => {
                let _ = tx.rollback().await;
                return Err(e);
            }
        }
    }

    Ok(guide_journey_state(pool, user_id).await?)
}

async fn apply_guide_journey(
    pool: &PgPool,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: i64,
    b: &GuideJourneyInput,
) -> Result<(), GuideError> {
    let rows = sqlx::query_as::<_, GuideJourneyLockRow>(
        "SELECT journey, status, started_at \
           FROM community.guide_journeys \
          WHERE user_id = $1 \
            FOR UPDATE",
    )
    .bind(user_id)
    .fetch_all(&mut **tx)
    .await?;

    let existing = rows.into_iter().find(|r| r.journey == b.journey);
    let now_status = existing.as_ref().map(|r| r.status.as_str());

    if b.status == "active" {
        sqlx::query(
            "UPDATE community.guide_journeys \
                SET status = 'paused', updated_at = now() \
              WHERE user_id = $1 AND status = 'active' AND journey <> $2",
        )
        .bind(user_id)
        .bind(&b.journey)
        .execute(&mut **tx)
        .await?;

        match now_status {
            None => {
                sqlx::query(
                    "INSERT INTO community.guide_journeys (user_id, journey, status, page, step) \
                     VALUES ($1, $2, 'active', $3, $4)",
                )
                .bind(user_id)
                .bind(&b.journey)
                .bind(b.page)
                .bind(b.step)
                .execute(&mut **tx)
                .await?;
            }
            Some("active" | "paused") => {
                if b.restart {
                    sqlx::query(
                        "UPDATE community.guide_journeys \
                            SET status = 'active', page = 0, step = 0, started_at = now(), updated_at = now(), completed_at = NULL \
                          WHERE user_id = $1 AND journey = $2",
                    )
                    .bind(user_id)
                    .bind(&b.journey)
                    .execute(&mut **tx)
                    .await?;
                } else {
                    sqlx::query(
                        "UPDATE community.guide_journeys \
                            SET status = 'active', page = $3, step = $4, updated_at = now() \
                          WHERE user_id = $1 AND journey = $2",
                    )
                    .bind(user_id)
                    .bind(&b.journey)
                    .bind(b.page)
                    .bind(b.step)
                    .execute(&mut **tx)
                    .await?;
                }
            }
            Some(_) => {
                let page = if b.restart { 0 } else { b.page };
                let step = if b.restart { 0 } else { b.step };
                sqlx::query(
                    "UPDATE community.guide_journeys \
                        SET status = 'active', page = $3, step = $4, started_at = now(), updated_at = now(), completed_at = NULL \
                      WHERE user_id = $1 AND journey = $2",
                )
                .bind(user_id)
                .bind(&b.journey)
                .bind(page)
                .bind(step)
                .execute(&mut **tx)
                .await?;
            }
        }
        return Ok(());
    }

    if !matches!(now_status, Some("active" | "paused")) {
        return Err(GuideError::BadRequest("guide_journey_state"));
    }

    if b.status == "completed" {
        let started_at = existing
            .as_ref()
            .map(|r| r.started_at)
            .ok_or(GuideError::BadRequest("guide_journey_state"))?;
        let fact = guide_journey_fact(pool, user_id, &b.journey, started_at).await?;
        if !fact.ok {
            return Err(GuideError::Refused {
                status: 400,
                message: MSG_NO_RESULT,
            });
        }
        sqlx::query(
            "UPDATE community.guide_journeys \
                SET status = 'completed', page = $3, step = $4, completed_at = now(), updated_at = now() \
              WHERE user_id = $1 AND journey = $2",
        )
        .bind(user_id)
        .bind(&b.journey)
        .bind(b.page)
        .bind(b.step)
        .execute(&mut **tx)
        .await?;
        return Ok(());
    }

    sqlx::query(
        "UPDATE community.guide_journeys \
            SET status = $3, page = $4, step = $5, updated_at = now() \
          WHERE user_id = $1 AND journey = $2",
    )
    .bind(user_id)
    .bind(&b.journey)
    .bind(&b.status)
    .bind(b.page)
    .bind(b.step)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn briefing_text_covers_known_and_default_kinds() {
        let bt = DefaultBriefingText;
        assert_eq!(bt.summary("overdue"), "기한이 지난 업무입니다.");
        assert_eq!(
            bt.summary("expiring_share"),
            "24시간 안에 공유 링크가 만료됩니다."
        );
        assert_eq!(bt.summary("unknown_kind"), "확인할 업무입니다.");
    }

    #[test]
    fn usage_guide_validation_enforces_exact_keys_and_bounds() {
        let ok = validate_usage_guide(&json!({
            "status": "active",
            "context": "workspace",
            "step": 3
        }))
        .unwrap();
        assert_eq!(ok.step, 3);

        assert!(validate_usage_guide(&json!({
            "status": "new",
            "context": "workspace",
            "step": 0
        }))
        .is_err());
        assert!(validate_usage_guide(&json!({
            "status": "active",
            "context": "workspace",
            "step": 31
        }))
        .is_err());
        assert!(validate_usage_guide(&json!({
            "status": "active",
            "context": "workspace",
            "step": 1,
            "extra": true
        }))
        .is_err());
    }

    #[test]
    fn guide_journey_allowed_uses_authz_rules() {
        let perms = vec![PermissionSpec {
            access_level: "internal".to_string(),
            can_read: true,
            can_upload: true,
        }];
        let admin = guide_journey_allowed("Admin", false, &perms);
        assert_eq!(admin.get("notice-post"), Some(&true));
        assert_eq!(admin.get("invite-colleague"), Some(&true));
        assert_eq!(admin.get("message-send"), Some(&true));

        let admin_acting = guide_journey_allowed("Admin", true, &perms);
        assert_eq!(admin_acting.get("message-send"), Some(&false));

        let emp = guide_journey_allowed("Employee", false, &perms);
        assert_eq!(emp.get("task-add"), Some(&true));
        assert_eq!(emp.get("notice-post"), Some(&false));
        assert_eq!(emp.get("invite-colleague"), Some(&false));

        let guest = guide_journey_allowed("Guest", false, &[]);
        assert_eq!(guest.get("task-add"), Some(&false));
        assert_eq!(guest.get("file-share"), Some(&false));
    }

    #[test]
    fn guide_journey_validation_enforces_pages_steps_and_no_user_id() {
        let ok = validate_guide_journey(&json!({
            "journey": "notice-post",
            "status": "active",
            "page": 2,
            "step": 5,
            "restart": true
        }))
        .unwrap();
        assert!(ok.restart);
        assert_eq!(ok.page, 2);

        assert_eq!(
            validate_guide_journey(&json!({
                "journey": "task-add",
                "status": "active",
                "page": 1,
                "step": 0
            }))
            .unwrap_err(),
            "guide_journey_page"
        );
        assert_eq!(
            validate_guide_journey(&json!({
                "journey": "task-add",
                "status": "active",
                "page": 0,
                "step": 0,
                "user_id": 99
            }))
            .unwrap_err(),
            "guide_journey_keys"
        );
    }
}
