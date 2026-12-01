use std::fmt::Write as _;

use axum::extract::{Extension, Path as AxumPath, Query, State};
use axum::http::header::HeaderMap;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use moa_core::authz::{can_admin, can_community_write, PermissionSpec};
use moa_core::search_text::{index_text, like_pattern};
use moa_core::security::csrf_token;
use moa_core::RequestContext;
use moa_db::auth::SessionUser;
use moa_db::models::UserRow;
use moa_web::assets::{asset_url, load_apps};
use moa_web::html::escape_html;
use moa_web::shell::{
    render_changelog_dialog, render_design_dialog, render_help_dialog, render_icon_templates,
    render_moa_icon, render_moa_wordmark, render_shell_tools_for_app,
};

use crate::anon::community_anon_page_sql;
use crate::authz::{
    can_see_form_identity, decide_automation_manage, decide_automation_undo,
    decide_mention_target, decide_page_change, decide_page_manage, decide_page_read,
    decide_template_read, AutomationRuleRow, AutomationRunRow, MAX_DEPTH, MSG_FORBIDDEN,
    MSG_NOT_FOUND,
};
use crate::boards_handlers::{target_title_30, to_auth_page_row, to_auth_user};
use crate::context::{
    audit_community, bad_req, json_err, no_store_html, parse_design_prefs, parse_uuid_str,
    require_community, sidebar_collapsed, to_page_user, CommunityState,
};
use crate::doc;
use crate::portfolios_templates::{fetch_template_row, filter_template_props, DbTemplateRow};
use crate::shared_sql::{
    community_authz, community_my_personal_space, community_next_position, community_page_depth,
    community_page_row, community_page_row_by_id, community_page_row_nodoc,
    community_palette_css_version, community_rewrite_derived, community_search_pages_where,
    community_space_row, effective_share_viewer_id, load_user_permissions, push_share_rank_join,
    PageRow, SpaceRow,
};

const COMMUNITY_DOC_STAGE: i32 = 10;
const DB_MAX_ROWS: i64 = 5000;
const MAX_ENABLED_AUTOMATIONS: i64 = 20;
const MAX_RUN_CREATED_PAGES: usize = 50;
const UNDO_TTL_DAYS: i64 = 7;

pub const AUTOMATION_BATCH_WORK_LIMIT: usize = 200;
pub const AUTOMATION_BATCH_PAGE_LIMIT: usize = 500;
pub const AUTOMATION_TEXT_KEYS: [&str; 5] = [
    "recurring_created",
    "review_requested",
    "due_tomorrow",
    "automation_denied",
    "automation_disabled",
];

// ─── Timezone & Schedule Helpers (Automation.php) ────────────────────────────

fn seoul_tz() -> FixedOffset {
    FixedOffset::east_opt(9 * 3600).expect("UTC+9 is valid")
}

fn to_seoul(dt: DateTime<Utc>) -> DateTime<FixedOffset> {
    dt.with_timezone(&seoul_tz())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|d| d.pred_opt()).map_or(28, |d| d.day())
}

fn seoul_datetime(date: NaiveDate, h: u32, m: u32) -> Option<DateTime<FixedOffset>> {
    let time = NaiveTime::from_hms_opt(h, m, 0)?;
    let ndt = NaiveDateTime::new(date, time);
    seoul_tz().from_local_datetime(&ndt).single()
}

fn parse_schedule_time(s: &str) -> Option<(u32, u32)> {
    let bytes = s.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    let h: u32 = s[0..2].parse().ok()?;
    let m: u32 = s[3..5].parse().ok()?;
    if h <= 23 && m <= 50 && m % 10 == 0 {
        Some((h, m))
    } else {
        None
    }
}

/// Substitutes template date/title tokens and validates resulting page title (`Automation::title`).
pub fn automation_title(
    pattern: &str,
    source_title: &str,
    now: DateTime<FixedOffset>,
) -> Result<String, &'static str> {
    let now = now.with_timezone(&seoul_tz());
    let yyyy = format!("{:04}", now.year());
    let mm = format!("{:02}", now.month());
    let dd = format!("{:02}", now.day());
    let ym = format!("{yyyy}-{mm}");
    let week = format!("{:02}", now.iso_week().week());

    let replaced = pattern
        .replace("{제목}", source_title)
        .replace("{YYYY-MM}", &ym)
        .replace("{YYYY}", &yyyy)
        .replace("{MM}", &mm)
        .replace("{DD}", &dd)
        .replace("{주}", &week);
    let title = replaced.trim().to_string();
    let len = title.chars().count();
    if len < 1 || len > 200 || title.chars().any(char::is_control) {
        return Err("bad_title");
    }
    Ok(title)
}

/// Computes the latest elapsed schedule slot at or before `now` in Asia/Seoul (`Automation::latestSlot`).
pub fn automation_latest_slot(
    trigger: &Value,
    now: DateTime<FixedOffset>,
) -> Option<DateTime<FixedOffset>> {
    let now = now.with_timezone(&seoul_tz());
    let obj = trigger.as_object()?;
    let freq = obj.get("freq").and_then(Value::as_str)?;
    let (h, m) = parse_schedule_time(obj.get("time").and_then(Value::as_str)?)?;
    let slot = seoul_datetime(now.date_naive(), h, m)?;
    match freq {
        "daily" => {
            if slot > now {
                seoul_datetime(now.date_naive().pred_opt()?, h, m)
            } else {
                Some(slot)
            }
        }
        "weekly" => {
            let wd = obj.get("weekday").and_then(Value::as_i64)?;
            if !(1..=7).contains(&wd) {
                return None;
            }
            let now_wd = i64::from(now.weekday().number_from_monday());
            let days = (now_wd - wd + 7) % 7;
            let d = now.date_naive() - Duration::days(days);
            let s = seoul_datetime(d, h, m)?;
            if s > now {
                seoul_datetime(d - Duration::days(7), h, m)
            } else {
                Some(s)
            }
        }
        "monthly" => {
            let y = now.year();
            let mo = now.month();
            let day_val = obj.get("monthday")?;
            let is_last = day_val.as_str() == Some("last");
            let fixed_day = day_val.as_u64().and_then(|v| u32::try_from(v).ok());
            let day = if is_last {
                days_in_month(y, mo)
            } else {
                let d = fixed_day?;
                if !(1..=28).contains(&d) {
                    return None;
                }
                d
            };
            let s = seoul_datetime(NaiveDate::from_ymd_opt(y, mo, day)?, h, m)?;
            if s > now {
                let (py, pm) = if mo == 1 { (y - 1, 12) } else { (y, mo - 1) };
                let pday = if is_last {
                    days_in_month(py, pm)
                } else {
                    day
                };
                seoul_datetime(NaiveDate::from_ymd_opt(py, pm, pday)?, h, m)
            } else {
                Some(s)
            }
        }
        _ => None,
    }
}

/// Computes the next upcoming schedule slot strictly after `latest_slot` (`Automation::nextSlot`).
pub fn automation_next_slot(
    trigger: &Value,
    now: DateTime<FixedOffset>,
) -> Option<DateTime<FixedOffset>> {
    let last = automation_latest_slot(trigger, now)?;
    let obj = trigger.as_object()?;
    let freq = obj.get("freq").and_then(Value::as_str)?;
    match freq {
        "daily" => seoul_datetime(last.date_naive().succ_opt()?, last.hour(), last.minute()),
        "weekly" => seoul_datetime(last.date_naive() + Duration::days(7), last.hour(), last.minute()),
        "monthly" => {
            let (ny, nm) = if last.month() == 12 {
                (last.year() + 1, 1)
            } else {
                (last.year(), last.month() + 1)
            };
            let day_val = obj.get("monthday")?;
            let nday = if day_val.as_str() == Some("last") {
                days_in_month(ny, nm)
            } else {
                u32::try_from(day_val.as_u64()?).ok()?
            };
            seoul_datetime(
                NaiveDate::from_ymd_opt(ny, nm, nday)?,
                last.hour(),
                last.minute(),
            )
        }
        _ => None,
    }
}

// ─── Pure Allowlist Rule Validation (Automation::validate) ───────────────────

fn check_allowed_keys(obj: &Map<String, Value>, allowed: &[&str]) -> bool {
    obj.keys().all(|k| allowed.contains(&k.as_str()))
}

fn is_uuid_val(v: &Value) -> bool {
    v.as_str().and_then(parse_uuid_str).is_some()
}

/// Pure allowlist validation for an automation rule matching `Automation::validate` 1:1.
pub fn validate_automation_rule(rule: &Value) -> Result<(), &'static str> {
    let Some(obj) = rule.as_object() else {
        return Err("unknown_key");
    };
    if !check_allowed_keys(
        obj,
        &[
            "kind",
            "name",
            "scope_page_id",
            "scope_space_id",
            "trigger",
            "actions",
            "press_scope",
        ],
    ) {
        return Err("unknown_key");
    }

    let kind = obj.get("kind").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "recurring" | "on_status" | "due_reminder" | "button") {
        return Err("bad_kind");
    }

    let Some(name) = obj.get("name").and_then(Value::as_str) else {
        return Err("bad_name");
    };
    if name.trim().chars().count() < 1
        || name.chars().count() > 100
        || name.chars().any(char::is_control)
    {
        return Err("bad_name");
    }

    let scope_page_id = obj.get("scope_page_id").filter(|v| !v.is_null());
    if let Some(sp) = scope_page_id {
        if !is_uuid_val(sp) {
            return Err("bad_scope");
        }
    }
    let scope_space_id = obj.get("scope_space_id").filter(|v| !v.is_null());
    if let Some(ss) = scope_space_id {
        if ss.as_i64().is_none_or(|n| n < 1) {
            return Err("bad_scope");
        }
    }
    if scope_page_id.is_some() && scope_space_id.is_some() {
        return Err("bad_scope");
    }

    let Some(trigger) = obj.get("trigger").and_then(Value::as_object) else {
        return Err("bad_trigger");
    };
    if kind == "recurring" {
        if !check_allowed_keys(trigger, &["type", "freq", "weekday", "monthday", "time"]) {
            return Err("unknown_key");
        }
        let t_type = trigger.get("type").and_then(Value::as_str).unwrap_or("");
        let freq = trigger.get("freq").and_then(Value::as_str).unwrap_or("");
        let time_ok = trigger
            .get("time")
            .and_then(Value::as_str)
            .and_then(parse_schedule_time)
            .is_some();
        if t_type != "schedule" || !matches!(freq, "daily" | "weekly" | "monthly") || !time_ok {
            return Err("bad_schedule");
        }
        if freq == "weekly"
            && !trigger
                .get("weekday")
                .and_then(Value::as_i64)
                .is_some_and(|w| (1..=7).contains(&w))
        {
            return Err("bad_weekday");
        }
        if freq == "monthly" {
            let md_ok = match trigger.get("monthday") {
                Some(Value::String(s)) => s == "last",
                Some(Value::Number(n)) => n.as_i64().is_some_and(|d| (1..=28).contains(&d)),
                _ => false,
            };
            if !md_ok {
                return Err("bad_monthday");
            }
        }
        if (freq != "weekly" && trigger.contains_key("weekday"))
            || (freq != "monthly" && trigger.contains_key("monthday"))
        {
            return Err("bad_schedule");
        }
    } else {
        let allowed = if kind == "on_status" {
            ["type", "to"].as_slice()
        } else {
            ["type"].as_slice()
        };
        if !check_allowed_keys(trigger, allowed) {
            return Err("unknown_key");
        }
        if trigger.get("type").and_then(Value::as_str) != Some(kind) {
            return Err("bad_trigger");
        }
        if kind == "on_status" && trigger.get("to").and_then(Value::as_str) != Some("review") {
            return Err("bad_trigger");
        }
    }

    let Some(actions) = obj.get("actions").and_then(Value::as_array) else {
        return Err("bad_actions");
    };
    if actions.is_empty() || actions.len() > 5 {
        return Err("bad_actions");
    }

    for action in actions {
        let Some(a) = action.as_object() else {
            return Err("bad_action");
        };
        match a.get("type").and_then(Value::as_str) {
            Some("create_page") => {
                if !check_allowed_keys(
                    a,
                    &[
                        "type",
                        "source",
                        "parent",
                        "title_pattern",
                        "status",
                        "due_in_days",
                    ],
                ) {
                    return Err("unknown_key");
                }
                let Some(source) = a.get("source").and_then(Value::as_object) else {
                    return Err("bad_source");
                };
                if source.len() != 1 {
                    return Err("bad_source");
                }
                let Some((skey, sval)) = source.iter().next() else {
                    return Err("bad_source");
                };
                if !matches!(skey.as_str(), "page" | "template") || !is_uuid_val(sval) {
                    return Err("bad_source");
                }
                let Some(parent) = a.get("parent") else {
                    return Err("bad_parent");
                };
                if !parent.is_null() && !is_uuid_val(parent) {
                    return Err("bad_parent");
                }
                let Some(tp) = a.get("title_pattern").and_then(Value::as_str) else {
                    return Err("bad_title");
                };
                let tp_len = tp.chars().count();
                if tp_len < 1 || tp_len > 200 || tp.chars().any(char::is_control) {
                    return Err("bad_title");
                }
                if let Some(st) = a.get("status").filter(|v| !v.is_null()) {
                    if !st
                        .as_str()
                        .is_some_and(|s| matches!(s, "todo" | "doing" | "review" | "done" | "hold"))
                    {
                        return Err("bad_status");
                    }
                }
                if let Some(due_v) = a.get("due_in_days") {
                    if !due_v.as_i64().is_some_and(|d| (0..=365).contains(&d)) {
                        return Err("bad_due");
                    }
                }
            }
            Some("notify") => {
                if !check_allowed_keys(a, &["type", "to", "text_key"]) {
                    return Err("unknown_key");
                }
                if a.get("to").and_then(Value::as_str) != Some("owner")
                    || !a
                        .get("text_key")
                        .and_then(Value::as_str)
                        .is_some_and(|k| AUTOMATION_TEXT_KEYS.contains(&k))
                {
                    return Err("bad_notify");
                }
            }
            _ => return Err("bad_action"),
        }
    }

    if matches!(kind, "on_status" | "due_reminder") {
        let want_key = if kind == "on_status" {
            "review_requested"
        } else {
            "due_tomorrow"
        };
        for action in actions {
            let a = action.as_object().ok_or("fixed_rule")?;
            if a.get("type").and_then(Value::as_str) != Some("notify")
                || a.get("to").and_then(Value::as_str) != Some("owner")
                || a.get("text_key").and_then(Value::as_str) != Some(want_key)
            {
                return Err("fixed_rule");
            }
        }
    }

    if kind == "button" {
        let ps_ok = obj
            .get("press_scope")
            .and_then(Value::as_str)
            .is_some_and(|p| matches!(p, "owner" | "editors"));
        if !ps_ok || scope_page_id.is_none() {
            return Err("bad_press_scope");
        }
    } else if obj.get("press_scope").is_some_and(|v| !v.is_null()) {
        return Err("bad_press_scope");
    }

    if matches!(kind, "on_status" | "due_reminder")
        && scope_page_id.is_none()
        && scope_space_id.is_none()
    {
        return Err("bad_scope");
    }

    Ok(())
}

