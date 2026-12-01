use chrono::{DateTime, Utc};
use moa_core::authz::{
    access_level_rank, can_admin, can_community_write, is_valid_role, PermissionSpec,
    LEVEL_PRIVATE, ROLE_ADMIN, ROLE_MANAGER,
};
use serde::{Deserialize, Serialize};

use crate::anon::community_page_is_anon;

// ─── Authorization Result Codes (CommunityAuthz.php) ─────────────────────────

pub const CODE_OWNER: &str = "owner";
pub const CODE_ADMIN_ALL: &str = "admin_all";
pub const CODE_NOT_OWNER: &str = "not_owner";
pub const CODE_NOT_FOUND: &str = "not_found";
pub const CODE_ROLE_NOT_PERMITTED: &str = "role_not_permitted";

pub const CODE_SAME_TEAM: &str = "same_team";
pub const CODE_MATRIX: &str = "matrix";
pub const CODE_TEAM_MEMBER: &str = "team_member";
pub const CODE_NOT_MEMBER: &str = "not_member";

pub const CODE_SHARED: &str = "shared";
pub const CODE_SHARED_EDIT: &str = "shared_edit";
pub const CODE_TEAM_SCOPE: &str = "team_scope";
pub const CODE_SPACE_GOVERNED: &str = "space_governed";
pub const CODE_TARGET_NOT_PERMITTED: &str = "target_not_permitted";

pub const CODE_BOARD: &str = "board";
pub const CODE_BOARD_MODERATOR: &str = "board_moderator";
pub const CODE_NOT_AUTHOR: &str = "not_author";
pub const CODE_BOARD_INACTIVE: &str = "board_inactive";

pub const CODE_ANON_BOARD: &str = "anon_board";
pub const CODE_NOT_CAFE: &str = "not_cafe";
pub const CODE_OWN_TARGET: &str = "own_target";
pub const CODE_NOT_ANON_BOARD: &str = "not_anon_board";
pub const CODE_REAUTH: &str = "reauth_required";

pub const CODE_WIDER_THAN_PARENT: &str = "wider_than_parent";
pub const CODE_CHILDREN_WIDER: &str = "children_wider";
pub const CODE_CYCLE: &str = "cycle";
pub const CODE_DEPTH_EXCEEDED: &str = "depth_exceeded";

pub const CODE_CAN_EDIT: &str = "can_edit";
pub const CODE_INACTIVE: &str = "inactive";
pub const CODE_NOT_WRITER: &str = "not_writer";
pub const CODE_ASSIGNEE_CANNOT_EDIT: &str = "assignee_cannot_edit";
pub const CODE_PROJECT_NOT_READABLE: &str = "project_not_readable";
pub const CODE_NOT_PROJECT: &str = "not_project";

pub const CODE_PRIVILEGED_ONLY: &str = "privileged_only";
pub const CODE_NOT_ALLOWED: &str = "not_allowed";
pub const CODE_INVALID_TARGET: &str = "invalid_target";
pub const CODE_ALL_TEAMS: &str = "all_teams";
pub const CODE_TEAM_MISMATCH: &str = "team_mismatch";

pub const SHARE_LEVELS: [&str; 2] = ["view", "edit"];
pub const BOARD_KINDS: [&str; 4] = ["notice", "discussion", "qa", "anonymous"];
pub const VISIBILITIES: [&str; 3] = ["private", "team", "internal"];
pub const TEMPLATE_SCOPES: [&str; 4] = ["personal", "team", "site", "database"];
pub const MAX_DEPTH: i32 = 8;

pub const MSG_BAD_REQUEST: &str = "요청이 올바르지 않습니다";
pub const MSG_FORBIDDEN: &str = "권한이 없습니다";
pub const MSG_NOT_FOUND: &str = "찾을 수 없습니다";
pub const MSG_REAUTH_REQUIRED: &str = "관리 기능을 쓰려면 비밀번호를 다시 확인해야 합니다";

/// Exact Korean error message mapping for CommunityAuthz denial codes.
pub fn authz_error_message(code: &str) -> &'static str {
    match code {
        CODE_NOT_FOUND => MSG_NOT_FOUND,
        CODE_REAUTH => MSG_REAUTH_REQUIRED,
        CODE_BOARD_INACTIVE => "보관 중인 게시판에는 글을 쓸 수 없습니다",
        CODE_ANON_BOARD => "익명게시판에는 개인 페이지를 게시할 수 없어요 — 익명게시판에서 새 글을 쓰세요",
        CODE_NOT_CAFE => "카페 게시판의 글과 댓글만 신고할 수 있어요",
        CODE_OWN_TARGET => "내가 쓴 글이나 댓글은 신고할 수 없어요",
        CODE_NOT_ANON_BOARD => "익명게시판 글이 아닙니다",
        CODE_CYCLE => "자기 자신이나 자기 하위 페이지 아래로는 옮길 수 없습니다",
        CODE_DEPTH_EXCEEDED => "페이지는 8 단계까지만 겹칠 수 있습니다",
        CODE_WIDER_THAN_PARENT => "옮기려는 페이지가 새 상위 페이지보다 넓게 열려 있습니다",
        CODE_CHILDREN_WIDER => "하위 페이지에 더 넓은 공개 범위가 있습니다",
        CODE_SPACE_GOVERNED => "팀 공간의 페이지는 공간 등급을 따릅니다",
        CODE_TEAM_SCOPE => "팀 공간의 페이지만 팀 템플릿이 됩니다",
        _ => MSG_FORBIDDEN,
    }
}

// ─── Domain Row Types ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthUser {
    pub id: i64,
    pub role: String,
    pub team_id: Option<i64>,
    pub is_active: bool,
    pub reauth_fresh: bool,
}

impl From<&moa_db::models::UserRow> for AuthUser {
    fn from(u: &moa_db::models::UserRow) -> Self {
        Self {
            id: u.id,
            role: u.role.clone(),
            team_id: u.team_id,
            is_active: u.is_active,
            reauth_fresh: false,
        }
    }
}