// ─── DB Row & Output Formatting ──────────────────────────────────────────────

#[derive(Debug, Clone, FromRow)]
pub struct DbAutomationRow {
    pub id: i64,
    pub public_id: Uuid,
    pub owner_user_id: i64,
    pub kind: String,
    pub name: String,
    pub scope_page_id: Option<i64>,
    pub scope_space_id: Option<i64>,
    pub trigger: Value,
    pub actions: Value,
    pub press_scope: Option<String>,
    pub is_enabled: bool,
    pub last_dry_run_at: Option<DateTime<Utc>>,
    pub denied_streak: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub scope_page_uuid: Option<Uuid>,
    pub last_status: Option<String>,
    pub last_started_at: Option<DateTime<Utc>>,
    pub last_undone_at: Option<DateTime<Utc>>,
    pub last_slot: Option<DateTime<Utc>>,
}

impl DbAutomationRow {
    fn to_auth(&self) -> AutomationRuleRow {
        AutomationRuleRow {
            id: self.id,
            owner_user_id: self.owner_user_id,
            deleted_at: self.deleted_at,
        }
    }

    fn rule_json(&self) -> Value {
        json!({
            "kind": self.kind,
            "name": self.name,
            "scope_page_id": self.scope_page_uuid,
            "scope_space_id": self.scope_space_id,
            "trigger": self.trigger,
            "actions": self.actions,
            "press_scope": self.press_scope,
        })
    }

    fn out_json(&self) -> Value {
        let now = to_seoul(Utc::now());
        let next_run_at: Option<String> = if self.is_enabled && self.kind == "recurring" {
            automation_latest_slot(&self.trigger, now).and_then(|candidate| {
                let created_seoul = to_seoul(self.created_at);
                let pending = candidate >= created_seoul
                    && self
                        .last_slot
                        .map_or(true, |ls| candidate > to_seoul(ls));
                let chosen = if pending {
                    Some(candidate)
                } else {
                    automation_next_slot(&self.trigger, now)
                };
                chosen.map(|dt| dt.to_rfc3339())
            })
        } else if self.is_enabled && self.kind == "due_reminder" {
            seoul_datetime(now.date_naive(), 9, 0).map(|candidate| {
                if candidate > now {
                    candidate.to_rfc3339()
                } else {
                    seoul_datetime(
                        now.date_naive().succ_opt().unwrap_or(now.date_naive()),
                        9,
                        0,
                    )
                    .unwrap_or(candidate)
                    .to_rfc3339()
                }
            })
        } else {
            None
        };

        let last_result = match (&self.last_status, self.last_started_at) {
            (Some(st), Some(sa)) => json!({
                "status": st,
                "started_at": sa,
                "undone_at": self.last_undone_at,
            }),
            _ => Value::Null,
        };

        json!({
            "id": self.public_id,
            "kind": self.kind,
            "name": self.name,
            "scope_page_id": self.scope_page_uuid,
            "scope_space_id": self.scope_space_id,
            "trigger": self.trigger,
            "actions": self.actions,
            "press_scope": self.press_scope,
            "is_enabled": self.is_enabled,
            "last_dry_run_at": self.last_dry_run_at,
            "updated_at": self.updated_at,
            "denied_streak": self.denied_streak,
            "next_run_at": next_run_at,
            "last_result": last_result,
        })
    }
}

const AUTOMATION_SELECT_SQL: &str = "\
SELECT a.id, a.public_id, a.owner_user_id, a.kind, a.name, \
       a.scope_page_id, a.scope_space_id, a.trigger, a.actions, a.press_scope, \
       a.is_enabled, a.last_dry_run_at, a.denied_streak, a.created_at, a.updated_at, a.deleted_at, \
       p.public_id AS scope_page_uuid, \
       latest.status AS last_status, latest.started_at AS last_started_at, \
       latest.undone_at AS last_undone_at, latest.slot AS last_slot \
  FROM community.automations a \
  LEFT JOIN community.pages p ON p.id = a.scope_page_id \
  LEFT JOIN LATERAL ( \
      SELECT status, started_at, undone_at, slot \
        FROM community.automation_runs \
       WHERE automation_id = a.id AND NOT dry_run \
       ORDER BY id DESC LIMIT 1 \
  ) latest ON true";

async fn fetch_automation_row<'e, E>(
    ex: E,
    public_id: Uuid,
) -> Result<Option<DbAutomationRow>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    let sql = format!("{AUTOMATION_SELECT_SQL} WHERE a.public_id = $1");
    sqlx::query_as::<_, DbAutomationRow>(&sql)
        .bind(public_id)
        .fetch_optional(ex)
        .await
}

async fn fetch_owned_automation(
    pool: &PgPool,
    public_id: Uuid,
    user: &UserRow,
) -> Result<DbAutomationRow, Response> {
    let row = match fetch_automation_row(pool, public_id).await {
        Ok(Some(r)) => r,
        Ok(None) => return Err(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND)),
        Err(_) => return Err(json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류")),
    };
    let auth_user = to_auth_user(user);
    if !decide_automation_manage(&auth_user, &row.to_auth()).0 {
        return Err(json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND));
    }
    Ok(row)
}

async fn subtree_live_ids<'e, E>(ex: E, page_id: i64) -> Result<Vec<i64>, sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    sqlx::query_scalar(
        "WITH RECURSIVE down AS ( \
             SELECT p.id, 0 AS lvl FROM community.pages p \
              WHERE p.id = $1 AND p.deleted_at IS NULL \
             UNION ALL \
             SELECT c.id, d.lvl + 1 FROM community.pages c \
               JOIN down d ON c.parent_page_id = d.id \
              WHERE c.deleted_at IS NULL AND d.lvl < 16 \
         ) \
         SELECT id FROM down ORDER BY lvl, id LIMIT 5000",
    )
    .bind(page_id)
    .fetch_all(ex)
    .await
}

// ─── Planning & Execution Engine ─────────────────────────────────────────────

#[derive(Debug)]
struct PageCreatePlan {
    title: String,
    parent_title: Option<String>,
    parent: Option<PageRow>,
    space: SpaceRow,
    doc: Value,
    status: Option<String>,
    database_id: Option<i64>,
    properties: Option<Map<String, Value>>,
    icon: Option<String>,
    due: Option<NaiveDate>,
}

async fn plan_create_page(
    pool: &PgPool,
    action: &Map<String, Value>,
    user: &UserRow,
    perms: &[PermissionSpec],
    now: DateTime<FixedOffset>,
) -> Result<PageCreatePlan, &'static str> {
    let auth_user = to_auth_user(user);
    let source_obj = action
        .get("source")
        .and_then(Value::as_object)
        .ok_or("source_denied")?;
    let is_template = source_obj.contains_key("template");

    let (source_title, source_doc, source_icon, template_meta): (
        String,
        Value,
        Option<String>,
        Option<(DbTemplateRow, Option<PageRow>)>,
    ) = if is_template {
        let tpl_uuid = source_obj
            .get("template")
            .and_then(Value::as_str)
            .and_then(parse_uuid_str)
            .ok_or("source_denied")?;
        let tpl = fetch_template_row(pool, tpl_uuid)
            .await
            .map_err(|_| "source_denied")?
            .ok_or("source_denied")?;
        let tpl_db = if tpl.scope == "database" {
            match tpl.db_page_public_id {
                Some(u) => community_page_row_nodoc(pool, u, user)
                    .await
                    .map_err(|_| "source_denied")?,
                None => None,
            }
        } else {
            None
        };
        let auth_tpl_db = tpl_db.as_ref().map(to_auth_page_row);
        if !decide_template_read(&auth_user, &tpl.to_auth(), auth_tpl_db.as_ref(), perms).0 {
            return Err("source_denied");
        }
        (
            tpl.title.clone(),
            tpl.doc.clone(),
            tpl.icon.clone(),
            Some((tpl, tpl_db)),
        )
    } else {
        let page_uuid = source_obj
            .get("page")
            .and_then(Value::as_str)
            .and_then(parse_uuid_str)
            .ok_or("source_denied")?;
        let src_page = community_page_row(pool, page_uuid, user)
            .await
            .map_err(|_| "source_denied")?
            .ok_or("source_denied")?;
        let auth_src = to_auth_page_row(&src_page);
        if !decide_mention_target(Some(&auth_user), &auth_src, perms).0
            || src_page.page_kind != "procedure"
        {
            return Err("source_denied");
        }
        let sdoc = src_page.doc.clone().unwrap_or_else(doc::empty_doc);
        (src_page.title.clone(), sdoc, src_page.icon.clone(), None)
    };

    let mut parent_uuid = action
        .get("parent")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str);
    if let Some((ref tpl, ref tpl_db)) = template_meta {
        if tpl.scope == "database" {
            let db_p = tpl_db.as_ref().ok_or("template_db_mismatch")?;
            if let Some(pu) = parent_uuid {
                if pu != db_p.public_id {
                    return Err("template_db_mismatch");
                }
            }
            parent_uuid = Some(db_p.public_id);
        }
    }

    let parent: Option<PageRow> = match parent_uuid {
        None => None,
        Some(pu) => {
            let p = community_page_row_nodoc(pool, pu, user)
                .await
                .map_err(|_| "parent_denied")?
                .ok_or("parent_denied")?;
            if !decide_page_change(&auth_user, &to_auth_page_row(&p), perms).0 {
                return Err("parent_denied");
            }
            if p.space_kind == "board"
                || p.database_id.is_some()
                || community_page_depth(pool, Some(p.id))
                    .await
                    .map_err(|_| "parent_shape")?
                    >= MAX_DEPTH
            {
                return Err("parent_shape");
            }
            Some(p)
        }
    };

    if !is_template {
        let page_uuid = source_obj
            .get("page")
            .and_then(Value::as_str)
            .and_then(parse_uuid_str)
            .ok_or("source_denied")?;
        let src_page = community_page_row_nodoc(pool, page_uuid, user)
            .await
            .map_err(|_| "source_denied")?
            .ok_or("source_denied")?;
        let Some(ref par) = parent else {
            return Err("source_scope");
        };
        let live_ids = subtree_live_ids(pool, src_page.id)
            .await
            .map_err(|_| "source_scope")?;
        if !live_ids.contains(&par.id) {
            return Err("source_scope");
        }
    }

    let space = match &parent {
        None => community_my_personal_space(pool, user.id)
            .await
            .map_err(|_| "space_denied")?
            .ok_or("space_denied")?,
        Some(par) => community_space_row(pool, par.space_id)
            .await
            .map_err(|_| "space_denied")?
            .ok_or("space_denied")?,
    };
    if space.kind == "board" {
        return Err("space_denied");
    }

    if let Some((ref tpl, _)) = template_meta {
        if tpl.scope == "team" && space.kind == "team" && space.team_id != tpl.team_id {
            return Err("template_scope");
        }
    }

    let mut row_db_id: Option<i64> = None;
    let mut row_props: Option<Map<String, Value>> = None;
    if let Some(ref par) = parent {
        if let Some(db_self_id) = par.db_self_id {
            row_db_id = Some(db_self_id);
            let row_count: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM community.pages WHERE database_id = $1 AND deleted_at IS NULL",
            )
            .bind(db_self_id)
            .fetch_one(pool)
            .await
            .map_err(|_| "parent_denied")?;
            if row_count >= DB_MAX_ROWS {
                return Err("too_many_rows");
            }
            let props = if let Some((ref tpl, _)) = template_meta {
                if tpl.scope == "database" {
                    if let Some(ref schema) = par.db_self_schema {
                        filter_template_props(schema, Some(&tpl.properties))
                    } else {
                        Map::new()
                    }
                } else {
                    Map::new()
                }
            } else {
                Map::new()
            };
            row_props = Some(props);
        }
    }

    let (tpl_body, _) = doc::template_body(&source_doc);
    let fresh_doc = doc::fresh_ids(&tpl_body);
    if !doc::validate_doc(&fresh_doc, COMMUNITY_DOC_STAGE).ok {
        return Err("document_invalid");
    }

    let pattern = action
        .get("title_pattern")
        .and_then(Value::as_str)
        .unwrap_or("");
    let title = automation_title(pattern, &source_title, now)?;
    let due = action
        .get("due_in_days")
        .and_then(Value::as_i64)
        .map(|days| now.with_timezone(&seoul_tz()).date_naive() + Duration::days(days));
    let status = action
        .get("status")
        .and_then(Value::as_str)
        .map(str::to_string);

    let parent_title = parent.as_ref().map(|p| p.title.clone());
    let icon = if is_template { source_icon } else { None };

    Ok(PageCreatePlan {
        title,
        parent_title,
        parent,
        space,
        doc: fresh_doc,
        status,
        database_id: row_db_id,
        properties: row_props,
        icon,
        due,
    })
}

async fn validate_automation_scope(
    pool: &PgPool,
    rule: &Value,
    user: &UserRow,
    perms: &[PermissionSpec],
    validate_actions: bool,
) -> Result<(Option<i64>, Option<i64>), &'static str> {
    let auth_user = to_auth_user(user);
    let kind = rule.get("kind").and_then(Value::as_str).unwrap_or("");
    let mut page_id: Option<i64> = None;
    let mut space_id: Option<i64> = None;

    if let Some(sp_uuid) = rule
        .get("scope_page_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    {
        let page = community_page_row_nodoc(pool, sp_uuid, user)
            .await
            .map_err(|_| "scope_denied")?
            .ok_or("scope_denied")?;
        if !decide_page_change(&auth_user, &to_auth_page_row(&page), perms).0 {
            return Err("scope_denied");
        }
        if matches!(kind, "on_status" | "due_reminder") {
            let owns = (page.space_kind == "personal"
                && page.space_owner_user_id == Some(user.id))
                || (page.space_kind == "team" && page.space_team_id == user.team_id);
            if !owns {
                return Err("scope_owner_required");
            }
        }
        page_id = Some(page.id);
    }

    if let Some(sid) = rule.get("scope_space_id").and_then(Value::as_i64) {
        let space = community_space_row(pool, sid)
            .await
            .map_err(|_| "scope_denied")?
            .ok_or("scope_denied")?;
        let owns = (space.kind == "personal" && space.owner_user_id == Some(user.id))
            || (space.kind == "team" && space.team_id == user.team_id);
        if !owns {
            return Err("scope_denied");
        }
        space_id = Some(space.id);
    }

    if validate_actions {
        let now = to_seoul(Utc::now());
        if let Some(actions) = rule.get("actions").and_then(Value::as_array) {
            for action in actions {
                let Some(a) = action.as_object() else {
                    continue;
                };
                if a.get("type").and_then(Value::as_str) == Some("create_page") {
                    plan_create_page(pool, a, user, perms, now).await?;
                }
                if matches!(kind, "on_status" | "due_reminder") {
                    let want_key = if kind == "on_status" {
                        "review_requested"
                    } else {
                        "due_tomorrow"
                    };
                    if a.get("type").and_then(Value::as_str) != Some("notify")
                        || a.get("text_key").and_then(Value::as_str) != Some(want_key)
                    {
                        return Err("fixed_rule");
                    }
                }
            }
        }
    }

    Ok((page_id, space_id))
}

async fn create_automation_page_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    state: &CommunityState,
    ctx: &RequestContext,
    mut plan: PageCreatePlan,
    user: &UserRow,
    automation_id: Uuid,
    run_id: Uuid,
) -> Result<PageRow, &'static str> {
    let page_uuid = Uuid::new_v4();
    let extract = doc::extract(&plan.doc);

    if let Some(db_id) = plan.database_id {
        let current_schema: Value =
            sqlx::query_scalar("SELECT schema FROM community.databases WHERE id = $1 FOR UPDATE")
                .bind(db_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(|_| "parent_denied")?;
        if let Some(ref props) = plan.properties {
            let filtered = filter_template_props(&current_schema, Some(&Value::Object(props.clone())));
            plan.properties = Some(filtered);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*)::bigint FROM community.pages WHERE database_id = $1 AND deleted_at IS NULL",
        )
        .bind(db_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|_| "too_many_rows")?;
        if count >= DB_MAX_ROWS {
            return Err("too_many_rows");
        }
    }

    let visibility = if plan.space.kind == "personal" {
        if let Some(ref par) = plan.parent {
            community_authz::base_visibility(par)
                .unwrap_or("private")
                .to_string()
        } else {
            "private".to_string()
        }
    } else {
        "private".to_string()
    };

    let parent_id = plan.parent.as_ref().map(|p| p.id);
    let pos = community_next_position(&mut **tx, plan.space.id, parent_id)
        .await
        .map_err(|_| "parent_denied")?;
    let (search_input, _) = index_text(&[&plan.title, &extract.plain_text]);
    let props_bind: Option<Value> = plan.properties.map(Value::Object);

    let pid: i64 = sqlx::query_scalar(
        "INSERT INTO community.pages \
             (public_id, space_id, parent_page_id, position, title, visibility, doc, \
              plain_text, block_count, author_id, last_edited_by, status, due_date, \
              database_id, properties, icon, search_tsv) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10, $11, $12, $13, $14, $15, \
                 strip(to_tsvector('simple', $16))) \
         RETURNING id",
    )
    .bind(page_uuid)
    .bind(plan.space.id)
    .bind(parent_id)
    .bind(pos)
    .bind(&plan.title)
    .bind(&visibility)
    .bind(&plan.doc)
    .bind(&extract.plain_text)
    .bind(extract.blocks.len() as i32)
    .bind(user.id)
    .bind(&plan.status)
    .bind(plan.due)
    .bind(plan.database_id)
    .bind(&props_bind)
    .bind(&plan.icon)
    .bind(&search_input)
    .fetch_one(&mut **tx)
    .await
    .map_err(|_| "document_invalid")?;

    let block_rows: Vec<(Uuid, String, String)> = extract
        .blocks
        .iter()
        .filter_map(|b| {
            Uuid::parse_str(&b.block_id)
                .ok()
                .map(|id| (id, b.block_type.clone(), b.excerpt.clone()))
        })
        .collect();
    let link_rows: Vec<(Uuid, Uuid)> = extract
        .links
        .iter()
        .filter_map(|l| {
            match (
                Uuid::parse_str(&l.from_block_id),
                Uuid::parse_str(&l.to_page_id),
            ) {
                (Ok(f), Ok(t)) => Some((f, t)),
                _ => None,
            }
        })
        .collect();

    if community_rewrite_derived(tx, pid, &block_rows, &link_rows)
        .await
        .is_err()
    {
        return Err("document_invalid");
    }

    audit_community(
        state,
        ctx,
        Some(user),
        "page.create",
        Some("page"),
        Some(pid),
        Some(&target_title_30(&plan.title)),
        "allow",
        None,
        Some(&json!({
            "automation_id": automation_id,
            "run_id": run_id,
            "space_kind": plan.space.kind,
        })),
        "자동 작업 페이지 생성",
    )
    .await;

    let created = community_page_row_by_id(&mut **tx, pid, user, false, false, false)
        .await
        .map_err(|_| "document_invalid")?
        .ok_or("document_invalid")?;
    Ok(created)
}

#[derive(Debug, Clone)]
pub enum ExecError {
    Rule(&'static str),
    Db,
}

/// Core automation execution engine for manual/button/schedule/property-event dry-run & execute.
/// Mirrors `community_automation_execute` in `src/community/routes.php` 1:1.
#[allow(clippy::too_many_arguments)]
pub async fn execute_automation(
    state: &CommunityState,
    ctx: &RequestContext,
    initial: &DbAutomationRow,
    executor_id: i64,
    dry: bool,
    slot: Option<DateTime<FixedOffset>>,
    event_page: Option<&PageRow>,
    event_actor: Option<i64>,
    request_user: Option<&SessionUser>,
    clock: Option<DateTime<FixedOffset>>,
    page_budget: Option<usize>,
    expected_kind: Option<&str>,
) -> Result<Value, ExecError> {
    let pool = state.db.pool();
    let mut tx = pool.begin().await.map_err(|_| ExecError::Db)?;

    if sqlx::query("SELECT id FROM community.automations WHERE id = $1 FOR UPDATE")
        .bind(initial.id)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return Err(ExecError::Db);
    }

    let r = fetch_automation_row(&mut *tx, initial.public_id)
        .await
        .map_err(|_| ExecError::Db)?;
    let Some(r) = r else {
        let _ = tx.rollback().await;
        return Err(ExecError::Rule("disabled"));
    };
    if r.deleted_at.is_some() || (!dry && !r.is_enabled) {
        let _ = tx.rollback().await;
        return Err(ExecError::Rule("disabled"));
    }
    if let Some(exp_kind) = expected_kind {
        if r.kind != exp_kind {
            tx.commit().await.map_err(|_| ExecError::Db)?;
            return Ok(json!({ "skipped": true, "reason": "trigger_changed" }));
        }
    }

    let mut executor_user = sqlx::query_as::<_, UserRow>(
        "SELECT id, username, password_hash, role, team_id, is_active, failed_count, \
                locked_until, created_at, expires_at, mfa_secret, mfa_enabled, mfa_last_step, \
                updated_at, must_change_password, mfa_setup_required, mfa_recovery_required, \
                password_changed_at, temp_password_issued_at, display_name, high_contrast, \
                invited_account \
           FROM public.users WHERE id = $1 FOR SHARE",
    )
    .bind(executor_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| ExecError::Db)?
    .ok_or(ExecError::Rule("executor_missing"))?;

    if let Some(req_sess) = request_user {
        if executor_user.role != req_sess.real_role {
            let _ = tx.rollback().await;
            return Err(ExecError::Rule("executor_changed"));
        }
        executor_user.role = req_sess.user.role.clone();
    }

    let now = clock
        .map(|c| c.with_timezone(&seoul_tz()))
        .unwrap_or_else(|| to_seoul(Utc::now()));