impl From<&moa_db::auth::SessionUser> for AuthUser {
    fn from(s: &moa_db::auth::SessionUser) -> Self {
        Self {
            id: s.user.id,
            role: s.user.role.clone(),
            team_id: s.user.team_id,
            is_active: s.user.is_active,
            reauth_fresh: s.reauth_fresh,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardRow {
    pub id: Option<i64>,
    pub kind: String,
    pub access_level: String,
    pub team_id: Option<i64>,
    pub is_active: bool,
    pub board_kind: String,
    pub area: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageRow {
    pub id: i64,
    pub space_id: i64,
    pub space_kind: String,
    pub space_owner_user_id: Option<i64>,
    pub space_team_id: Option<i64>,
    pub space_owner_team_id: Option<i64>,
    pub space_access_level: Option<String>,
    pub space_is_active: bool,
    pub space_board_kind: String,
    pub space_area: String,

    pub author_id: Option<i64>,
    pub visibility: String,
    pub published_from: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub published_board_id: Option<i64>,
    pub pub_kind: Option<String>,
    pub pub_access_level: Option<String>,
    pub pub_team_id: Option<i64>,
    pub pub_is_active: bool,
    pub pub_board_kind: Option<String>,
    pub pub_area: Option<String>,

    pub deleted_at: Option<DateTime<Utc>>,
    pub hidden_at: Option<DateTime<Utc>>,
    pub purged_at: Option<DateTime<Utc>>,

    pub share_level: Option<String>,
    pub share_user_id: Option<i64>,

    pub database_id: Option<i64>,
    pub dbself_public_id: Option<String>,
    pub dbself_purpose: Option<String>,

    pub form_view_id: Option<String>,
    pub form_direct_share: bool,
    pub web_publish_allowed: bool,

    pub ai_excluded: bool,
    pub ai_allowed_version: Option<i64>,
    pub doc_version: i64,

    // Tree-move metadata populated by recursive CTE (`community_move_shape`)
    pub subtree_height: i32,
    pub subtree_widest: Option<String>,
    pub depth: i32,
    pub ancestor_ids: Vec<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupRow {
    pub id: i64,
    pub created_by: i64,
    pub manager_team_id: Option<i64>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub is_member: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormViewRow {
    pub view_type: String,
    pub open: bool,
    pub audience: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommentRow {
    pub id: i64,
    pub page_id: i64,
    pub author_id: i64,
    pub parent_comment_id: Option<i64>,
    pub deleted_at: Option<DateTime<Utc>>,
    pub hidden_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SuggestionRow {
    pub id: i64,
    pub author_id: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortfolioRow {
    pub id: i64,
    pub deleted_at: Option<DateTime<Utc>>,
    pub space_kind: String,
    pub space_team_id: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateRow {
    pub id: i64,
    pub scope: String,
    pub owner_user_id: Option<i64>,
    pub team_id: Option<i64>,
    pub created_by: Option<i64>,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutomationRuleRow {
    pub id: i64,
    pub owner_user_id: i64,
    pub deleted_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutomationRunRow {
    pub id: i64,
    pub run_by: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileRefMeta {
    pub access_level: String,
    pub team_id: Option<i64>,
    pub uploaded_by: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudienceSpec {
    pub level: String,
    pub team_id: Option<i64>,
    pub owner_id: Option<i64>,
}

// ─── Role Helpers (Delegating to moa_core::authz) ────────────────────────────

fn is_manager_plus(role: &str) -> bool {
    role == ROLE_ADMIN || role == ROLE_MANAGER
}

fn decide_tbox_read(
    u: &AuthUser,
    perms: &[PermissionSpec],
    access_level: &str,
    team_id: Option<i64>,
) -> (bool, &'static str) {
    if access_level == LEVEL_PRIVATE {
        return if can_admin(&u.role) {
            (true, "admin_override")
        } else {
            (false, CODE_ROLE_NOT_PERMITTED)
        };
    }
    let perm_read = perms
        .iter()
        .find(|p| p.access_level == access_level)
        .is_some_and(|p| p.can_read);
    if !perm_read {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if access_level != "team" {
        return (true, CODE_MATRIX);
    }
    if can_admin(&u.role) {
        return (true, CODE_ALL_TEAMS);
    }
    if u.team_id.is_some() && u.team_id == team_id {
        return (true, CODE_SAME_TEAM);
    }
    (false, CODE_TEAM_MISMATCH)
}

fn is_team_member(u: &AuthUser, team_id: Option<i64>) -> bool {
    match (u.team_id, team_id) {
        (Some(mine), Some(theirs)) => mine == theirs,
        _ => false,
    }
}

fn is_owner(u: &AuthUser, row: &PageRow) -> bool {
    row.space_owner_user_id == Some(u.id)
}

fn is_author(u: &AuthUser, author_id: Option<i64>) -> bool {
    author_id == Some(u.id)
}

// ─── Share Group Authorization (Stage 12) ────────────────────────────────────

pub fn decide_group_read(u: &AuthUser, g: &GroupRow) -> bool {
    g.deleted_at.is_none()
        && (can_admin(&u.role) || g.created_by == u.id || g.is_member)
}

pub fn decide_group_manage(u: &AuthUser, g: &GroupRow) -> bool {
    g.deleted_at.is_none() && (can_admin(&u.role) || g.created_by == u.id)
}

pub fn decide_group_member(u: &AuthUser, g: &GroupRow, target: &AuthUser) -> bool {
    if !decide_group_manage(u, g) || !target.is_active {
        return false;
    }
    if can_admin(&u.role) {
        return true;
    }
    is_manager_plus(&u.role)
        && (target.id == u.id
            || (u.team_id.is_some()
                && target.team_id == u.team_id
                && g.manager_team_id == u.team_id))
}

// ─── Web Publish & Export & Forms ────────────────────────────────────────────

pub fn decide_web_publish(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if !row.web_publish_allowed {
        return (false, CODE_NOT_ALLOWED);
    }
    if row.space_kind == "board" || row.database_id.is_some() {
        return (false, CODE_INVALID_TARGET);
    }
    decide_page_manage(u, row)
}

pub fn decide_page_export(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (allowed, reason) = decide_page_read(u, row, perms);
    if !allowed {
        return (false, reason);
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if matches!(reason, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        return (false, CODE_PRIVILEGED_ONLY);
    }
    (true, reason)
}

pub fn decide_form_submit(
    u: &AuthUser,
    db_page: &PageRow,
    view: &FormViewRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if view.view_type != "form"
        || !view.open
        || db_page.deleted_at.is_some()
        || !can_community_write(&u.role)
    {
        return (false, CODE_NOT_FOUND);
    }
    if view.audience == "internal" {
        return (true, CODE_MATRIX);
    }
    let (read, reason) = decide_page_read(u, db_page, perms);
    if read && !matches!(reason, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        (true, reason)
    } else {
        (false, CODE_NOT_FOUND)
    }
}

pub fn can_see_form_identity(u: &AuthUser, db_page: &PageRow) -> bool {
    let responsible = if db_page.space_kind == "personal" {
        db_page.space_owner_user_id
    } else {
        db_page.author_id
    };
    can_admin(&u.role) || responsible == Some(u.id)
}

// ─── Page Read / Change / Manage / Share / Handover / Restore / Move ─────────

pub fn decide_page_read(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }

    if row.form_view_id.is_some() {
        let (edit, reason) = decide_page_change(u, row, perms);
        if edit {
            return (true, reason);
        }
        if row.form_direct_share && row.share_user_id == Some(u.id) {
            return (true, CODE_SHARED);
        }
        return if can_admin(&u.role) {
            (true, CODE_ADMIN_ALL)
        } else {
            (false, CODE_NOT_OWNER)
        };
    }

    match row.space_kind.as_str() {
        "team" => {
            if is_team_member(u, row.space_team_id) {
                return (true, CODE_TEAM_MEMBER);
            }
            if share_level_for(u, row).is_some() {
                return (true, CODE_SHARED);
            }
            if can_admin(&u.role) {
                return (true, CODE_ADMIN_ALL);
            }
            (false, CODE_NOT_MEMBER)
        }
        "board" => decide_board_post_read(u, row, perms),
        "personal" => {
            if is_owner(u, row) {
                return (true, CODE_OWNER);
            }
            let Some(base) = base_visibility(row) else {
                return (false, CODE_ROLE_NOT_PERMITTED);
            };
            let pub_board = if row.visibility == "published" {
                published_board_of(row)
            } else {
                None
            };
            if let Some(ref pub_b) = pub_board {
                if row.hidden_at.is_none() && decide_board_read(u, pub_b, perms).0 {
                    return (true, CODE_BOARD);
                }
            }
            if share_level_for(u, row).is_some() {
                return (true, CODE_SHARED);
            }
            if base == "internal" && can_community_write(&u.role) {
                return (true, CODE_MATRIX);
            }
            if base == "team" && is_team_member(u, row.space_owner_team_id) {
                return (true, CODE_SAME_TEAM);
            }
            if can_admin(&u.role) {
                return (true, CODE_ADMIN_ALL);
            }
            if let Some(ref pub_b) = pub_board {
                if row.hidden_at.is_some() && decide_board_moderate(u, pub_b).0 {
                    return (true, CODE_BOARD_MODERATOR);
                }
            }
            (false, CODE_NOT_OWNER)
        }
        _ => (false, CODE_ROLE_NOT_PERMITTED),
    }
}

pub fn decide_suggestion_create(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (read, code) = decide_page_read(u, row, perms);
    if !read {
        return (false, code);
    }
    if !can_community_write(&u.role)
        || matches!(code, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR)
    {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if row.space_kind == "board" && !row.space_is_active {
        return (false, CODE_BOARD_INACTIVE);
    }
    if community_page_is_anon(row) {
        return (false, CODE_ANON_BOARD);
    }
    if decide_page_change(u, row, perms).0 {
        return (false, CODE_CAN_EDIT);
    }
    (true, code)
}

pub fn decide_suggestion_decide(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    let (read, code) = decide_page_read(u, row, perms);
    if read {
        decide_page_change(u, row, perms)
    } else {
        (false, code)
    }
}

pub fn decide_suggestion_view(
    u: &AuthUser,
    row: &PageRow,
    suggestion: &SuggestionRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if !decide_page_read(u, row, perms).0 {
        return (false, CODE_NOT_FOUND);
    }
    if decide_suggestion_decide(u, row, perms).0 {
        return (true, "editor");
    }
    if suggestion.author_id == u.id {
        return (true, "author");
    }
    (false, CODE_NOT_FOUND)
}

pub fn decide_page_change(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }

    match row.space_kind.as_str() {
        "team" => {
            if is_team_member(u, row.space_team_id) {
                return (true, CODE_TEAM_MEMBER);
            }
            if share_level_for(u, row) == Some("edit") && can_community_write(&u.role) {
                return (true, CODE_SHARED_EDIT);
            }
            (false, CODE_NOT_MEMBER)
        }
        "board" => {
            if !is_author(u, row.author_id) {
                return (false, CODE_NOT_AUTHOR);
            }
            if !can_community_write(&u.role) {
                return (false, CODE_ROLE_NOT_PERMITTED);
            }
            if !row.space_is_active {
                return (false, CODE_BOARD_INACTIVE);
            }
            let Some(board) = board_of_row(row) else {
                return (false, CODE_ROLE_NOT_PERMITTED);
            };
            if !decide_board_read(u, &board, perms).0 {
                return (false, CODE_ROLE_NOT_PERMITTED);
            }
            (true, CODE_OWNER)
        }
        "personal" => {
            if is_owner(u, row) {
                return (true, CODE_OWNER);
            }
            if base_visibility(row).is_some()
                && share_level_for(u, row) == Some("edit")
                && can_community_write(&u.role)
            {
                return (true, CODE_SHARED_EDIT);
            }
            (false, CODE_NOT_OWNER)
        }
        _ => (false, CODE_ROLE_NOT_PERMITTED),
    }
}

pub fn decide_attachment_read(
    u: &AuthUser,
    page_row: &PageRow,
    att_page_id: i64,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if att_page_id != page_row.id {
        return (false, CODE_NOT_FOUND);
    }
    let (read, code) = decide_page_read(u, page_row, perms);
    if read && matches!(code, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        return (false, CODE_PRIVILEGED_ONLY);
    }
    (read, code)
}

pub fn decide_attachment_upload(
    u: &AuthUser,
    page_row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (change, code) = decide_page_change(u, page_row, perms);
    if change && !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    (change, code)
}

pub fn decide_page_manage(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    match row.space_kind.as_str() {
        "team" => {
            if is_team_member(u, row.space_team_id) {
                (true, CODE_TEAM_MEMBER)
            } else {
                (false, CODE_NOT_MEMBER)
            }
        }
        "board" => {
            if !is_author(u, row.author_id) {
                return (false, CODE_NOT_AUTHOR);
            }
            if !row.space_is_active {
                return (false, CODE_BOARD_INACTIVE);
            }
            (true, CODE_OWNER)
        }
        "personal" => {
            if is_owner(u, row) {
                (true, CODE_OWNER)
            } else {
                (false, CODE_NOT_OWNER)
            }
        }
        _ => (false, CODE_ROLE_NOT_PERMITTED),
    }
}

pub fn decide_page_share(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if row.space_kind == "board" {
        return (false, CODE_SPACE_GOVERNED);
    }
    decide_page_manage(u, row)
}

pub fn decide_page_handover(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if matches!(row.space_kind.as_str(), "team" | "board") {
        return (false, CODE_SPACE_GOVERNED);
    }
    if row.space_kind != "personal" {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if is_owner(u, row) {
        return (true, CODE_OWNER);
    }
    if can_admin(&u.role) {
        return (true, CODE_ADMIN_ALL);
    }
    if is_manager_plus(&u.role) && is_team_member(u, row.space_owner_team_id) {
        return (true, CODE_TEAM_SCOPE);
    }
    (false, CODE_NOT_OWNER)
}

pub fn decide_handover_target(target: Option<&AuthUser>, row: &PageRow) -> (bool, &'static str) {
    let Some(t) = target else {
        return (false, CODE_TARGET_NOT_PERMITTED);
    };
    if !t.is_active || !can_community_write(&t.role) {
        return (false, CODE_TARGET_NOT_PERMITTED);
    }
    if row.space_owner_user_id == Some(t.id) {
        return (false, CODE_TARGET_NOT_PERMITTED);
    }
    (true, CODE_OWNER)
}

pub fn decide_share_target(target: Option<&AuthUser>, row: &PageRow) -> (bool, &'static str) {
    let Some(t) = target else {
        return (false, CODE_TARGET_NOT_PERMITTED);
    };
    if !t.is_active {
        return (false, CODE_TARGET_NOT_PERMITTED);
    }
    if row.space_owner_user_id == Some(t.id) {
        return (false, CODE_TARGET_NOT_PERMITTED);
    }
    (true, CODE_OWNER)
}

pub fn decide_page_restore(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    let mut active_row = row.clone();
    active_row.deleted_at = None;
    decide_page_manage(u, &active_row)
}

pub fn visibility_rank(visibility: &str) -> Option<u8> {
    match visibility {
        "private" => Some(0),
        "team" => Some(1),
        "internal" => Some(2),
        "published" => Some(3),
        _ => None,
    }
}

pub fn fits_under_parent(child: &str, parent: Option<&str>) -> bool {
    let Some(p) = parent else {
        return true;
    };
    match (visibility_rank(child), visibility_rank(p)) {
        (Some(cr), Some(pr)) => cr <= pr,
        _ => false,
    }
}

pub fn decide_page_move(
    u: &AuthUser,
    page: &PageRow,
    parent: Option<&PageRow>,
) -> (bool, &'static str) {
    let (may_manage, manage_code) = decide_page_manage(u, page);
    if !may_manage {
        return (false, manage_code);
    }
    if page.space_kind == "board" {
        return (false, CODE_SPACE_GOVERNED);
    }

    let height = page.subtree_height.max(1);
    let Some(parent_row) = parent else {
        return if height > MAX_DEPTH {
            (false, CODE_DEPTH_EXCEEDED)
        } else {
            (true, manage_code)
        };
    };

    if parent_row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if parent_row.space_id != page.space_id {
        return (false, CODE_NOT_OWNER);
    }
    if parent_row.ancestor_ids.contains(&page.id) {
        return (false, CODE_CYCLE);
    }
    let parent_depth = if parent_row.depth > 0 {
        parent_row.depth
    } else {
        1
    };
    if parent_depth + height > MAX_DEPTH {
        return (false, CODE_DEPTH_EXCEEDED);
    }
    if page.space_kind == "personal" {
        let widest = page
            .subtree_widest
            .as_deref()
            .or_else(|| base_visibility(page))
            .unwrap_or("published");
        let parent_base = base_visibility(parent_row).unwrap_or("");
        if !fits_under_parent(widest, Some(parent_base)) {
            return (false, CODE_WIDER_THAN_PARENT);
        }
    }
    (true, manage_code)
}

// ─── Board / Publish / Hide ──────────────────────────────────────────────────

pub fn decide_board_read(
    u: &AuthUser,
    board: &BoardRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if board.kind != "board" {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    let (ok, code) = decide_tbox_read(u, perms, &board.access_level, board.team_id);
    if ok {
        (true, CODE_BOARD)
    } else {
        (false, code)
    }
}

pub fn decide_board_write(
    u: &AuthUser,
    board: &BoardRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (may_read, read_code) = decide_board_read(u, board, perms);
    if !may_read {
        return (false, read_code);
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if board.board_kind == "notice" && !can_admin(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if !board.is_active {
        return (false, CODE_BOARD_INACTIVE);
    }
    (true, CODE_BOARD)
}

pub fn decide_board_moderate(u: &AuthUser, board: &BoardRow) -> (bool, &'static str) {
    if board.kind != "board" {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if can_admin(&u.role) {
        return (true, CODE_ADMIN_ALL);
    }
    if is_manager_plus(&u.role)
        && board.access_level == "team"
        && is_team_member(u, board.team_id)
    {
        return (true, CODE_TEAM_SCOPE);
    }
    (false, CODE_ROLE_NOT_PERMITTED)
}

pub fn decide_publish(
    u: &AuthUser,
    row: &PageRow,
    board: Option<&BoardRow>,
) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if board.is_some_and(|b| b.board_kind == "anonymous") {
        return (false, CODE_ANON_BOARD);
    }
    if matches!(row.space_kind.as_str(), "team" | "board") {
        return (false, CODE_SPACE_GOVERNED);
    }
    let (may, code) = decide_page_manage(u, row);
    if !may || code != CODE_OWNER {
        return (false, if may { CODE_NOT_OWNER } else { code });
    }
    (true, CODE_OWNER)
}

pub fn decide_unpublish(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if row.space_kind == "personal" && is_owner(u, row) {
        return (true, CODE_OWNER);
    }
    if let Some(pub_b) = published_board_of(row) {
        let (ok, code) = decide_board_moderate(u, &pub_b);
        if ok {
            return (true, code);
        }
    }
    (false, CODE_NOT_OWNER)
}

pub fn decide_hide(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    let Some(board) = board_of_row(row) else {
        return (false, CODE_SPACE_GOVERNED);
    };
    let (ok, code) = decide_board_moderate(u, &board);
    if ok {
        (true, code)
    } else {
        (false, CODE_NOT_OWNER)
    }
}

// ─── Comments / Mentions / Notice Reads ──────────────────────────────────────

pub fn decide_comment_create(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if row.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if let Some(board) = board_of_row(row) {
        if !board.is_active {
            return (false, CODE_BOARD_INACTIVE);
        }
    }
    (true, CODE_MATRIX)
}

pub fn decide_comment_change(u: &AuthUser, comment: &CommentRow) -> (bool, &'static str) {
    if comment.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if comment.author_id != u.id {
        return (false, CODE_NOT_AUTHOR);
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    (true, CODE_OWNER)
}

pub fn decide_comment_hide(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    if can_admin(&u.role) {
        return (true, CODE_ADMIN_ALL);
    }
    if let Some(board) = board_of_row(row) {
        let (ok, code) = decide_board_moderate(u, &board);
        if ok {
            return (true, code);
        }
    }
    (false, CODE_NOT_OWNER)
}

pub fn decide_comment_resolve(
    u: &AuthUser,
    row: &PageRow,
    root: &CommentRow,
) -> (bool, &'static str) {
    if root.deleted_at.is_some() || root.parent_comment_id.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if root.author_id == u.id {
        return (true, CODE_OWNER);
    }
    let (may, code) = decide_page_manage(u, row);
    if may {
        (true, code)
    } else {
        (false, CODE_NOT_OWNER)
    }
}

pub fn decide_reads_view(u: &AuthUser, row: &PageRow) -> (bool, &'static str) {
    let Some(board) = board_of_row(row) else {
        return (false, CODE_SPACE_GOVERNED);
    };
    if board.board_kind != "notice" {
        return (false, CODE_SPACE_GOVERNED);
    }
    if can_admin(&u.role) {
        return (true, CODE_ADMIN_ALL);
    }
    if (row.space_kind == "board" && is_author(u, row.author_id))
        || (row.space_kind == "personal" && is_owner(u, row))
    {
        return (true, CODE_OWNER);
    }
    (false, CODE_NOT_OWNER)
}

pub fn decide_mention_target(
    target: Option<&AuthUser>,
    row_for_target: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let Some(t) = target else {
        return (false, CODE_TARGET_NOT_PERMITTED);
    };
    if !t.is_active || !can_community_write(&t.role) {
        return (false, CODE_TARGET_NOT_PERMITTED);
    }
    let (ok, code) = decide_page_read(t, row_for_target, perms);
    if !ok || matches!(code, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        return (false, CODE_TARGET_NOT_PERMITTED);
    }
    (true, code)
}

// ─── Work Tasks & Portfolios (P5) ────────────────────────────────────────────

pub fn decide_page_assign(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if row.space_kind == "board" {
        return (false, CODE_SPACE_GOVERNED);
    }
    decide_page_change(u, row, perms)
}

pub fn decide_assign_target(
    target: Option<&AuthUser>,
    row_for_target: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let Some(t) = target else {
        return (false, CODE_INACTIVE);
    };
    if !t.is_active {
        return (false, CODE_INACTIVE);
    }
    if !can_community_write(&t.role) {
        return (false, CODE_NOT_WRITER);
    }
    if !decide_page_change(t, row_for_target, perms).0 {
        return (false, CODE_ASSIGNEE_CANNOT_EDIT);
    }
    (true, CODE_CAN_EDIT)
}

pub fn decide_portfolio_read(u: &AuthUser, pf: &PortfolioRow) -> (bool, &'static str) {
    if pf.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if pf.space_kind == "team" && is_team_member(u, pf.space_team_id) {
        return (true, CODE_TEAM_MEMBER);
    }
    if can_admin(&u.role) {
        return (true, CODE_ADMIN_ALL);
    }
    (false, CODE_NOT_MEMBER)
}

pub fn decide_portfolio_manage(u: &AuthUser, pf: &PortfolioRow) -> (bool, &'static str) {
    let (may_read, code) = decide_portfolio_read(u, pf);
    if !may_read {
        return (false, code);
    }
    if code != CODE_TEAM_MEMBER {
        return (false, CODE_NOT_MEMBER);
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    (true, CODE_TEAM_MEMBER)
}

pub fn decide_portfolio_add(
    u: &AuthUser,
    pf: &PortfolioRow,
    project_row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (may_manage, code) = decide_portfolio_manage(u, pf);
    if !may_manage {
        return (false, code);
    }
    let (may_read, read_code) = decide_page_read(u, project_row, perms);
    if !may_read || matches!(read_code, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        return (false, CODE_PROJECT_NOT_READABLE);
    }
    if project_row.dbself_public_id.is_none()
        || project_row.dbself_purpose.as_deref() != Some("project")
    {
        return (false, CODE_NOT_PROJECT);
    }
    (true, code)
}

// ─── File Refs & Board Helpers ───────────────────────────────────────────────

pub fn page_audiences(row: &PageRow, extra_board: Option<&BoardRow>) -> Vec<AudienceSpec> {
    let mut out = Vec::new();
    match row.space_kind.as_str() {
        "team" => {
            out.push(AudienceSpec {
                level: "team".to_string(),
                team_id: row.space_team_id,
                owner_id: None,
            });
        }
        "board" => {
            if let Some(b) = board_of_row(row) {
                out.push(AudienceSpec {
                    level: b.access_level,
                    team_id: b.team_id,
                    owner_id: None,
                });
            }
        }
        _ => {
            match base_visibility(row) {
                Some("team") => out.push(AudienceSpec {
                    level: "team".to_string(),
                    team_id: row.space_owner_team_id,
                    owner_id: None,
                }),
                Some("internal") => out.push(AudienceSpec {
                    level: "internal".to_string(),
                    team_id: None,
                    owner_id: None,
                }),
                Some("private") => out.push(AudienceSpec {
                    level: "private".to_string(),
                    team_id: None,
                    owner_id: row.space_owner_user_id,
                }),
                _ => {}
            }
            let pub_board = if row.visibility == "published" {
                published_board_of(row)
            } else {
                None
            };
            if let Some(b) = pub_board {
                out.push(AudienceSpec {
                    level: b.access_level,
                    team_id: b.team_id,
                    owner_id: None,
                });
            }
            if let Some(eb) = extra_board {
                out.push(AudienceSpec {
                    level: eb.access_level.clone(),
                    team_id: eb.team_id,
                    owner_id: None,
                });
            }
        }
    }
    out
}

pub fn fits_file_ref(file: &FileRefMeta, aud: &AudienceSpec) -> bool {
    let Some(f_rank) = access_level_rank(&file.access_level) else {
        return false;
    };
    let Some(a_rank) = access_level_rank(&aud.level) else {
        return false;
    };
    if f_rank > a_rank {
        return false;
    }
    if file.access_level == LEVEL_PRIVATE {
        return aud.level == LEVEL_PRIVATE
            && file.uploaded_by.is_some()
            && aud.owner_id.is_some()
            && file.uploaded_by == aud.owner_id;
    }
    if file.access_level == "team" && aud.level == "team" {
        return file.team_id.is_some() && aud.team_id.is_some() && file.team_id == aud.team_id;
    }
    true
}

pub fn board_of_row(row: &PageRow) -> Option<BoardRow> {
    if row.space_kind == "board" {
        return Some(BoardRow {
            id: Some(row.space_id),
            kind: "board".to_string(),
            access_level: row.space_access_level.clone().unwrap_or_default(),
            team_id: row.space_team_id,
            is_active: row.space_is_active,
            board_kind: row.space_board_kind.clone(),
            area: if row.space_area.is_empty() {
                "work".to_string()
            } else {
                row.space_area.clone()
            },
        });
    }
    if row.visibility == "published" {
        return published_board_of(row);
    }
    None
}

pub fn published_board_of(row: &PageRow) -> Option<BoardRow> {
    let bid = row.published_board_id?;
    if row.pub_kind.as_deref() != Some("board") {
        return None;
    }
    Some(BoardRow {
        id: Some(bid),
        kind: "board".to_string(),
        access_level: row.pub_access_level.clone().unwrap_or_default(),
        team_id: row.pub_team_id,
        is_active: row.pub_is_active,
        board_kind: row.pub_board_kind.clone().unwrap_or_default(),
        area: row
            .pub_area
            .clone()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "work".to_string()),
    })
}

pub fn base_visibility(row: &PageRow) -> Option<&'static str> {
    let v = if row.visibility == "published" {
        row.published_from.as_deref().unwrap_or("")
    } else {
        row.visibility.as_str()
    };
    match v {
        "private" => Some("private"),
        "team" => Some("team"),
        "internal" => Some("internal"),
        _ => None,
    }
}

// ─── Templates (7-B) ─────────────────────────────────────────────────────────

pub fn decide_template_read(
    u: &AuthUser,
    tpl: &TemplateRow,
    db_page: Option<&PageRow>,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if tpl.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    match tpl.scope.as_str() {
        "personal" => {
            if tpl.owner_user_id == Some(u.id) {
                (true, CODE_OWNER)
            } else {
                (false, CODE_NOT_OWNER)
            }
        }
        "team" => {
            if is_team_member(u, tpl.team_id) {
                (true, CODE_TEAM_MEMBER)
            } else {
                (false, CODE_NOT_MEMBER)
            }
        }
        "site" => {
            if can_community_write(&u.role) {
                (true, CODE_MATRIX)
            } else {
                (false, CODE_ROLE_NOT_PERMITTED)
            }
        }
        "database" => {
            let Some(dbp) = db_page else {
                return (false, CODE_NOT_FOUND);
            };
            decide_page_change(u, dbp, perms)
        }
        _ => (false, CODE_ROLE_NOT_PERMITTED),
    }
}

pub fn decide_template_delete(
    u: &AuthUser,
    tpl: &TemplateRow,
    db_page: Option<&PageRow>,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if tpl.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    let mine = tpl.created_by == Some(u.id);
    match tpl.scope.as_str() {
        "personal" => decide_template_read(u, tpl, db_page, perms),
        "team" => {
            if is_team_member(u, tpl.team_id) {
                return (true, if mine { CODE_OWNER } else { CODE_TEAM_MEMBER });
            }
            if can_admin(&u.role) {
                (true, CODE_ADMIN_ALL)
            } else {
                (false, CODE_NOT_OWNER)
            }
        }
        "site" => {
            if can_admin(&u.role) {
                (true, CODE_ADMIN_ALL)
            } else {
                (false, CODE_ROLE_NOT_PERMITTED)
            }
        }
        "database" => {
            let Some(dbp) = db_page else {
                return (false, CODE_NOT_FOUND);
            };
            if mine && decide_page_change(u, dbp, perms).0 {
                return (true, CODE_OWNER);
            }
            decide_page_manage(u, dbp)
        }
        _ => (false, CODE_ROLE_NOT_PERMITTED),
    }
}

pub fn decide_template_save(
    u: &AuthUser,
    row: &PageRow,
    scope: &str,
    db_page: Option<&PageRow>,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (may_read, read_code) = decide_page_read(u, row, perms);
    if !may_read {
        return (
            false,
            if read_code == CODE_NOT_FOUND {
                CODE_NOT_FOUND
            } else {
                CODE_NOT_OWNER
            },
        );
    }
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    if row.dbself_public_id.is_some() {
        return (false, "db_page");
    }
    match scope {
        "personal" => (true, read_code),
        "team" => {
            if row.space_kind != "team" {
                return (false, CODE_TEAM_SCOPE);
            }
            if is_team_member(u, row.space_team_id) {
                (true, CODE_TEAM_MEMBER)
            } else {
                (false, CODE_NOT_MEMBER)
            }
        }
        "site" => {
            if !can_admin(&u.role) {
                return (false, CODE_ROLE_NOT_PERMITTED);
            }
            if row.hidden_at.is_some()
                || matches!(read_code, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR)
            {
                return (false, "too_narrow");
            }
            for aud in page_audiences(row, None) {
                if matches!(aud.level.as_str(), "internal" | "public") {
                    return (true, CODE_ADMIN_ALL);
                }
            }
            (false, "too_narrow")
        }
        "database" => {
            if row.database_id.is_none() {
                return (false, "not_row");
            }
            let Some(dbp) = db_page else {
                return (false, "not_row");
            };
            let (may_chg, chg_code) = decide_page_change(u, dbp, perms);
            if !may_chg {
                return (false, CODE_NOT_OWNER);
            }
            if row.space_kind != "team" && base_visibility(row) != base_visibility(dbp) {
                return (false, "too_narrow");
            }
            (true, chg_code)
        }
        _ => (false, CODE_ROLE_NOT_PERMITTED),
    }
}

pub fn share_level_for(u: &AuthUser, row: &PageRow) -> Option<&'static str> {
    let level = row.share_level.as_deref()?;
    let matched = match level {
        "view" => "view",
        "edit" => "edit",
        _ => return None,
    };
    let for_uid = row.share_user_id?;
    if for_uid <= 0 || for_uid != u.id {
        return None;
    }
    Some(matched)
}

fn decide_board_post_read(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if is_author(u, row.author_id) {
        return (true, CODE_OWNER);
    }
    let Some(board) = board_of_row(row) else {
        return (false, CODE_ROLE_NOT_PERMITTED);
    };
    if row.hidden_at.is_some() {
        return if decide_board_moderate(u, &board).0 {
            (true, CODE_BOARD_MODERATOR)
        } else {
            (false, CODE_ROLE_NOT_PERMITTED)
        };
    }
    decide_board_read(u, &board, perms)
}

// ─── Automations & AI ────────────────────────────────────────────────────────

pub fn decide_automation_manage(u: &AuthUser, rule: &AutomationRuleRow) -> (bool, &'static str) {
    if rule.deleted_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if u.id == rule.owner_user_id {
        (true, CODE_OWNER)
    } else {
        (false, CODE_NOT_FOUND)
    }
}

pub fn decide_automation_undo(u: &AuthUser, run: &AutomationRunRow) -> (bool, &'static str) {
    if u.id == run.run_by {
        (true, CODE_OWNER)
    } else {
        (false, CODE_NOT_FOUND)
    }
}

pub fn decide_ai_input(
    u: &AuthUser,
    row: &PageRow,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    let (ok, reason) = decide_page_read(u, row, perms);
    if !ok || matches!(reason, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        return (false, "not_readable");
    }
    if row.ai_excluded || row.purged_at.is_some() {
        return (false, "excluded");
    }
    if row.ai_allowed_version != Some(row.doc_version) {
        return (false, "permission_required");
    }
    (true, reason)
}

// ─── Cafe C1: Reports / Anon Reveal / Board Requests ─────────────────────────

pub fn decide_report_create(
    u: &AuthUser,
    row: &PageRow,
    comment: Option<&CommentRow>,
    perms: &[PermissionSpec],
) -> (bool, &'static str) {
    if !can_community_write(&u.role) {
        return (false, CODE_ROLE_NOT_PERMITTED);
    }
    let (read, read_code) = decide_page_read(u, row, perms);
    if !read || matches!(read_code, CODE_ADMIN_ALL | CODE_BOARD_MODERATOR) {
        return (false, CODE_NOT_FOUND);
    }
    if row.hidden_at.is_some() {
        return (false, CODE_NOT_FOUND);
    }
    if let Some(c) = comment {
        if c.page_id != row.id || c.deleted_at.is_some() || c.hidden_at.is_some() {
            return (false, CODE_NOT_FOUND);
        }
        if read_code == CODE_BOARD && row.space_kind == "personal" {
            if let Some(pub_at) = row.published_at {
                if c.created_at < pub_at {
                    return (false, CODE_NOT_FOUND);
                }
            }
        }
    }
    let Some(board) = board_of_row(row) else {
        return (false, CODE_NOT_CAFE);
    };
    if board.area != "cafe" {
        return (false, CODE_NOT_CAFE);
    }
    let writer = if row.space_kind == "board" {
        row.author_id.unwrap_or(0)
    } else {
        row.space_owner_user_id.unwrap_or(0)
    };
    let is_self = match comment {
        Some(c) => c.author_id == u.id,
        None => writer == u.id,
    };
    if is_self {
        return (false, CODE_OWN_TARGET);
    }
    (true, read_code)
}

pub fn decide_report_manage(u: &AuthUser) -> (bool, &'static str) {
    if can_admin(&u.role) {
        (true, CODE_ADMIN_ALL)
    } else {
        (false, CODE_ROLE_NOT_PERMITTED)
    }
}

pub fn decide_anon_reveal(u: &AuthUser, target_row: &PageRow) -> (bool, &'static str) {
    let (ok, code) = decide_report_manage(u);
    if !ok {
        return (false, code);
    }
    if !community_page_is_anon(target_row) {
        return (false, CODE_NOT_ANON_BOARD);
    }
    if !u.reauth_fresh {
        return (false, CODE_REAUTH);
    }
    (true, CODE_ADMIN_ALL)
}

pub fn decide_board_request(u: &AuthUser) -> (bool, &'static str) {
    if can_community_write(&u.role) {
        (true, CODE_MATRIX)
    } else {
        (false, CODE_ROLE_NOT_PERMITTED)
    }
}

pub fn is_valid_role_str(role: &str) -> bool {
    is_valid_role(role)
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn user(id: i64, role: &str, team_id: Option<i64>) -> AuthUser {
        AuthUser {
            id,
            role: role.to_string(),
            team_id,
            is_active: true,
            reauth_fresh: false,
        }
    }

    fn default_perms(role: &str) -> Vec<PermissionSpec> {
        match role {
            "Admin" => vec![
                PermissionSpec { access_level: "public".into(), can_read: true, can_upload: true },
                PermissionSpec { access_level: "internal".into(), can_read: true, can_upload: true },
                PermissionSpec { access_level: "team".into(), can_read: true, can_upload: true },
                PermissionSpec { access_level: "admin-only".into(), can_read: true, can_upload: true },
            ],
            "Manager" | "Employee" => vec![
                PermissionSpec { access_level: "public".into(), can_read: true, can_upload: true },
                PermissionSpec { access_level: "internal".into(), can_read: true, can_upload: true },
                PermissionSpec { access_level: "team".into(), can_read: true, can_upload: true },
                PermissionSpec { access_level: "admin-only".into(), can_read: false, can_upload: false },
            ],
            _ => vec![
                PermissionSpec { access_level: "public".into(), can_read: true, can_upload: false },
                PermissionSpec { access_level: "internal".into(), can_read: false, can_upload: false },
                PermissionSpec { access_level: "team".into(), can_read: false, can_upload: false },
                PermissionSpec { access_level: "admin-only".into(), can_read: false, can_upload: false },
            ],
        }
    }

    fn personal_page(owner_id: i64, owner_team: Option<i64>, vis: &str) -> PageRow {
        PageRow {
            id: 100,
            space_id: 1,
            space_kind: "personal".to_string(),
            space_owner_user_id: Some(owner_id),
            space_owner_team_id: owner_team,
            visibility: vis.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn personal_page_isolation_and_share_levels() {
        let owner = user(1, "Employee", Some(10));
        let teammate = user(2, "Employee", Some(10));
        let outsider = user(3, "Employee", Some(20));
        let guest = user(4, "Guest", None);
        let admin = user(5, "Admin", None);

        let priv_page = personal_page(1, Some(10), "private");
        assert_eq!(decide_page_read(&owner, &priv_page, &default_perms("Employee")), (true, CODE_OWNER));
        assert_eq!(decide_page_read(&teammate, &priv_page, &default_perms("Employee")), (false, CODE_NOT_OWNER));
        assert_eq!(decide_page_read(&admin, &priv_page, &default_perms("Admin")), (true, CODE_ADMIN_ALL));
        assert_eq!(decide_page_change(&admin, &priv_page, &default_perms("Admin")), (false, CODE_NOT_OWNER));

        let mut shared_edit = priv_page.clone();
        shared_edit.share_level = Some("edit".to_string());
        shared_edit.share_user_id = Some(3);
        assert_eq!(decide_page_read(&outsider, &shared_edit, &default_perms("Employee")), (true, CODE_SHARED));
        assert_eq!(decide_page_change(&outsider, &shared_edit, &default_perms("Employee")), (true, CODE_SHARED_EDIT));
        // Edit share cannot manage (delete/move/share/handover)
        assert_eq!(decide_page_manage(&outsider, &shared_edit), (false, CODE_NOT_OWNER));

        // Guest with edit share can read but cannot change
        let mut guest_edit = priv_page;
        guest_edit.share_level = Some("edit".to_string());
        guest_edit.share_user_id = Some(4);
        assert_eq!(decide_page_read(&guest, &guest_edit, &default_perms("Guest")), (true, CODE_SHARED));
        assert_eq!(decide_page_change(&guest, &guest_edit, &default_perms("Guest")), (false, CODE_NOT_OWNER));

        // Internal visibility excludes Guest
        let internal_page = personal_page(1, Some(10), "internal");
        assert_eq!(decide_page_read(&outsider, &internal_page, &default_perms("Employee")), (true, CODE_MATRIX));
        assert_eq!(decide_page_read(&guest, &internal_page, &default_perms("Guest")), (false, CODE_NOT_OWNER));
    }

    #[test]
    fn board_publish_hide_and_moderate_rules() {
        let owner = user(1, "Employee", Some(10));
        let mgr = user(2, "Manager", Some(10));
        let other_mgr = user(3, "Manager", Some(20));
        let mut admin = user(4, "Admin", None);
        admin.reauth_fresh = true;

        let mut page = personal_page(1, Some(10), "published");
        page.published_from = Some("private".to_string());
        page.published_board_id = Some(50);
        page.pub_kind = Some("board".to_string());
        page.pub_access_level = Some("team".to_string());
        page.pub_team_id = Some(10);
        page.pub_is_active = true;
        page.pub_board_kind = Some("discussion".to_string());

        assert_eq!(decide_page_read(&mgr, &page, &default_perms("Manager")), (true, CODE_BOARD));
        assert_eq!(decide_page_read(&other_mgr, &page, &default_perms("Manager")), (false, CODE_NOT_OWNER));

        // Hide -> board branch turns off; only moderator sees via board_moderator
        page.hidden_at = Some(Utc::now());
        assert_eq!(decide_page_read(&mgr, &page, &default_perms("Manager")), (true, CODE_BOARD_MODERATOR));
        assert_eq!(decide_hide(&owner, &page), (false, CODE_NOT_OWNER));
        assert_eq!(decide_hide(&mgr, &page), (true, CODE_TEAM_SCOPE));
        assert_eq!(decide_unpublish(&owner, &page), (true, CODE_OWNER));
        assert_eq!(decide_unpublish(&mgr, &page), (true, CODE_TEAM_SCOPE));

        // Notice board write requires Admin; anon board blocks personal publish
        let notice_board = BoardRow {
            id: Some(60),
            kind: "board".into(),
            access_level: "internal".into(),
            team_id: None,
            is_active: true,
            board_kind: "notice".into(),
            area: "work".into(),
        };
        assert_eq!(decide_board_write(&owner, &notice_board, &default_perms("Employee")), (false, CODE_ROLE_NOT_PERMITTED));
        assert_eq!(decide_board_write(&admin, &notice_board, &default_perms("Admin")), (true, CODE_BOARD));

        let anon_board = BoardRow {
            board_kind: "anonymous".into(),
            area: "cafe".into(),
            ..notice_board
        };
        let priv_page = personal_page(1, Some(10), "private");
        assert_eq!(decide_publish(&owner, &priv_page, Some(&anon_board)), (false, CODE_ANON_BOARD));
    }

    #[test]
    fn move_tree_invariants_and_handover_rules() {
        let owner = user(1, "Employee", Some(10));
        let mgr = user(2, "Manager", Some(10));
        let admin = user(3, "Admin", None);
        let guest = user(4, "Guest", None);

        let mut page = personal_page(1, Some(10), "internal");
        page.id = 10;
        page.subtree_height = 2;
        page.subtree_widest = Some("internal".to_string());

        let mut parent = personal_page(1, Some(10), "private");
        parent.id = 20;
        parent.depth = 1;
        parent.ancestor_ids = vec![20];
        assert_eq!(decide_page_move(&owner, &page, Some(&parent)), (false, CODE_WIDER_THAN_PARENT));

        parent.visibility = "internal".to_string();
        parent.ancestor_ids = vec![20, 10];
        assert_eq!(decide_page_move(&owner, &page, Some(&parent)), (false, CODE_CYCLE));

        parent.ancestor_ids = vec![20];
        parent.depth = 7; // 7 + 2 = 9 > 8
        assert_eq!(decide_page_move(&owner, &page, Some(&parent)), (false, CODE_DEPTH_EXCEEDED));

        parent.depth = 6; // 6 + 2 = 8 <= 8
        assert_eq!(decide_page_move(&owner, &page, Some(&parent)), (true, CODE_OWNER));

        // Handover
        assert_eq!(decide_page_handover(&mgr, &page), (true, CODE_TEAM_SCOPE));
        assert_eq!(decide_page_handover(&admin, &page), (true, CODE_ADMIN_ALL));
        assert_eq!(decide_handover_target(Some(&guest), &page), (false, CODE_TARGET_NOT_PERMITTED));
        assert_eq!(decide_handover_target(Some(&owner), &page), (false, CODE_TARGET_NOT_PERMITTED));
        assert_eq!(decide_handover_target(Some(&mgr), &page), (true, CODE_OWNER));
    }

    #[test]
    fn attachments_exports_portfolios_templates_and_cafe_reports() {
        let owner = user(1, "Employee", Some(10));
        let mut admin = user(2, "Admin", None);
        let team_emp = user(3, "Employee", Some(10));
        let outsider = user(4, "Employee", Some(20));

        let priv_page = personal_page(1, Some(10), "private");
        // Admin cannot export or read attachments of someone else's private page
        assert_eq!(decide_page_export(&admin, &priv_page, &default_perms("Admin")), (false, CODE_PRIVILEGED_ONLY));
        assert_eq!(decide_attachment_read(&admin, &priv_page, priv_page.id, &default_perms("Admin")), (false, CODE_PRIVILEGED_ONLY));
        assert_eq!(decide_attachment_read(&owner, &priv_page, priv_page.id + 1, &default_perms("Employee")), (false, CODE_NOT_FOUND));
        assert_eq!(decide_attachment_read(&owner, &priv_page, priv_page.id, &default_perms("Employee")), (true, CODE_OWNER));

        // Private file fits only private page of same owner
        let auds = page_audiences(&priv_page, None);
        let priv_file = FileRefMeta { access_level: "private".into(), team_id: None, uploaded_by: Some(1) };
        let other_priv_file = FileRefMeta { access_level: "private".into(), team_id: None, uploaded_by: Some(2) };
        assert!(fits_file_ref(&priv_file, &auds[0]));
        assert!(!fits_file_ref(&other_priv_file, &auds[0]));

        // Portfolios
        let pf = PortfolioRow { id: 1, deleted_at: None, space_kind: "team".into(), space_team_id: Some(10) };
        assert_eq!(decide_portfolio_read(&admin, &pf), (true, CODE_ADMIN_ALL));
        assert_eq!(decide_portfolio_manage(&admin, &pf), (false, CODE_NOT_MEMBER));
        assert_eq!(decide_portfolio_manage(&team_emp, &pf), (true, CODE_TEAM_MEMBER));

        let mut proj = personal_page(3, Some(10), "team");
        proj.dbself_public_id = Some("00000000-0000-4000-8000-000000000001".into());
        proj.dbself_purpose = Some("project".into());
        assert_eq!(decide_portfolio_add(&team_emp, &pf, &proj, &default_perms("Employee")), (true, CODE_TEAM_MEMBER));

        // Templates
        let tpl = TemplateRow { id: 1, scope: "personal".into(), owner_user_id: Some(1), ..Default::default() };
        assert_eq!(decide_template_read(&admin, &tpl, None, &default_perms("Admin")), (false, CODE_NOT_OWNER));

        // Cafe reports & anon reveal
        let mut cafe_anon = PageRow {
            id: 500,
            space_id: 9,
            space_kind: "board".into(),
            space_access_level: Some("internal".into()),
            space_is_active: true,
            space_board_kind: "anonymous".into(),
            space_area: "cafe".into(),
            author_id: Some(1),
            ..Default::default()
        };
        assert_eq!(decide_report_create(&owner, &cafe_anon, None, &default_perms("Employee")), (false, CODE_OWN_TARGET));
        assert_eq!(decide_report_create(&outsider, &cafe_anon, None, &default_perms("Employee")), (true, CODE_BOARD));
        assert_eq!(decide_anon_reveal(&admin, &cafe_anon), (false, CODE_REAUTH));
        admin.reauth_fresh = true;
        assert_eq!(decide_anon_reveal(&admin, &cafe_anon), (true, CODE_ADMIN_ALL));

        let old_comment = CommentRow {
            id: 77,
            page_id: 500,
            author_id: 1,
            created_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
            ..Default::default()
        };
        cafe_anon.space_area = "work".into();
        assert_eq!(decide_report_create(&outsider, &cafe_anon, Some(&old_comment), &default_perms("Employee")), (false, CODE_NOT_CAFE));
    }
}