    if let Some(sl) = slot {
        if !dry {
            let exists: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM community.automation_runs \
                  WHERE automation_id = $1 AND slot = $2 AND NOT dry_run",
            )
            .bind(r.id)
            .bind(sl.with_timezone(&Utc))
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| ExecError::Db)?;
            if exists.is_some() {
                tx.commit().await.map_err(|_| ExecError::Db)?;
                return Ok(json!({ "skipped": true }));
            }
        }
    }

    if r.kind == "button" && !dry {
        let dup: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM community.automation_runs \
              WHERE automation_id = $1 AND run_by = $2 AND NOT dry_run \
                AND started_at > now() - interval '10 seconds'",
        )
        .bind(r.id)
        .bind(executor_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| ExecError::Db)?;
        if dup.is_some() {
            let _ = tx.rollback().await;
            return Err(ExecError::Rule("duplicate_press"));
        }
    }

    let perms = load_user_permissions(pool, &executor_user.role)
        .await
        .map_err(|_| ExecError::Db)?;
    let auth_exec = to_auth_user(&executor_user);

    let active = executor_user.is_active
        && executor_user
            .expires_at
            .is_none_or(|exp| exp > Utc::now())
        && can_community_write(&executor_user.role);

    let actions_vec = r.actions.as_array().cloned().unwrap_or_default();
    if !dry {
        if let Some(budget) = page_budget {
            let create_count = actions_vec
                .iter()
                .filter(|a| a.get("type").and_then(Value::as_str) == Some("create_page"))
                .count();
            if create_count > budget {
                tx.commit().await.map_err(|_| ExecError::Db)?;
                return Ok(json!({ "skipped": true, "deferred": true }));
            }
        }
    }

    let rule_val = r.rule_json();
    let scope_allowed = if r.kind != "button" {
        validate_automation_scope(pool, &rule_val, &executor_user, &perms, false)
            .await
            .is_ok()
    } else {
        true
    };

    if r.kind == "button" && !dry {
        let Some(sp_uuid) = r.scope_page_uuid else {
            let _ = tx.rollback().await;
            return Err(ExecError::Rule("button_denied"));
        };
        let bound = community_page_row_nodoc(pool, sp_uuid, &executor_user)
            .await
            .map_err(|_| ExecError::Db)?;
        let ok = match bound {
            Some(ref b) => {
                let auth_b = to_auth_page_row(b);
                decide_page_read(&auth_exec, &auth_b, &perms).0
                    && if r.press_scope.as_deref() == Some("owner") {
                        r.owner_user_id == executor_id
                    } else {
                        decide_page_change(&auth_exec, &auth_b, &perms).0
                    }
            }
            None => false,
        };
        if !ok {
            let _ = tx.rollback().await;
            return Err(ExecError::Rule("button_denied"));
        }
    }

    let mut refreshed_event_page: Option<PageRow> = None;
    let mut event_valid = true;
    if let Some(ep) = event_page {
        let _ = sqlx::query("SELECT id FROM community.pages WHERE public_id = $1 FOR SHARE")
            .bind(ep.public_id)
            .execute(&mut *tx)
            .await;
        refreshed_event_page = community_page_row_nodoc(pool, ep.public_id, &executor_user)
            .await
            .map_err(|_| ExecError::Db)?;
        event_valid = match refreshed_event_page {
            Some(ref rep) => {
                let auth_rep = to_auth_page_row(rep);
                let scope_match = r.scope_page_id == Some(rep.id)
                    || r.scope_space_id == Some(rep.space_id);
                let mut ok =
                    decide_mention_target(Some(&auth_exec), &auth_rep, &perms).0 && scope_match;
                if ok && r.kind == "on_status" {
                    ok = rep.status.as_deref() == Some("review");
                }
                if ok && r.kind == "due_reminder" {
                    let tomorrow = now.date_naive().succ_opt();
                    ok = rep.due_date == tomorrow
                        && !matches!(rep.status.as_deref(), Some("done") | Some("hold"));
                }
                ok
            }
            None => false,
        };
    }

    let run_id = Uuid::new_v4();
    let mut steps: Vec<Value> = Vec::new();
    let mut created_page_ids: Vec<i64> = Vec::new();
    let mut public_pages: Vec<Value> = Vec::new();
    let mut notification_ids: Vec<i64> = Vec::new();
    let mut would_create: Vec<Value> = Vec::new();
    let mut would_notify: Vec<String> = Vec::new();
    let mut denied: usize = 0;

    let mut last_page: Option<PageRow> = refreshed_event_page.clone();

    for action_val in &actions_vec {
        let Some(action_obj) = action_val.as_object() else {
            denied += 1;
            steps.push(json!({ "type": "", "status": "denied", "reason": "bad_action" }));
            continue;
        };
        let atype = action_obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("");

        let step_res: Result<Option<Value>, &'static str> = async {
            if !active || !scope_allowed || !event_valid {
                return Err("executor_denied");
            }
            if atype == "create_page" {
                if created_page_ids.len() >= MAX_RUN_CREATED_PAGES
                    || would_create.len() >= MAX_RUN_CREATED_PAGES
                {
                    return Err("page_limit");
                }
                let plan_now = slot.unwrap_or(now);
                let plan = plan_create_page(pool, action_obj, &executor_user, &perms, plan_now).await?;
                would_create.push(json!({
                    "title": plan.title,
                    "parent_title": plan.parent_title,
                }));
                let mut step = json!({ "type": "create_page", "status": "ok" });
                if !dry {
                    let created = create_automation_page_in_tx(
                        &mut tx,
                        state,
                        ctx,
                        plan,
                        &executor_user,
                        r.public_id,
                        run_id,
                    )
                    .await?;
                    created_page_ids.push(created.id);
                    public_pages.push(json!({
                        "id": created.public_id,
                        "title": created.title,
                    }));
                    if let Some(m) = step.as_object_mut() {
                        if let Some(src) = action_obj.get("source") {
                            m.insert("source".to_string(), src.clone());
                        }
                        m.insert("created_page".to_string(), json!(created.public_id));
                    }
                    last_page = Some(created);
                }
                Ok(Some(step))
            } else {
                let target_page = match last_page {
                    Some(ref lp) => Some(lp.clone()),
                    None => match r.scope_page_uuid {
                        Some(sp) => community_page_row_nodoc(pool, sp, &executor_user)
                            .await
                            .map_err(|_| "recipient_denied")?,
                        None => None,
                    },
                };
                let recipient_id: i64 = if let Some(ref ep) = refreshed_event_page {
                    if ep.space_kind == "personal" {
                        ep.space_owner_user_id.unwrap_or(0)
                    } else {
                        ep.author_id.unwrap_or(0)
                    }
                } else {
                    r.owner_user_id
                };
                let recipient_user = state
                    .db
                    .find_user_by_id(recipient_id)
                    .await
                    .map_err(|_| "recipient_denied")?;
                if let Some(ref tp) = target_page {
                    let Some(ref ru) = recipient_user else {
                        return Err("recipient_denied");
                    };
                    let tp_for_rec = community_page_row_by_id(&mut *tx, tp.id, ru, false, false, false)
                        .await
                        .map_err(|_| "recipient_denied")?;
                    let rec_perms = load_user_permissions(pool, &ru.role)
                        .await
                        .map_err(|_| "recipient_denied")?;
                    let rec_auth = to_auth_user(ru);
                    let allowed = tp_for_rec.as_ref().is_some_and(|row_rec| {
                        decide_mention_target(
                            Some(&rec_auth),
                            &to_auth_page_row(row_rec),
                            &rec_perms,
                        )
                        .0
                    });
                    if !allowed {
                        return Err("recipient_denied");
                    }
                }
                let rec_label = recipient_user
                    .as_ref()
                    .map(|u| {
                        u.display_name
                            .as_deref()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&u.username)
                            .to_string()
                    })
                    .unwrap_or_default();
                would_notify.push(rec_label);

                if !dry {
                    if let Some(ref tp) = target_page {
                        if r.kind == "due_reminder" {
                            let day_start = seoul_datetime(now.date_naive(), 0, 0)
                                .unwrap_or(now)
                                .with_timezone(&Utc);
                            let already: Option<i32> = sqlx::query_scalar(
                                "SELECT 1 FROM community.notifications \
                                  WHERE user_id = $1 AND page_id = $2 \
                                    AND kind = 'due_tomorrow' AND created_at >= $3",
                            )
                            .bind(recipient_id)
                            .bind(tp.id)
                            .bind(day_start)
                            .fetch_optional(&mut *tx)
                            .await
                            .map_err(|_| "recipient_denied")?;
                            if already.is_some() {
                                return Ok(Some(json!({
                                    "type": atype,
                                    "status": "skipped",
                                    "reason": "already_notified",
                                })));
                            }
                        }
                        let text_key = action_obj
                            .get("text_key")
                            .and_then(Value::as_str)
                            .unwrap_or("recurring_created");
                        if recipient_id > 0 && Some(recipient_id) != event_actor {
                            if let Some(ref ru) = recipient_user {
                                if let Some(tp_for_rec) =
                                    community_page_row_by_id(&mut *tx, tp.id, ru, false, false, false)
                                        .await
                                        .ok()
                                        .flatten()
                                {
                                    let rec_perms = load_user_permissions(pool, &ru.role)
                                        .await
                                        .unwrap_or_default();
                                    if decide_mention_target(
                                        Some(&to_auth_user(ru)),
                                        &to_auth_page_row(&tp_for_rec),
                                        &rec_perms,
                                    )
                                    .0
                                    {
                                        if let Ok(nid) = sqlx::query_scalar::<_, i64>(
                                            "INSERT INTO community.notifications \
                                                 (user_id, kind, page_id, comment_id, actor_id) \
                                             VALUES ($1, $2, $3, NULL, $4) \
                                             RETURNING id",
                                        )
                                        .bind(recipient_id)
                                        .bind(text_key)
                                        .bind(tp.id)
                                        .bind(event_actor)
                                        .fetch_one(&mut *tx)
                                        .await
                                        {
                                            notification_ids.push(nid);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Some(json!({ "type": atype, "status": "ok" })))
            }
        }
        .await;

        match step_res {
            Ok(Some(step)) => steps.push(step),
            Ok(None) => steps.push(json!({ "type": atype, "status": "ok" })),
            Err(reason) => {
                denied += 1;
                steps.push(json!({
                    "type": atype,
                    "status": "denied",
                    "reason": reason,
                }));
            }
        }
    }

    let status = if denied == 0 {
        "ok"
    } else if denied == actions_vec.len() {
        "denied"
    } else {
        "partial"
    };

    let steps_val = Value::Array(steps.clone());
    let slot_utc = slot.map(|s| s.with_timezone(&Utc));
    if sqlx::query(
        "INSERT INTO community.automation_runs \
             (public_id, automation_id, run_by, trigger_kind, slot, dry_run, status, \
              steps, created_page_ids, notification_ids) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(run_id)
    .bind(r.id)
    .bind(executor_id)
    .bind(&r.kind)
    .bind(slot_utc)
    .bind(dry)
    .bind(status)
    .bind(&steps_val)
    .bind(&created_page_ids)
    .bind(&notification_ids)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return Err(ExecError::Db);
    }

    if dry {
        if sqlx::query(
            "UPDATE community.automations SET last_dry_run_at = clock_timestamp() WHERE id = $1",
        )
        .bind(r.id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return Err(ExecError::Db);
        }
    } else {
        let streak = if denied > 0 { r.denied_streak + 1 } else { 0 };
        let disable = !active || streak >= 3;
        if sqlx::query(
            "UPDATE community.automations \
                SET denied_streak = $1, \
                    is_enabled = CASE WHEN $2 THEN false ELSE is_enabled END \
              WHERE id = $3",
        )
        .bind(streak)
        .bind(disable)
        .bind(r.id)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return Err(ExecError::Db);
        }

        if denied > 0 {
            let nkind = if disable {
                "automation_disabled"
            } else {
                "automation_denied"
            };
            let already_today: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM community.automation_runs \
                  WHERE automation_id = $1 AND NOT dry_run AND public_id <> $2 \
                    AND status IN ('partial', 'denied') AND started_at >= CURRENT_DATE",
            )
            .bind(r.id)
            .bind(run_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| ExecError::Db)?;

            if already_today.is_none() || disable {
                if sqlx::query(
                    "INSERT INTO community.notifications (user_id, kind, page_id, comment_id, actor_id) \
                     VALUES ($1, $2, NULL, NULL, NULL)",
                )
                .bind(r.owner_user_id)
                .bind(nkind)
                .execute(&mut *tx)
                .await
                .is_err()
                {
                    return Err(ExecError::Db);
                }
            }
        }
    }

    if tx.commit().await.is_err() {
        return Err(ExecError::Db);
    }

    let detail = json!({
        "automation_id": r.public_id,
        "run_id": run_id,
    });
    if status == "denied" {
        audit_community(
            state,
            ctx,
            Some(&executor_user),
            "automation.run",
            Some("automation"),
            Some(r.id),
            Some(&target_title_30(&r.name)),
            "deny",
            Some("denied"),
            Some(&detail),
            "자동 작업 실행 거부",
        )
        .await;
    } else {
        audit_community(
            state,
            ctx,
            Some(&executor_user),
            "automation.run",
            Some("automation"),
            Some(r.id),
            Some(&target_title_30(&r.name)),
            "allow",
            if status == "partial" {
                Some("partial")
            } else {
                None
            },
            Some(&detail),
            "자동 작업 실행",
        )
        .await;
    }

    Ok(json!({
        "id": run_id,
        "status": status,
        "dry_run": dry,
        "steps": steps,
        "would_create": would_create,
        "would_notify": would_notify,
        "created_pages": public_pages,
    }))
}

/// Enqueues `on_status` automations into `community.automation_queue` when a page transitions to `review`.
pub async fn enqueue_status_review_automations<'e, E>(
    ex: E,
    page_id: i64,
    space_id: i64,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'e, Database = Postgres>,
{
    sqlx::query(
        "INSERT INTO community.automation_queue (automation_id, page_id, event_id) \
         SELECT a.id, $1, e.id \
           FROM community.automations a \
           JOIN community.page_property_events e ON e.page_id = $1 AND e.prop = 'status' \
          WHERE a.kind = 'on_status' AND a.is_enabled AND a.deleted_at IS NULL \
            AND (a.scope_page_id = $1 OR a.scope_space_id = $2) \
            AND e.id = (SELECT max(id) FROM community.page_property_events WHERE page_id = $1 AND prop = 'status') \
         ON CONFLICT DO NOTHING",
    )
    .bind(page_id)
    .bind(space_id)
    .execute(ex)
    .await?;
    Ok(())
}

/// Processes pending `automation_queue` (`on_status`), `recurring`, and `due_reminder` rules
/// matching `scripts/community_automations.php`.
pub async fn process_automation_batch(
    state: &CommunityState,
    ctx: &RequestContext,
    cursor_in: i64,
    queue_first: bool,
    now_override: Option<DateTime<FixedOffset>>,
) -> Result<(i64, usize, usize, usize), sqlx::Error> {
    let pool = state.db.pool();
    let now = now_override
        .map(|c| c.with_timezone(&seoul_tz()))
        .unwrap_or_else(|| to_seoul(Utc::now()));
    let mut cursor = cursor_in.max(0);
    let mut runs = 0usize;
    let mut work = 0usize;
    let mut created = 0usize;

    let lanes = if queue_first {
        ["queue", "schedule"]
    } else {
        ["schedule", "queue"]
    };

    for lane in lanes {
        if work >= AUTOMATION_BATCH_WORK_LIMIT {
            break;
        }
        if lane == "queue" {
            #[derive(FromRow)]
            struct QueueItem {
                id: i64,
                page_id: i64,
                public_id: Uuid,
                by_user_id: i64,
            }
            let remaining = (AUTOMATION_BATCH_WORK_LIMIT - work) as i64;
            let items = sqlx::query_as::<_, QueueItem>(
                "SELECT q.id, q.page_id, a.public_id, e.by_user_id \
                   FROM community.automation_queue q \
                   JOIN community.automations a ON a.id = q.automation_id \
                   JOIN community.page_property_events e ON e.id = q.event_id \
                  WHERE q.taken_at IS NULL \
                  ORDER BY q.id LIMIT $1",
            )
            .bind(remaining)
            .fetch_all(pool)
            .await?;

            for q in items {
                let taken = sqlx::query(
                    "UPDATE community.automation_queue SET taken_at = now() WHERE id = $1 AND taken_at IS NULL",
                )
                .bind(q.id)
                .execute(pool)
                .await?
                .rows_affected();
                if taken == 0 {
                    continue;
                }
                work += 1;
                let Some(r) = fetch_automation_row(pool, q.public_id).await? else {
                    continue;
                };
                if !r.is_enabled || r.deleted_at.is_some() || r.kind != "on_status" {
                    continue;
                }
                let page_uuid: Option<Uuid> =
                    sqlx::query_scalar("SELECT public_id FROM community.pages WHERE id = $1")
                        .bind(q.page_id)
                        .fetch_optional(pool)
                        .await?;
                let Some(pu) = page_uuid else {
                    continue;
                };
                let Some(owner) = state.db.find_user_by_id(r.owner_user_id).await? else {
                    continue;
                };
                let Some(page) = community_page_row_nodoc(pool, pu, &owner).await? else {
                    continue;
                };
                if let Ok(res) = execute_automation(
                    state,
                    ctx,
                    &r,
                    r.owner_user_id,
                    false,
                    None,
                    Some(&page),
                    Some(q.by_user_id),
                    None,
                    Some(now),
                    Some(AUTOMATION_BATCH_PAGE_LIMIT.saturating_sub(created)),
                    Some("on_status"),
                )
                .await
                {
                    if res.get("deferred").and_then(Value::as_bool) == Some(true) {
                        break;
                    }
                    if res.get("skipped").and_then(Value::as_bool) != Some(true) {
                        runs += 1;
                        created += res
                            .get("created_pages")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                    }
                }
            }
            continue;
        }

        #[derive(FromRow)]
        struct SchedRow {
            id: i64,
            public_id: Uuid,
        }
        let rows = sqlx::query_as::<_, SchedRow>(
            "SELECT id, public_id FROM community.automations \
              WHERE is_enabled AND deleted_at IS NULL AND kind IN ('recurring', 'due_reminder') \
              ORDER BY CASE WHEN id > $1 THEN 0 ELSE 1 END, id \
              LIMIT 200",
        )
        .bind(cursor)
        .fetch_all(pool)
        .await?;

        for row in rows {
            if work >= AUTOMATION_BATCH_WORK_LIMIT {
                break;
            }
            let Some(r) = fetch_automation_row(pool, row.public_id).await? else {
                cursor = row.id;
                continue;
            };
            if !r.is_enabled || r.deleted_at.is_some() {
                cursor = row.id;
                continue;
            }
            if r.kind == "recurring" {
                if let Some(slot) = automation_latest_slot(&r.trigger, now) {
                    if slot >= to_seoul(r.created_at) {
                        if let Ok(res) = execute_automation(
                            state,
                            ctx,
                            &r,
                            r.owner_user_id,
                            false,
                            Some(slot),
                            None,
                            None,
                            None,
                            Some(now),
                            Some(AUTOMATION_BATCH_PAGE_LIMIT.saturating_sub(created)),
                            Some("recurring"),
                        )
                        .await
                        {
                            if res.get("deferred").and_then(Value::as_bool) == Some(true) {
                                break;
                            }
                            if res.get("skipped").and_then(Value::as_bool) != Some(true) {
                                work += 1;
                                runs += 1;
                                created += res
                                    .get("created_pages")
                                    .and_then(Value::as_array)
                                    .map_or(0, Vec::len);
                            }
                        }
                    }
                }
            } else if let Some(slot) = seoul_datetime(now.date_naive(), 9, 0) {
                if now >= slot {
                    if let Some(u) = state.db.find_user_by_id(r.owner_user_id).await? {
                        let perms = load_user_permissions(pool, &u.role).await?;
                        let allowed = validate_automation_scope(
                            pool,
                            &r.rule_json(),
                            &u,
                            &perms,
                            false,
                        )
                        .await
                        .is_ok();
                        let user_ok = allowed
                            && u.is_active
                            && u.expires_at.is_none_or(|exp| exp > Utc::now())
                            && can_community_write(&u.role);

                        if !user_ok {
                            let _ = execute_automation(
                                state,
                                ctx,
                                &r,
                                r.owner_user_id,
                                false,
                                None,
                                None,
                                None,
                                None,
                                Some(now),
                                Some(0),
                                Some("due_reminder"),
                            )
                            .await;
                            work += 1;
                            runs += 1;
                        } else {
                            let tomorrow = now.date_naive().succ_opt().unwrap_or(now.date_naive());
                            let day_start = seoul_datetime(now.date_naive(), 0, 0)
                                .unwrap_or(now)
                                .with_timezone(&Utc);
                            let lim = (AUTOMATION_BATCH_WORK_LIMIT - work) as i64;
                            let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(
                                "SELECT p.public_id \
                                   FROM community.pages p \
                                   JOIN community.spaces s ON s.id = p.space_id \
                                   LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
                                   LEFT JOIN community.spaces pb ON pb.id = p.published_board_id ",
                            );
                            push_share_rank_join(&mut qb, effective_share_viewer_id(&u));
                            qb.push(" WHERE p.deleted_at IS NULL AND ");
                            community_search_pages_where(&mut qb, &u, &perms);
                            qb.push(" AND p.due_date = ");
                            qb.push_bind(tomorrow);
                            qb.push(
                                " AND (p.status IS NULL OR p.status NOT IN ('done', 'hold')) \
                                  AND (p.id = ",
                            );
                            qb.push_bind(r.scope_page_id);
                            qb.push(" OR p.space_id = ");
                            qb.push_bind(r.scope_space_id);
                            qb.push(
                                ") AND NOT EXISTS ( \
                                     SELECT 1 FROM community.notifications n \
                                      WHERE n.page_id = p.id AND n.kind = 'due_tomorrow' \
                                        AND n.user_id = CASE WHEN s.kind = 'personal' THEN s.owner_user_id ELSE p.author_id END \
                                        AND n.created_at >= ",
                            );
                            qb.push_bind(day_start);
                            qb.push(") ORDER BY p.id LIMIT ");
                            qb.push_bind(lim);

                            let page_ids: Vec<Uuid> = qb.build_query_scalar().fetch_all(pool).await?;
                            for pid in page_ids {
                                if let Some(page) = community_page_row_nodoc(pool, pid, &u).await? {
                                    let _ = execute_automation(
                                        state,
                                        ctx,
                                        &r,
                                        u.id,
                                        false,
                                        None,
                                        Some(&page),
                                        None,
                                        None,
                                        Some(now),
                                        Some(0),
                                        Some("due_reminder"),
                                    )
                                    .await;
                                    work += 1;
                                    runs += 1;
                                    let latest = fetch_automation_row(pool, r.public_id).await?;
                                    if latest.is_none_or(|lr| !lr.is_enabled) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            cursor = row.id;
        }
    }

    Ok((cursor, runs, work, created))
}

/// Returns repeat-origin metadata for a page created by an automation (`community_automation_repeat_info`).
pub async fn automation_repeat_info(
    pool: &PgPool,
    page_id: i64,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Option<Value>, sqlx::Error> {
    #[derive(FromRow)]
    struct RepeatRow {
        name: String,
        steps: Value,
        created_page_uuid: Uuid,
    }
    let row = sqlx::query_as::<_, RepeatRow>(
        "SELECT a.name, r.steps, p.public_id AS created_page_uuid \
           FROM community.automation_runs r \
           JOIN community.automations a ON a.id = r.automation_id \
           JOIN community.pages p ON p.id = ANY(r.created_page_ids) \
          WHERE p.id = $1 AND NOT r.dry_run \
          ORDER BY r.id DESC LIMIT 1",
    )
    .bind(page_id)
    .fetch_optional(pool)
    .await?;

    let Some(r) = row else {
        return Ok(None);
    };
    let auth_viewer = to_auth_user(viewer);
    let mut source: Value = Value::Null;
    if let Some(steps) = r.steps.as_array() {
        for step in steps {
            let Some(so) = step.as_object() else {
                continue;
            };
            if so.get("type").and_then(Value::as_str) != Some("create_page")
                || so.get("status").and_then(Value::as_str) != Some("ok")
                || so.get("created_page").and_then(Value::as_str)
                    != Some(r.created_page_uuid.to_string().as_str())
            {
                continue;
            }
            if let Some(snap) = so.get("source").and_then(Value::as_object) {
                if let Some(pu) = snap
                    .get("page")
                    .and_then(Value::as_str)
                    .and_then(parse_uuid_str)
                {
                    if let Some(p) = community_page_row_nodoc(pool, pu, viewer).await? {
                        if decide_mention_target(Some(&auth_viewer), &to_auth_page_row(&p), perms).0
                        {
                            source = json!({
                                "kind": "page",
                                "id": p.public_id,
                                "title": p.title,
                                "url": format!("/community/p/{}", p.public_id),
                            });
                        }
                    }
                } else if let Some(tu) = snap
                    .get("template")
                    .and_then(Value::as_str)
                    .and_then(parse_uuid_str)
                {
                    if let Some(t) = fetch_template_row(pool, tu).await? {
                        let tpl_db = if t.scope == "database" {
                            match t.db_page_public_id {
                                Some(u) => community_page_row_nodoc(pool, u, viewer).await?,
                                None => None,
                            }
                        } else {
                            None
                        };
                        let auth_db = tpl_db.as_ref().map(to_auth_page_row);
                        if decide_template_read(&auth_viewer, &t.to_auth(), auth_db.as_ref(), perms)
                            .0
                        {
                            source = json!({
                                "kind": "template",
                                "id": t.public_id,
                                "title": t.name,
                                "url": format!("/community/?template={}", t.public_id),
                            });
                        }
                    }
                }
            }
            break;
        }
    }

    Ok(Some(json!({
        "name": r.name,
        "source": source,
    })))
}

/// Computes button pressability map (`automation_id -> {can_press, reason}`) for a page document.
pub async fn automation_button_map(
    pool: &PgPool,
    doc_val: &Value,
    page: &PageRow,
    viewer: &UserRow,
    perms: &[PermissionSpec],
) -> Result<Map<String, Value>, sqlx::Error> {
    let ext = crate::shared_sql::doc::extract_doc(doc_val);
    let mut out = Map::new();
    let auth_viewer = to_auth_user(viewer);
    let auth_page = to_auth_page_row(page);
    for id in ext.button_ids {
        let can = match fetch_automation_row(pool, id).await? {
            Some(r) => {
                r.kind == "button"
                    && r.deleted_at.is_none()
                    && r.is_enabled
                    && r.scope_page_uuid == Some(page.public_id)
                    && can_community_write(&viewer.role)
                    && if r.press_scope.as_deref() == Some("owner") {
                        r.owner_user_id == viewer.id
                    } else {
                        decide_page_change(&auth_viewer, &auth_page, perms).0
                    }
            }
            None => false,
        };
        out.insert(
            id.to_string(),
            json!({
                "can_press": can,
                "reason": if can { Value::Null } else { json!("누를 수 없음") },
            }),
        );
    }
    Ok(out)
}

// ─── HTML Screens (/procedures, /automations, /admin/community/automations) ──

async fn render_work_home_shell(
    state: &CommunityState,
    headers: &HeaderMap,
    session: &SessionUser,
    title: &str,
    page_key: &str,
    active_nav: &str,
    body_html: &str,
) -> String {
    let prefs = parse_design_prefs(headers, session.user.high_contrast);
    let collapsed = sidebar_collapsed(headers);
    let page_user = to_page_user(&session.user);
    let csrf = csrf_token(&session.session_id, &state.config.app_secret);

    let app_css = asset_url(&state.config.public_assets_dir, "app.css");
    let comm_css = asset_url(&state.config.public_assets_dir, "community/community.css");
    let palette_ver = community_palette_css_version(state.db.pool())
        .await
        .unwrap_or_else(|_| "0".to_string());
    let palette_href = format!("/community/palette.css?v={}", escape_html(&palette_ver));

    let search_js = asset_url(&state.config.public_assets_dir, "search.js");
    let passkey_js = asset_url(&state.config.public_assets_dir, "passkey.js");
    let app_js = asset_url(&state.config.public_assets_dir, "app.js");
    let editor_js = asset_url(&state.config.public_assets_dir, "community/editor.js");

    let apps = load_apps(&state.config.repo_root);
    let mut rail_links = String::new();
    let mut mobile_links = String::new();
    for app in &apps {
        let active_attr = if app.key == "community" {
            r#" aria-current="page""#
        } else {
            ""
        };
        let path_esc = escape_html(&app.path);
        let name_esc = escape_html(&app.name);
        let desc_esc = escape_html(&app.desc);
        let icon_svg = render_moa_icon(&app.icon);
        let _ = write!(
            rail_links,
            r#"<a class="app-rail__item" href="{path_esc}" title="{name_esc} — {desc_esc}"{active_attr}>{icon_svg}<span class="app-rail__label">{name_esc}</span></a>"#
        );
        let _ = write!(
            mobile_links,
            r#"<a class="mobile-app-menu__item" href="{path_esc}"{active_attr}><span>{name_esc}</span><small>{desc_esc}</small></a>"#
        );
    }

    let shell_tools = render_shell_tools_for_app(
        &page_user,
        active_nav,
        "community",
        session.acting,
        &state.config.repo_root,
    );
    let design_dialog = render_design_dialog(&prefs);
    let help_dialog = render_help_dialog(Some("community-home"));
    let changelog_dialog =
        render_changelog_dialog(&state.config.repo_root, can_admin(&session.user.role));
    let icon_templates = render_icon_templates();

    let collapsed_attr = if collapsed {
        r#" data-sidebar-collapsed="1""#
    } else {
        ""
    };
    let can_write_attr = if can_community_write(&session.user.role) {
        "1"
    } else {
        "0"
    };
    let write_hidden = if can_community_write(&session.user.role) {
        ""
    } else {
        " hidden"
    };
    let act_proc = if active_nav == "procedures" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let act_auto = if active_nav == "automations" {
        r#" aria-current="page""#
    } else {
        ""
    };

    format!(
        r##"<!doctype html>
<html lang="ko" data-theme="{theme}" data-theme-explicit="{theme_exp}" data-contrast="{contrast}" data-wordmark="{wordmark}" data-motion="{motion}"{collapsed_attr}>
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="color-scheme" content="light dark">
  <title>{title} — 모아 업무</title>
  <meta name="csrf-token" content="{csrf}">
  <link rel="stylesheet" href="{app_css}">
  <link id="palette-css" rel="stylesheet" href="{palette_href}">
  <link rel="stylesheet" href="{comm_css}">
  <script type="module" src="{editor_js}"></script>
  <script defer src="{search_js}"></script>
  <script defer src="{passkey_js}"></script>
  <script id="app-script" defer src="{app_js}" data-csrf="{csrf}" data-user-id="{uid}" data-role="{role}" data-username="{uname}" data-base="/tbox"></script>
</head>
<body class="community-body" data-service="work" data-app="community" data-page="{page_key}" data-area="work" data-help-key="community-home" data-base="/tbox" data-community-base="/community" data-can-write="{can_write_attr}" data-user-id="{uid}" data-user-role="{role}">
  <a class="skip-link" href="#main-content">본문으로 건너뛰기</a>
  <div class="shell">
    <nav class="app-rail" aria-label="모아 앱">{rail_links}</nav>
    <header class="topbar">
      <div class="topbar__left">
        <button id="sidebar-toggle" class="btn btn--icon btn--quiet" type="button" aria-label="사이드바 접기/펼치기" aria-expanded="true"><span class="icon" data-icon="menu"></span></button>
        <a class="brand" href="/community/" aria-label="모아 업무 홈">{wordmark_html}</a>
        <div class="mobile-app-switcher">
          <button id="mobile-app-menu-btn" class="btn btn--quiet btn--small" type="button" aria-haspopup="menu" aria-expanded="false">모아 업무 ▾</button>
          <div id="mobile-app-menu" class="mobile-app-menu" role="menu" hidden>{mobile_links}</div>
        </div>
      </div>
      <div class="topbar__right">
        <button id="comm-search-btn" class="btn btn--quiet btn--small" type="button" aria-keyshortcuts="Control+k Meta+k"><span class="icon" data-icon="search"></span><span>검색</span></button>
        <button id="nav-community-bell" class="btn btn--icon btn--quiet" type="button" aria-label="받은 알림" aria-haspopup="dialog" aria-controls="notify-dialog"><span class="icon" data-icon="bell"></span><span id="nav-community-bell-count" class="badge badge--internal" hidden></span></button>
        {shell_tools}
      </div>
    </header>
    <aside id="sidebar" class="sidebar" aria-label="업무 탐색">
      <div class="sidebar__section">
        <nav class="nav" aria-label="주요 메뉴">
          <a class="nav__item" href="/community/"><span>업무 홈</span></a>
          <a class="nav__item" href="/community/my-tasks"><span>내 작업</span></a>
          <a class="nav__item" href="/community/workspace"><span>문서 · 공간</span></a>
          <a class="nav__item" href="/community/cafe"><span>우리 공간 · 카페</span></a>
        </nav>
      </div>
      <details id="nav-community-fav-box" data-sidebar-group open hidden>
        <summary class="nav-title">즐겨찾기</summary>
        <nav id="nav-community-fav" class="nav" aria-label="즐겨찾기"></nav>
      </details>
      <details id="nav-community-recent-group" data-sidebar-group>
        <summary id="nav-community-recent-title" class="nav-title" hidden>최근</summary>
        <nav id="nav-community-recent" class="nav" aria-label="최근 본 페이지" hidden></nav>
      </details>
      <details id="nav-work-projects-group" data-sidebar-group>
        <summary id="nav-work-projects-title" class="nav-title" hidden>프로젝트</summary>
        <nav id="nav-work-projects" class="nav" aria-label="프로젝트" hidden></nav>
      </details>
      <details id="nav-work-portfolios-group" data-sidebar-group open>
        <summary id="nav-work-portfolios-title" class="nav-title" hidden>포트폴리오</summary>
        <nav id="nav-work-portfolios" class="nav" aria-label="포트폴리오" hidden></nav>
      </details>
      <details id="nav-community-teams-group" data-sidebar-group open>
        <summary id="nav-community-team-title" class="nav-title" hidden>팀</summary>
        <nav id="nav-community-teams" class="nav" aria-label="팀 공간" hidden></nav>
      </details>
      <details id="nav-community-documents-box" data-sidebar-group open>
        <summary class="nav-title">문서</summary>
        <nav class="nav" aria-label="문서">
          <a id="nav-community-home" class="nav__item" href="/community/workspace"><span class="icon" data-icon="files"></span><span>내 문서</span></a>
          <div id="nav-community-tree" class="nav-tree-box"></div>
          <a class="nav__item" href="/community/procedures"{act_proc}><span class="icon" data-icon="log"></span><span>절차서</span></a>
        </nav>
      </details>
      <details id="nav-community-boards-group" data-sidebar-group open>
        <summary id="nav-community-board-title" class="nav-title" hidden>게시판</summary>
        <nav id="nav-community-boards" class="nav" aria-label="게시판" hidden></nav>
      </details>
      <details id="nav-community-shared-group" data-sidebar-group open>
        <summary id="nav-community-shared-title" class="nav-title" hidden>공유받은 페이지</summary>
        <nav id="nav-community-shared" class="nav" aria-label="공유받은 페이지" hidden></nav>
      </details>
      <details id="nav-community-more-box" data-sidebar-group open>
        <summary class="nav-title">더보기</summary>
        <nav class="nav" aria-label="더보기">
          <a class="nav__item" href="/community/automations"{act_auto}><span class="icon" data-icon="log"></span><span>자동 작업</span></a>
          <a class="nav__item" href="/community/suggestions"{write_hidden}><span class="icon" data-icon="files"></span><span>내 제안</span></a>
          <a class="nav__item" href="/community/integrations"><span class="icon" data-icon="link"></span><span>공유·연동 설정</span></a>
          <a id="nav-community-trash" class="nav__item" href="/community/workspace?trash=1"{write_hidden}><span class="icon" data-icon="trash"></span><span>내 휴지통</span></a>
        </nav>
      </details>
    </aside>
    <main id="main-content" class="main" tabindex="-1">
      {body_html}
    </main>
  </div>
  <dialog id="notify-dialog" class="modal modal--form" aria-labelledby="notify-dialog-title">
    <div class="modal__head">
      <h2 id="notify-dialog-title" class="modal__title">받은 알림</h2>
      <button type="button" class="btn btn--quiet btn--small" id="notify-read-all">모두 읽음</button>
      <button type="button" class="btn btn--icon btn--plain" data-dialog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
    </div>
    <div id="notify-list" class="modal__body"></div>
  </dialog>
  {design_dialog}
  {help_dialog}
  {changelog_dialog}
  {icon_templates}
</body>
</html>"##,
        theme = escape_html(prefs.theme.as_deref().unwrap_or("")),
        theme_exp = if prefs.theme.is_some() { "1" } else { "0" },
        contrast = if prefs.high_contrast { "high" } else { "normal" },
        wordmark = escape_html(&prefs.wordmark),
        motion = escape_html(&prefs.motion),
        title = escape_html(title),
        csrf = escape_html(&csrf),
        uid = session.user.id,
        role = escape_html(&session.user.role),
        uname = escape_html(&session.user.username),
        page_key = escape_html(page_key),
        wordmark_html = render_moa_wordmark(),
    )
}

fn home_shell_body(session: &SessionUser) -> String {
    let write_hidden = if can_community_write(&session.user.role) {
        ""
    } else {
        " hidden"
    };
    let sub = if can_community_write(&session.user.role) {
        "메모·업무 방법·인수인계를 문서로 남기세요. 개인 문서는 비공개로 시작하고, 문서마다 공개 범위를 고를 수 있어요."
    } else {
        "손님 계정은 읽기만 합니다. 공유받은 페이지와 볼 수 있는 게시판 글을 읽을 수 있습니다."
    };
    format!(
        r##"    <header class="page-head">
      <div class="page-head__text">
        <h1 class="page-head__title" id="community-space-title">내 문서</h1>
        <p id="community-space-sub" class="page-head__sub">{sub}</p>
      </div>
      <div class="page-head__actions">
        <button type="button" class="btn btn--quiet" data-help-open>
          <span class="icon" data-icon="help"></span><span>사용 방법</span>
        </button>
        <details id="community-more" class="menu">
          <summary class="btn btn--quiet"><span class="icon" data-icon="chevron"></span>더보기</summary>
          <div class="menu__list">
            <button id="community-template-new" class="menu__item" type="button" aria-haspopup="dialog"{write_hidden}><span class="icon" data-icon="files"></span>템플릿에서 만들기</button>
            <button id="community-trash" class="menu__item" type="button" aria-haspopup="dialog"><span class="icon" data-icon="trash"></span>내 휴지통</button>
          </div>
        </details>
        <button id="community-new" class="btn" type="button"{write_hidden}>
          <span class="icon" data-icon="plus"></span>새 문서
        </button>
      </div>
    </header>
    <p id="msg" class="msg" role="alert" aria-live="polite"></p>
    <section id="community-tree" class="panel page-tree" aria-live="polite"></section>
    <section id="community-list" class="card-grid" aria-live="polite" hidden></section>"##
    )
}

/// Renders the Procedures HTML page (`GET /community/procedures`).
/// Uses `data-page="community-home"` so `editor.js` mounts `bindProcedures()`.
pub async fn procedures_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /procedures",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let body = home_shell_body(&session);
    let html = render_work_home_shell(
        &state,
        &headers,
        &session,
        "절차서",
        "community-home",
        "procedures",
        &body,
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders the Automations HTML page (`GET /community/automations`).
/// Uses `data-page="community-home"` so `editor.js` mounts `bindAutomations()`.
pub async fn automations_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /automations",
        true,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let body = home_shell_body(&session);
    let html = render_work_home_shell(
        &state,
        &headers,
        &session,
        "자동 작업",
        "community-home",
        "automations",
        &body,
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

/// Renders the Admin Automations overview HTML page (`GET /community/admin/community/automations`).
/// Enforces `role:Admin` + fresh reauthentication via `require_community`.
pub async fn admin_automations_page(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /admin/community/automations",
        true,
        false,
        Some("community/admin/community/automations"),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    #[derive(FromRow)]
    struct AdminRow {
        id: Uuid,
        name: String,
        is_enabled: bool,
        owner: String,
        last_result: Option<String>,
    }
    let rows = sqlx::query_as::<_, AdminRow>(
        "SELECT a.public_id AS id, a.name, a.is_enabled, \
                COALESCE(u.display_name, u.username) AS owner, \
                (SELECT r.status FROM community.automation_runs r \
                  WHERE r.automation_id = a.id AND NOT r.dry_run \
                  ORDER BY r.id DESC LIMIT 1) AS last_result \
           FROM community.automations a \
           JOIN public.users u ON u.id = a.owner_user_id \
          WHERE a.deleted_at IS NULL \
          ORDER BY a.id \
          LIMIT 100",
    )
    .fetch_all(state.db.pool())
    .await
    .unwrap_or_default();

    let mut tbody = String::new();
    for r in &rows {
        let state_label = if r.is_enabled { "켜짐" } else { "꺼짐" };
        let res_label = match r.last_result.as_deref() {
            Some("ok") => "완료",
            Some("partial") => "일부 완료",
            Some("denied") => "권한 확인 필요",
            Some("failed") => "실패",
            _ => "—",
        };
        let _ = writeln!(
            tbody,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
            escape_html(&r.name),
            escape_html(&r.owner),
            state_label,
            res_label,
            escape_html(&r.id.to_string()),
        );
    }
    let empty_note = if rows.is_empty() {
        r#"<p class="muted">등록된 자동 작업이 없습니다.</p>"#
    } else {
        ""
    };

    let body = format!(
        r##"    <header class="page-head">
      <div class="page-head__text">
        <h1 class="page-head__title">자동 작업 관리</h1>
        <p class="page-head__sub">사내 자동 작업 현황을 확인합니다. 원본 문서 제목이나 본문은 노출되지 않습니다.</p>
      </div>
    </header>
    <p id="msg" class="msg" role="alert" aria-live="polite"></p>
    <div class="table-wrap">
      <table class="files">
        <thead>
          <tr><th scope="col">작업 이름</th><th scope="col">소유자</th><th scope="col">상태</th><th scope="col">최근 결과</th><th scope="col">식별자</th></tr>
        </thead>
        <tbody>{tbody}</tbody>
      </table>
    </div>
    {empty_note}"##
    );

    let html = render_work_home_shell(
        &state,
        &headers,
        &session,
        "자동 작업 관리",
        "admin-automations",
        "automations",
        &body,
    )
    .await;
    no_store_html(StatusCode::OK, html)
}

// ─── Procedures JSON Endpoint (procedures_list.php) ───────────────────────────

#[derive(Debug, Deserialize)]
pub struct ProceduresListQuery {
    pub verify: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
}

/// Lists readable procedure pages (`GET /community/api/procedures`).
/// Uses `community_search_pages_where` (no admin bypass) and excludes anonymous boards.
pub async fn procedures_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<ProceduresListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/procedures",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let verify: String = query
        .verify
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .chars()
        .take(20)
        .collect();
    let q_raw: String = query
        .q
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .chars()
        .take(100)
        .collect();
    let page = query.page.unwrap_or(1).clamp(1, 100_000);
    let offset = (page - 1) * 20;

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let verify_state_expr = "CASE WHEN p.verified_at IS NULL THEN 'none' \
                             WHEN p.verify_expires_at <= now() THEN 'expired' \
                             ELSE 'verified' END";
    let mut qb: QueryBuilder<'_, Postgres> = QueryBuilder::new(format!(
        "SELECT p.public_id, p.form_anonymous, p.title, p.icon, p.updated_at, \
                s.kind AS space_kind, s.name AS space_name, \
                COALESCE(owner.display_name, owner.username, author.display_name, author.username, '') AS owner_name, \
                {verify_state_expr} AS verify_state \
           FROM community.pages p \
           JOIN community.spaces s ON s.id = p.space_id \
           LEFT JOIN public.users owner ON owner.id = s.owner_user_id \
           LEFT JOIN public.users author ON author.id = p.author_id \
           LEFT JOIN community.spaces pb ON pb.id = p.published_board_id "
    ));
    push_share_rank_join(&mut qb, effective_share_viewer_id(&session.user));
    qb.push(" WHERE p.deleted_at IS NULL AND p.page_kind = 'procedure' AND NOT ");
    qb.push(community_anon_page_sql());
    qb.push(" AND ");
    community_search_pages_where(&mut qb, &session.user, &perms);
    if matches!(verify.as_str(), "verified" | "expired" | "none") {
        qb.push(format!(" AND ({verify_state_expr}) = "));
        qb.push_bind(verify);
    }
    if !q_raw.is_empty() {
        qb.push(" AND p.title ILIKE ");
        qb.push_bind(like_pattern(&q_raw));
        qb.push(" ESCAPE '#'");
    }
    qb.push(" ORDER BY p.updated_at DESC, p.id DESC LIMIT 20 OFFSET ");
    qb.push_bind(offset);

    #[derive(FromRow)]
    struct ProcRow {
        public_id: Uuid,
        form_anonymous: Option<bool>,
        title: String,
        icon: Option<String>,
        updated_at: DateTime<Utc>,
        space_kind: String,
        space_name: String,
        owner_name: String,
        verify_state: String,
    }
    let rows = match qb.build_query_as::<ProcRow>().fetch_all(pool).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let auth_user = to_auth_user(&session.user);
    let mut items = Vec::with_capacity(rows.len());
    for mut r in rows {
        if r.form_anonymous == Some(true) && r.space_kind != "personal" {
            let hide = match community_page_row_nodoc(pool, r.public_id, &session.user).await {
                Ok(Some(pr)) => match pr.db_row_page_public_id {
                    Some(db_pu) => match community_page_row_nodoc(pool, db_pu, &session.user).await {
                        Ok(Some(dbp)) => !can_see_form_identity(&auth_user, &to_auth_page_row(&dbp)),
                        _ => true,
                    },
                    None => true,
                },
                _ => true,
            };
            if hide {
                r.owner_name = "익명 응답".to_string();
            }
        }
        items.push(json!({
            "id": r.public_id,
            "title": r.title,
            "icon": r.icon,
            "space": {
                "kind": r.space_kind,
                "name": r.space_name,
            },
            "owner": {
                "name": r.owner_name,
            },
            "verify_state": r.verify_state,
            "page_kind": "procedure",
            "updated_at": r.updated_at,
        }));
    }

    (
        StatusCode::OK,
        Json(json!({
            "pages": items,
            "page": page,
        })),
    )
        .into_response()
}

// ─── Automations API Endpoints ───────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct AutomationsListQuery {
    pub after: Option<String>,
}

fn parse_after_cursor(raw: Option<&str>) -> Result<i64, Response> {
    let s = raw.map(str::trim).unwrap_or("");
    if s.is_empty() {
        return Ok(0);
    }
    if s.len() > 18 || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad_req("잘못된 요청입니다"));
    }
    s.parse::<i64>().map_err(|_| bad_req("잘못된 요청입니다"))
}

/// Lists the signed-in user's automations with cursor pagination (`GET /community/api/automations`).
pub async fn automations_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<AutomationsListQuery>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/automations",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let after = match parse_after_cursor(query.after.as_deref()) {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    let sql = format!(
        "{AUTOMATION_SELECT_SQL} \
         WHERE a.owner_user_id = $1 AND a.deleted_at IS NULL AND a.id > $2 \
         ORDER BY a.id LIMIT 101"
    );
    let mut rows = match sqlx::query_as::<_, DbAutomationRow>(&sql)
        .bind(session.user.id)
        .bind(after)
        .fetch_all(state.db.pool())
        .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let has_more = rows.len() > 100;
    if has_more {
        rows.pop();
    }
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.to_string())
    } else {
        None
    };
    let out: Vec<Value> = rows.iter().map(DbAutomationRow::out_json).collect();

    (
        StatusCode::OK,
        Json(json!({
            "automations": out,
            "next_cursor": next_cursor,
        })),
    )
        .into_response()
}

/// Gets a single owned automation (`GET /community/api/automations/{id}`).
pub async fn automations_get(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/automations/{id}",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let row = match fetch_owned_automation(state.db.pool(), auto_uuid, &session.user).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    (
        StatusCode::OK,
        Json(json!({ "automation": row.out_json() })),
    )
        .into_response()
}

fn save_err_response(reason: &str) -> Response {
    let status = if matches!(reason, "scope_denied" | "scope_owner_required") {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::BAD_REQUEST
    };
    (
        status,
        Json(json!({
            "error": "자동 작업 설정을 확인하세요.",
            "reason": reason,
        })),
    )
        .into_response()
}

async fn save_automation_common(
    state: CommunityState,
    ctx: RequestContext,
    session: SessionUser,
    existing_uuid: Option<Uuid>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(Value::Object(mut body_map))) = body else {
        return bad_req("잘못된 요청입니다");
    };

    let enabled: Option<bool> = match body_map.remove("is_enabled") {
        None => None,
        Some(Value::Bool(b)) => Some(b),
        Some(_) => return bad_req("잘못된 요청입니다"),
    };

    let pool = state.db.pool();
    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query("SELECT pg_advisory_xact_lock(9401, $1)")
        .bind(session.user.id as i32)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let old = if let Some(uuid) = existing_uuid {
        let initial = match fetch_owned_automation(pool, uuid, &session.user).await {
            Ok(r) => r,
            Err(resp) => {
                let _ = tx.rollback().await;
                return resp;
            }
        };
        if sqlx::query("SELECT id FROM community.automations WHERE id = $1 FOR UPDATE")
            .bind(initial.id)
            .execute(&mut *tx)
            .await
            .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        let reloaded = match fetch_automation_row(&mut *tx, uuid).await {
            Ok(Some(r))
                if decide_automation_manage(&to_auth_user(&session.user), &r.to_auth()).0 =>
            {
                r
            }
            Ok(_) => {
                let _ = tx.rollback().await;
                return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
            }
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        Some(reloaded)
    } else {
        None
    };

    let rule_val = if let Some(ref old_row) = old {
        let mut merged = match old_row.rule_json() {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        for (k, v) in body_map {
            merged.insert(k, v);
        }
        Value::Object(merged)
    } else {
        Value::Object(body_map)
    };

    if let Err(reason) = validate_automation_rule(&rule_val) {
        let _ = tx.rollback().await;
        return save_err_response(reason);
    }

    let (page_id, space_id) =
        match validate_automation_scope(pool, &rule_val, &session.user, &perms, true).await {
            Ok(pair) => pair,
            Err(reason) => {
                let _ = tx.rollback().await;
                return save_err_response(reason);
            }
        };

    let changed = match &old {
        None => true,
        Some(o) => rule_val != o.rule_json(),
    };
    let kind = rule_val.get("kind").and_then(Value::as_str).unwrap_or("");
    let name = rule_val.get("name").and_then(Value::as_str).unwrap_or("");
    let trigger = rule_val.get("trigger").cloned().unwrap_or_else(|| json!({}));
    let actions = rule_val.get("actions").cloned().unwrap_or_else(|| json!([]));
    let press_scope = rule_val
        .get("press_scope")
        .and_then(Value::as_str)
        .map(str::to_string);

    if enabled == Some(true) && !matches!(kind, "on_status" | "due_reminder") {
        let dry_ok = match &old {
            None => false,
            Some(o) => {
                !changed
                    && o.last_dry_run_at
                        .is_some_and(|ldr| o.updated_at <= ldr)
            }
        };
        if !dry_ok {
            let _ = tx.rollback().await;
            return save_err_response("dry_run_required");
        }
    }

    if enabled == Some(true) && old.as_ref().is_none_or(|o| !o.is_enabled) {
        let n: i64 = match sqlx::query_scalar(
            "SELECT count(*)::bigint FROM community.automations \
              WHERE owner_user_id = $1 AND is_enabled AND deleted_at IS NULL",
        )
        .bind(session.user.id)
        .fetch_one(&mut *tx)
        .await
        {
            Ok(c) => c,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        if n >= MAX_ENABLED_AUTOMATIONS {
            let _ = tx.rollback().await;
            return save_err_response("enabled_limit");
        }
    }

    let next_enabled = enabled.unwrap_or_else(|| {
        if changed {
            false
        } else {
            old.as_ref().is_some_and(|o| o.is_enabled)
        }
    });

    let target_uuid = old.as_ref().map_or_else(Uuid::new_v4, |o| o.public_id);
    if old.is_none() {
        if sqlx::query(
            "INSERT INTO community.automations \
                 (public_id, owner_user_id, kind, name, scope_page_id, scope_space_id, \
                  trigger, actions, press_scope, is_enabled) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(target_uuid)
        .bind(session.user.id)
        .bind(kind)
        .bind(name)
        .bind(page_id)
        .bind(space_id)
        .bind(&trigger)
        .bind(&actions)
        .bind(&press_scope)
        .bind(next_enabled)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
    } else if sqlx::query(
        "UPDATE community.automations \
            SET kind = $1, name = $2, scope_page_id = $3, scope_space_id = $4, \
                trigger = $5, actions = $6, press_scope = $7, is_enabled = $8, \
                updated_at = CASE WHEN $9 THEN clock_timestamp() ELSE updated_at END, \
                last_dry_run_at = CASE WHEN $9 THEN NULL ELSE last_dry_run_at END \
          WHERE public_id = $10 AND owner_user_id = $11 AND deleted_at IS NULL",
    )
    .bind(kind)
    .bind(name)
    .bind(page_id)
    .bind(space_id)
    .bind(&trigger)
    .bind(&actions)
    .bind(&press_scope)
    .bind(next_enabled)
    .bind(changed)
    .bind(target_uuid)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    let saved = match fetch_automation_row(&mut *tx, target_uuid).await {
        Ok(Some(r)) => r,
        _ => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "automation.save",
        Some("automation"),
        Some(saved.id),
        Some(&target_title_30(&saved.name)),
        "allow",
        None,
        None,
        "자동 작업 저장",
    )
    .await;

    let status_code = if old.is_none() {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    (
        status_code,
        Json(json!({ "automation": saved.out_json() })),
    )
        .into_response()
}

/// Creates a new automation rule (`POST /community/api/automations`).
pub async fn automations_create(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/automations",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    save_automation_common(state, ctx, session, None, body).await
}

/// Updates an existing owned automation rule (`PATCH /community/api/automations/{id}`).
pub async fn automations_update(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "PATCH /api/automations/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    save_automation_common(state, ctx, session, Some(auto_uuid), body).await
}

/// Soft-deletes an owned automation rule (`DELETE /community/api/automations/{id}`).
/// Note: `tbox_app` has no `DELETE` privilege on `community.automations`, so this updates `deleted_at`.
pub async fn automations_delete(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "DELETE /api/automations/{id}",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let row = match fetch_owned_automation(pool, auto_uuid, &session.user).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    if sqlx::query(
        "UPDATE community.automations \
            SET is_enabled = false, deleted_at = now(), updated_at = now() \
          WHERE id = $1 AND owner_user_id = $2",
    )
    .bind(row.id)
    .bind(session.user.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "automation.delete",
        Some("automation"),
        Some(row.id),
        Some(&target_title_30(&row.name)),
        "allow",
        None,
        None,
        "자동 작업 삭제",
    )
    .await;

    (StatusCode::OK, Json(json!({ "deleted": true }))).into_response()
}

/// Runs a non-mutating dry-run preview of an owned automation (`POST /community/api/automations/{id}/dry-run`).
pub async fn automations_dry_run(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/automations/{id}/dry-run",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let row = match fetch_owned_automation(state.db.pool(), auto_uuid, &session.user).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    match execute_automation(
        &state,
        &ctx,
        &row,
        session.user.id,
        true,
        None,
        None,
        None,
        Some(&session),
        None,
        None,
        None,
    )
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(ExecError::Rule(reason)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "시험 실행하지 못했습니다.", "reason": reason })),
        )
            .into_response(),
        Err(ExecError::Db) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Executes a button automation on its bound page (`POST /community/api/automations/{id}/run`).
pub async fn automations_run(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/automations/{id}/run",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let Ok(Json(Value::Object(body_map))) = body else {
        return bad_req("잘못된 요청입니다");
    };

    let pool = state.db.pool();
    let Some(r) = (match fetch_automation_row(pool, auto_uuid).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    if r.deleted_at.is_some() || !r.is_enabled || r.kind != "button" {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if body_map.len() != 1 {
        return bad_req("잘못된 요청입니다");
    }
    let Some(req_page_uuid) = body_map
        .get("page_id")
        .and_then(Value::as_str)
        .and_then(parse_uuid_str)
    else {
        return bad_req("잘못된 요청입니다");
    };
    if Some(req_page_uuid) != r.scope_page_uuid {
        return bad_req("잘못된 요청입니다");
    }

    let Some(scope_uuid) = r.scope_page_uuid else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let Some(page) = (match community_page_row_nodoc(pool, scope_uuid, &session.user).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let perms = match load_user_permissions(pool, &session.user.role).await {
        Ok(p) => p,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };
    let auth_user = to_auth_user(&session.user);
    let auth_page = to_auth_page_row(&page);
    if !decide_page_read(&auth_user, &auth_page, &perms).0 {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }
    let can_press = if r.press_scope.as_deref() == Some("owner") {
        r.owner_user_id == session.user.id
    } else {
        decide_page_change(&auth_user, &auth_page, &perms).0
    };
    if !can_press {
        return json_err(StatusCode::FORBIDDEN, MSG_FORBIDDEN);
    }

    match execute_automation(
        &state,
        &ctx,
        &r,
        session.user.id,
        false,
        None,
        None,
        None,
        Some(&session),
        None,
        None,
        Some("button"),
    )
    .await
    {
        Ok(val) => (StatusCode::OK, Json(val)).into_response(),
        Err(ExecError::Rule(reason)) => {
            let status = if reason == "duplicate_press" {
                StatusCode::CONFLICT
            } else {
                StatusCode::NOT_FOUND
            };
            (
                status,
                Json(json!({ "error": "실행하지 못했습니다.", "reason": reason })),
            )
                .into_response()
        }
        Err(ExecError::Db) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }
}

/// Lists execution runs for an owned automation (`GET /community/api/automations/{id}/runs`).
pub async fn automations_runs(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.read",
        "GET /api/automations/{id}/runs",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    let pool = state.db.pool();
    let row = match fetch_owned_automation(pool, auto_uuid, &session.user).await {
        Ok(r) => r,
        Err(resp) => return resp,
    };

    #[derive(FromRow)]
    struct RunRow {
        public_id: Uuid,
        status: String,
        dry_run: bool,
        started_at: DateTime<Utc>,
        finished_at: DateTime<Utc>,
        steps: Value,
        undone_at: Option<DateTime<Utc>>,
    }
    let rows = match sqlx::query_as::<_, RunRow>(
        "SELECT public_id, status, dry_run, started_at, finished_at, steps, undone_at \
           FROM community.automation_runs \
          WHERE automation_id = $1 \
          ORDER BY started_at DESC, id DESC \
          LIMIT 50",
    )
    .bind(row.id)
    .fetch_all(pool)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let runs: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.public_id,
                "status": r.status,
                "dry_run": r.dry_run,
                "started_at": r.started_at,
                "finished_at": r.finished_at,
                "steps": r.steps,
                "undone_at": r.undone_at,
            })
        })
        .collect();

    (StatusCode::OK, Json(json!({ "runs": runs }))).into_response()
}

/// Undoes an automation run within the 7-day TTL (`POST /community/api/automation-runs/{id}/undo`).
/// Soft-deletes unmodified pages, retracts generated notifications, and marks `undone_at` / `undone_by`.
pub async fn automation_runs_undo(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "community.write",
        "POST /api/automation-runs/{id}/undo",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(run_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let mut tx = match pool.begin().await {
        Ok(t) => t,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    #[derive(FromRow)]
    struct DbRunRow {
        id: i64,
        public_id: Uuid,
        run_by: i64,
        dry_run: bool,
        started_at: DateTime<Utc>,
        created_page_ids: Vec<i64>,
        notification_ids: Vec<i64>,
        undone_at: Option<DateTime<Utc>>,
    }
    let Some(run) = (match sqlx::query_as::<_, DbRunRow>(
        "SELECT id, public_id, run_by, dry_run, started_at, created_page_ids, \
                notification_ids, undone_at \
           FROM community.automation_runs \
          WHERE public_id = $1 FOR UPDATE",
    )
    .bind(run_uuid)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let auth_user = to_auth_user(&session.user);
    let auth_run = AutomationRunRow {
        id: run.id,
        run_by: run.run_by,
    };
    if !decide_automation_undo(&auth_user, &auth_run).0 {
        let _ = tx.rollback().await;
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if run.dry_run
        || run.undone_at.is_some()
        || run.started_at < Utc::now() - Duration::days(UNDO_TTL_DAYS)
    {
        let _ = tx.rollback().await;
        return bad_req("잘못된 요청입니다");
    }

    let mut skipped: Vec<Value> = Vec::new();
    let mut deleted: Vec<Uuid> = Vec::new();

    for page_id in &run.created_page_ids {
        let page_uuid: Option<Uuid> = match sqlx::query_scalar(
            "SELECT public_id FROM community.pages WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(*page_id)
        .fetch_optional(&mut *tx)
        .await
        {
            Ok(u) => u,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let Some(page_uuid) = page_uuid else {
            continue;
        };

        let branch = match subtree_live_ids(&mut *tx, *page_id).await {
            Ok(b) => b,
            Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
        };
        let mut allow = true;
        for child_id in &branch {
            let child = match community_page_row_by_id(
                &mut *tx,
                *child_id,
                &session.user,
                false,
                false,
                true,
            )
            .await
            {
                Ok(Some(c)) => c,
                _ => {
                    allow = false;
                    break;
                }
            };
            let changed: Option<i32> = match sqlx::query_scalar(
                "SELECT 1 FROM community.page_versions \
                  WHERE page_id = $1 AND edited_by <> $2 AND edited_at >= $3 \
                  LIMIT 1",
            )
            .bind(*child_id)
            .bind(session.user.id)
            .bind(run.started_at)
            .fetch_optional(&mut *tx)
            .await
            {
                Ok(v) => v,
                Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
            };
            if !decide_page_manage(&auth_user, &to_auth_page_row(&child)).0
                || changed.is_some()
                || child.last_edited_by != Some(session.user.id)
                || child.author_id != Some(session.user.id)
            {
                allow = false;
                break;
            }
        }
        if !allow {
            skipped.push(json!({
                "id": page_uuid,
                "reason": "edited_or_permission_changed",
            }));
            continue;
        }

        if sqlx::query(
            "UPDATE community.pages \
                SET deleted_at = now(), deleted_by = $1, purge_after = now() + interval '30 days' \
              WHERE id = ANY($2) AND deleted_at IS NULL",
        )
        .bind(session.user.id)
        .bind(&branch)
        .execute(&mut *tx)
        .await
        .is_err()
        {
            return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
        }
        deleted.push(page_uuid);
    }

    if !run.notification_ids.is_empty()
        && sqlx::query(
            "UPDATE community.notifications SET retracted_at = now() WHERE id = ANY($1)",
        )
        .bind(&run.notification_ids)
        .execute(&mut *tx)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if sqlx::query(
        "UPDATE community.automation_runs SET undone_at = now(), undone_by = $1 WHERE id = $2",
    )
    .bind(session.user.id)
    .bind(run.id)
    .execute(&mut *tx)
    .await
    .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    if tx.commit().await.is_err() {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "automation.undo",
        Some("automation_run"),
        Some(run.id),
        None,
        "allow",
        None,
        Some(&json!({ "run_id": run.public_id })),
        "자동 작업 실행 되돌리기",
    )
    .await;

    (
        StatusCode::OK,
        Json(json!({
            "undone": true,
            "deleted_pages": deleted,
            "skipped": skipped,
        })),
    )
        .into_response()
}

// ─── Admin Automations Endpoints (automations_admin.php) ─────────────────────

/// Lists all active automations for administrators without exposing sources or bodies
/// (`GET /community/api/admin/automations`).
pub async fn automations_admin_list(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    Query(query): Query<AutomationsListQuery>,
) -> Response {
    let _session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /api/admin/automations",
        false,
        false,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let after = match parse_after_cursor(query.after.as_deref()) {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    #[derive(FromRow)]
    struct AdminItem {
        cursor_id: i64,
        id: Uuid,
        name: String,
        is_enabled: bool,
        owner: String,
        last_result: Option<String>,
    }
    let mut rows = match sqlx::query_as::<_, AdminItem>(
        "SELECT a.id AS cursor_id, a.public_id AS id, a.name, a.is_enabled, \
                COALESCE(u.display_name, u.username) AS owner, \
                (SELECT r.status FROM community.automation_runs r \
                  WHERE r.automation_id = a.id AND NOT r.dry_run \
                  ORDER BY r.id DESC LIMIT 1) AS last_result \
           FROM community.automations a \
           JOIN public.users u ON u.id = a.owner_user_id \
          WHERE a.deleted_at IS NULL AND a.id > $1 \
          ORDER BY a.id LIMIT 101",
    )
    .bind(after)
    .fetch_all(state.db.pool())
    .await
    {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    };

    let has_more = rows.len() > 100;
    if has_more {
        rows.pop();
    }
    let next_cursor = if has_more {
        rows.last().map(|r| r.cursor_id.to_string())
    } else {
        None
    };

    let list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "is_enabled": r.is_enabled,
                "owner": r.owner,
                "last_result": r.last_result,
            })
        })
        .collect();

    (
        StatusCode::OK,
        Json(json!({
            "automations": list,
            "next_cursor": next_cursor,
        })),
    )
        .into_response()
}

/// Disables any non-deleted automation as Admin (`POST /community/api/admin/automations/{id}/disable`).
pub async fn automations_admin_disable(
    State(state): State<CommunityState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(id_str): AxumPath<String>,
) -> Response {
    let session = match require_community(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "POST /api/admin/automations/{id}/disable",
        false,
        true,
        None,
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };

    let Some(auto_uuid) = parse_uuid_str(&id_str) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };

    let pool = state.db.pool();
    let Some(r) = (match fetch_automation_row(pool, auto_uuid).await {
        Ok(r) => r,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류"),
    }) else {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    };
    if r.deleted_at.is_some() {
        return json_err(StatusCode::NOT_FOUND, MSG_NOT_FOUND);
    }

    if sqlx::query("UPDATE community.automations SET is_enabled = false WHERE id = $1")
        .bind(r.id)
        .execute(pool)
        .await
        .is_err()
    {
        return json_err(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류");
    }

    audit_community(
        &state,
        &ctx,
        Some(&session.user),
        "automation.delete",
        Some("automation"),
        Some(r.id),
        Some(&target_title_30(&r.name)),
        "allow",
        None,
        None,
        "관리자 자동 작업 비활성화",
    )
    .await;

    (StatusCode::OK, Json(json!({ "disabled": true }))).into_response()
}
