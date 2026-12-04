pub const ROLE_ADMIN: &str = "Admin";
pub const ROLE_MANAGER: &str = "Manager";
pub const ROLE_EMPLOYEE: &str = "Employee";
pub const ROLE_GUEST: &str = "Guest";

pub const LEVEL_PUBLIC: &str = "public";
pub const LEVEL_INTERNAL: &str = "internal";
pub const LEVEL_TEAM: &str = "team";
pub const LEVEL_ADMIN_ONLY: &str = "admin-only";
pub const LEVEL_PRIVATE: &str = "private";

pub const LEVEL_ORDER: [&str; 5] = [
    LEVEL_PUBLIC,
    LEVEL_INTERNAL,
    LEVEL_TEAM,
    LEVEL_ADMIN_ONLY,
    LEVEL_PRIVATE,
];

pub const TOKEN_SCOPE_ATOMS: [&str; 10] = [
    "read",
    "upload",
    "delete",
    "community.read",
    "community.write",
    "session.open",
    "assistant.run",
    "travel.read",
    "travel.write",
    "diagnostics.write",
];

#[derive(Debug, Clone)]
pub struct PermissionSpec {
    pub access_level: String,
    pub can_read: bool,
    pub can_upload: bool,
}

pub fn is_valid_role(role: &str) -> bool {
    matches!(role, ROLE_ADMIN | ROLE_MANAGER | ROLE_EMPLOYEE | ROLE_GUEST)
}

pub fn is_valid_access_level(level: &str) -> bool {
    matches!(
        level,
        LEVEL_PUBLIC | LEVEL_INTERNAL | LEVEL_TEAM | LEVEL_ADMIN_ONLY | LEVEL_PRIVATE
    )
}

pub fn access_level_rank(level: &str) -> Option<u8> {
    match level {
        LEVEL_PUBLIC => Some(0),
        LEVEL_INTERNAL => Some(1),
        LEVEL_TEAM => Some(2),
        LEVEL_ADMIN_ONLY => Some(3),
        LEVEL_PRIVATE => Some(4),
        _ => None,
    }
}

pub fn access_level_korean(level: &str) -> &'static str {
    match level {
        LEVEL_PUBLIC => "전체 공개",
        LEVEL_INTERNAL => "사내 공유",
        LEVEL_TEAM => "팀 전용",
        LEVEL_ADMIN_ONLY => "관리자 전용",
        LEVEL_PRIVATE => "개인",
        _ => "알 수 없음",
    }
}

pub fn can_admin(role: &str) -> bool {
    role == ROLE_ADMIN
}

pub fn can_manage_users(role: &str) -> bool {
    role == ROLE_ADMIN
}

pub fn can_manage_org(role: &str) -> bool {
    role == ROLE_ADMIN
}

pub fn can_view_audit(role: &str) -> bool {
    role == ROLE_ADMIN
}

pub fn allows_team(role: &str) -> bool {
    role != ROLE_GUEST
}

pub fn requires_expiry(role: &str) -> bool {
    role == ROLE_GUEST
}

/// Evaluates mandatory first-login / recovery gate step matching `Auth::nextStep()`.
pub fn next_forced_step(
    role: &str,
    must_change_password: bool,
    mfa_enabled: bool,
    mfa_recovery_required: bool,
) -> Option<&'static str> {
    if must_change_password {
        return Some("password_change");
    }
    if (role == ROLE_ADMIN || mfa_recovery_required) && !mfa_enabled {
        return Some("mfa_setup");
    }
    None
}

/// Returns fixed `(can_read, can_upload, rule_code, reason)` for locked matrix cells (a) & (c).
pub fn locked_permission_cell(
    role: &str,
    level: &str,
) -> Option<(bool, bool, &'static str, &'static str)> {
    match (role, level) {
        (ROLE_ADMIN, LEVEL_PUBLIC | LEVEL_INTERNAL | LEVEL_TEAM | LEVEL_ADMIN_ONLY) => Some((
            true,
            true,
            "a",
            "관리자 행은 바꿀 수 없습니다 (관리자가 스스로를 잠그지 못하게)",
        )),
        (ROLE_GUEST, LEVEL_ADMIN_ONLY) => Some((
            false,
            false,
            "c",
            "손님에게 관리자 등급을 여는 칸은 바꿀 수 없습니다",
        )),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionCellChange {
    pub role: String,
    pub access_level: String,
    pub can_read: bool,
    pub can_upload: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionCellDiff {
    pub key: String,
    pub role: String,
    pub access_level: String,
    pub before_read: bool,
    pub before_upload: bool,
    pub after_read: bool,
    pub after_upload: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantViolation {
    pub rule: &'static str,
}

/// Validates proposed `permissions` matrix changes against all invariants (a)-(f)
/// matching `src/handlers/admin_permissions_update.php`.
pub fn validate_permission_matrix_changes(
    current_16: &[(&str, &str, bool, bool)],
    wanted: &[PermissionCellChange],
) -> Result<Vec<PermissionCellDiff>, InvariantViolation> {
    use std::collections::HashMap;

    if wanted.is_empty() || wanted.len() > 16 {
        return Err(InvariantViolation { rule: "d" });
    }

    let mut current_map: HashMap<String, (bool, bool)> = HashMap::with_capacity(current_16.len());
    for &(role, level, can_read, can_upload) in current_16 {
        current_map.insert(format!("{role}|{level}"), (can_read, can_upload));
    }

    let mut wanted_map: HashMap<String, &PermissionCellChange> = HashMap::with_capacity(wanted.len());
    for cell in wanted {
        if !is_valid_role(&cell.role)
            || !is_valid_access_level(&cell.access_level)
            || cell.access_level == LEVEL_PRIVATE
        {
            return Err(InvariantViolation { rule: "d" });
        }
        let key = format!("{}|{}", cell.role, cell.access_level);
        if wanted_map.insert(key.clone(), cell).is_some() {
            return Err(InvariantViolation { rule: "d" });
        }
        if let Some((fixed_read, fixed_upload, rule, _)) =
            locked_permission_cell(&cell.role, &cell.access_level)
        {
            if cell.can_read != fixed_read || cell.can_upload != fixed_upload {
                return Err(InvariantViolation { rule });
            }
        }
        if cell.can_upload && !cell.can_read {
            return Err(InvariantViolation { rule: "b" });
        }
        if !current_map.contains_key(&key) {
            return Err(InvariantViolation { rule: "d" });
        }
    }

    // (f) Monotonic read access across non-private levels per role
    let ordered_levels = [LEVEL_PUBLIC, LEVEL_INTERNAL, LEVEL_TEAM, LEVEL_ADMIN_ONLY];
    let mut effective = current_map.clone();
    for (k, cell) in &wanted_map {
        effective.insert(k.clone(), (cell.can_read, cell.can_upload));
    }
    for role in [ROLE_ADMIN, ROLE_MANAGER, ROLE_EMPLOYEE, ROLE_GUEST] {
        let mut gap_seen = false;
        for lvl in ordered_levels {
            let can_read = effective
                .get(&format!("{role}|{lvl}"))
                .map(|v| v.0)
                .unwrap_or(false);
            if can_read && gap_seen {
                return Err(InvariantViolation { rule: "f" });
            }
            if !can_read {
                gap_seen = true;
            }
        }
    }

    let mut diffs = Vec::new();
    for cell in wanted {
        let key = format!("{}|{}", cell.role, cell.access_level);
        let &(before_read, before_upload) = current_map
            .get(&key)
            .ok_or(InvariantViolation { rule: "d" })?;
        if before_read == cell.can_read && before_upload == cell.can_upload {
            continue;
        }
        diffs.push(PermissionCellDiff {
            key,
            role: cell.role.clone(),
            access_level: cell.access_level.clone(),
            before_read,
            before_upload,
            after_read: cell.can_read,
            after_upload: cell.can_upload,
        });
    }

    if diffs.is_empty() {
        return Err(InvariantViolation { rule: "e" });
    }

    Ok(diffs)
}

/// Evaluates file/folder read access per `db/schema.sql` (`permissions` + owner/team rules).
/// Note: `private` items are strictly owner-only — Admins do NOT bypass `private`.
pub fn can_read_item(
    role: &str,
    user_id: i64,
    user_team_id: Option<i64>,
    perms: &[PermissionSpec],
    item_level: &str,
    item_team_id: Option<i64>,
    item_owner_id: i64,
) -> bool {
    if item_level == LEVEL_PRIVATE {
        return item_owner_id == user_id;
    }

    let perm_allows = perms
        .iter()
        .find(|p| p.access_level == item_level)
        .is_some_and(|p| p.can_read);
    if !perm_allows {
        return false;
    }

    if item_level == LEVEL_TEAM {
        return role == ROLE_ADMIN
            || (user_team_id.is_some() && user_team_id == item_team_id);
    }

    true
}

/// Returns whether a role has upload capability on at least one access level (never Guest).
pub fn can_upload_at_all(role: &str, perms: &[PermissionSpec]) -> bool {
    role != ROLE_GUEST && perms.iter().any(|p| p.can_upload)
}

/// Evaluates whether a user may upload a file or create a folder with `(level, target_team_id)`.
pub fn can_upload_level(
    role: &str,
    user_team_id: Option<i64>,
    perms: &[PermissionSpec],
    level: &str,
    target_team_id: Option<i64>,
) -> bool {
    let perm_allows = perms
        .iter()
        .find(|p| p.access_level == level)
        .is_some_and(|p| p.can_upload);
    if !perm_allows {
        return false;
    }

    match level {
        LEVEL_TEAM => {
            target_team_id.is_some() && (role == ROLE_ADMIN || user_team_id == target_team_id)
        }
        LEVEL_PRIVATE => target_team_id.is_none(),
        LEVEL_PUBLIC | LEVEL_INTERNAL | LEVEL_ADMIN_ONLY => target_team_id.is_none(),
        _ => false,
    }
}

/// Evaluates whether a user can edit metadata, share, delete, or restore a file/folder.
pub fn can_edit_or_delete_item(
    role: &str,
    user_id: i64,
    user_team_id: Option<i64>,
    item_level: &str,
    item_team_id: Option<i64>,
    item_owner_id: i64,
) -> bool {
    if item_level == LEVEL_PRIVATE {
        return item_owner_id == user_id;
    }
    match role {
        ROLE_ADMIN => true,
        ROLE_MANAGER => {
            item_owner_id == user_id
                || (item_level == LEVEL_TEAM
                    && user_team_id.is_some()
                    && user_team_id == item_team_id)
        }
        ROLE_EMPLOYEE => item_owner_id == user_id,
        _ => false,
    }
}

/// Enforces folder containment invariant: child access level >= parent access level,
/// and matching `team_id` when both are `team`.
pub fn folder_fits_under(
    parent_level: &str,
    parent_team_id: Option<i64>,
    child_level: &str,
    child_team_id: Option<i64>,
) -> bool {
    let (Some(pr), Some(cr)) = (
        access_level_rank(parent_level),
        access_level_rank(child_level),
    ) else {
        return false;
    };
    if cr < pr {
        return false;
    }
    if parent_level == LEVEL_TEAM && child_level == LEVEL_TEAM {
        return parent_team_id.is_some() && parent_team_id == child_team_id;
    }
    true
}

pub fn can_fetch(role: &str) -> bool {
    matches!(role, ROLE_ADMIN | ROLE_MANAGER)
}

pub fn can_community_write(role: &str) -> bool {
    role != ROLE_GUEST && is_valid_role(role)
}

/// 경영통계(FP&A) 열람 권한: 관리자·팀장만. 사업장 손익·자금 등 경영 수치를 담는다.
pub fn can_view_fpa(role: &str) -> bool {
    matches!(role, ROLE_ADMIN | ROLE_MANAGER)
}

/// Product space authorization matching `src/site/ProductSpaceAuthz.php` 1:1.
pub mod product_authz {
    use super::can_community_write;

    pub const ROLES: &[&str] = &["owner", "admin", "editor", "member", "viewer"];

    pub fn is_valid_space_role(role: &str) -> bool {
        ROLES.contains(&role)
    }

    pub fn read(member_active: bool) -> bool {
        member_active
    }

    pub fn write(user_role: &str, acting: bool, space_status: &str, member_active: bool, space_role: &str) -> bool {
        read(member_active)
            && space_status == "active"
            && can_community_write(user_role)
            && !acting
            && matches!(space_role, "owner" | "admin" | "editor" | "member")
    }

    pub fn manage(user_role: &str, acting: bool, space_status: &str, member_active: bool, space_role: &str) -> bool {
        write(user_role, acting, space_status, member_active, space_role)
            && matches!(space_role, "owner" | "admin")
    }

    pub fn owner(user_role: &str, acting: bool, member_active: bool, space_role: &str) -> bool {
        read(member_active)
            && space_role == "owner"
            && can_community_write(user_role)
            && !acting
    }

    pub fn edit_home(user_role: &str, acting: bool, space_status: &str, member_active: bool, space_role: &str) -> bool {
        write(user_role, acting, space_status, member_active, space_role)
            && matches!(space_role, "owner" | "admin" | "editor")
    }

    pub fn create_item(
        user_role: &str,
        acting: bool,
        space_status: &str,
        member_active: bool,
        space_role: &str,
        kind: &str,
    ) -> bool {
        write(user_role, acting, space_status, member_active, space_role)
            && (kind != "notice" || matches!(space_role, "owner" | "admin" | "editor"))
    }

    pub fn edit_item(
        user_id: i64,
        user_role: &str,
        acting: bool,
        space_status: &str,
        member_active: bool,
        space_role: &str,
        item_kind: &str,
        item_created_by: i64,
    ) -> bool {
        create_item(user_role, acting, space_status, member_active, space_role, item_kind)
            && (item_created_by == user_id || matches!(space_role, "owner" | "admin" | "editor"))
    }

    pub fn change_member(
        user_role: &str,
        acting: bool,
        space_status: &str,
        member_active: bool,
        actor_space_role: &str,
        old_role: &str,
        new_role: &str,
    ) -> bool {
        if !manage(user_role, acting, space_status, member_active, actor_space_role) || new_role == "owner" {
            return false;
        }
        actor_space_role == "owner" || (!matches!(old_role, "owner" | "admin") && new_role != "admin")
    }

    pub fn invite(
        user_role: &str,
        acting: bool,
        space_status: &str,
        member_active: bool,
        actor_space_role: &str,
        invite_role: &str,
    ) -> bool {
        manage(user_role, acting, space_status, member_active, actor_space_role)
            && matches!(invite_role, "admin" | "editor" | "member" | "viewer")
            && (invite_role != "admin" || actor_space_role == "owner")
    }
}

pub fn uploadable_levels(perms: &[PermissionSpec]) -> Vec<&'static str> {
    LEVEL_ORDER
        .iter()
        .copied()
        .filter(|lvl| perms.iter().any(|p| p.access_level == *lvl && p.can_upload))
        .collect()
}

pub fn token_scopes_for(perms: &[PermissionSpec], mfa_enabled: bool) -> Vec<&'static str> {
    let can_upload = !uploadable_levels(perms).is_empty();
    let mut allowed = vec!["read"];
    if can_upload {
        allowed.extend([
            "upload",
            "delete",
            "community.read",
            "community.write",
            "travel.read",
            "travel.write",
            "diagnostics.write",
        ]);
        if mfa_enabled {
            allowed.push("session.open");
        }
    }
    TOKEN_SCOPE_ATOMS
        .iter()
        .copied()
        .filter(|atom| allowed.contains(atom))
        .collect()
}

pub fn scope_atoms(scope: &str) -> Vec<&str> {
    scope.split('+').filter(|s| !s.is_empty()).collect()
}

pub fn scope_has_session_open(scope: &str) -> bool {
    scope_atoms(scope).contains(&"session.open")
}

pub fn token_scope_allows(scope: &str, required_atom: &str) -> bool {
    scope_atoms(scope).contains(&required_atom)
}

pub fn normalize_scope(raw_atoms: &[String]) -> Result<String, &'static str> {
    if raw_atoms.is_empty() {
        return Err("토큰 범위를 하나 이상 선택해야 합니다");
    }
    let mut selected: Vec<&'static str> = Vec::new();
    for raw in raw_atoms {
        let trimmed = raw.trim();
        let Some(&atom) = TOKEN_SCOPE_ATOMS.iter().find(|&&a| a == trimmed) else {
            return Err("허용되지 않은 토큰 범위가 포함되어 있습니다");
        };
        if !selected.contains(&atom) {
            selected.push(atom);
        }
    }
    if selected.contains(&"assistant.run") {
        if selected.len() > 1 {
            return Err("assistant.run 범위는 다른 범위와 함께 사용할 수 없습니다");
        }
        return Ok("assistant.run".to_string());
    }

    // Expand dependencies matching Authz::normalizeScope
    let has_delete = selected.contains(&"delete");
    let has_upload = selected.contains(&"upload");
    let has_comm_write = selected.contains(&"community.write");
    let has_travel_write = selected.contains(&"travel.write");
    let mut add = |atom: &'static str| {
        if !selected.contains(&atom) {
            selected.push(atom);
        }
    };
    if has_delete {
        add("read");
        add("upload");
    }
    if has_upload {
        add("read");
    }
    if has_comm_write {
        add("community.read");
    }
    if has_travel_write {
        add("travel.read");
    }

    let ordered: Vec<&'static str> = TOKEN_SCOPE_ATOMS
        .iter()
        .copied()
        .filter(|a| selected.contains(a))
        .collect();
    Ok(ordered.join("+"))
}

pub const REAUTH_POLICIES: &[&str] = &["user.manage", "org.manage", "audit.read", "role:Admin"];

pub const TOKEN_SESSION_REAUTH_POLICIES: &[&str] = &[
    "user.manage",
    "org.manage",
    "audit.read",
    "role:Admin",
    "file.delete",
];

pub const TOKEN_SESSION_REAUTH_ROUTES: &[&str] = &[
    "DELETE /community/api/pages/{id}/hide",
    "POST /community/api/comments/{id}/hide",
    "DELETE /community/api/comments/{id}/hide",
    "PUT /community/api/pages/{id}/shares/{username}",
    "DELETE /community/api/pages/{id}/shares/{username}",
    "POST /community/api/pages/{id}/handover",
];

pub fn requires_reauth(policy: &str, route_pattern: &str, origin: &str) -> bool {
    if REAUTH_POLICIES.contains(&policy) {
        return true;
    }
    if origin == "token" {
        return TOKEN_SESSION_REAUTH_POLICIES.contains(&policy)
            || TOKEN_SESSION_REAUTH_ROUTES.contains(&route_pattern);
    }
    false
}

pub fn can_open_session_by_token(role: &str, mfa_enabled: bool, is_active: bool) -> bool {
    is_active && mfa_enabled && role != "Guest"
}

pub fn is_acting_assignable_role(role: &str) -> bool {
    matches!(role, "Manager" | "Employee" | "Guest")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserChangeDecision {
    Allow,
    AllowWithSessionKill,
    Deny(&'static str),
}

pub fn decide_user_change(
    actor_id: i64,
    target_id: i64,
    new_role: Option<&str>,
    new_active: Option<bool>,
    remaining_active_admins: i64,
    target_is_active_admin: bool,
) -> UserChangeDecision {
    let demoting_role = new_role.is_some_and(|r| r != "Admin");
    let deactivating = new_active == Some(false);
    if actor_id == target_id && (demoting_role || deactivating) {
        return UserChangeDecision::Deny("self_demote_or_disable");
    }
    if target_is_active_admin && (demoting_role || deactivating) && remaining_active_admins <= 1 {
        return UserChangeDecision::Deny("last_active_admin");
    }
    if deactivating {
        UserChangeDecision::AllowWithSessionKill
    } else {
        UserChangeDecision::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fpa_view_is_limited_to_admin_and_manager() {
        assert!(can_view_fpa(ROLE_ADMIN));
        assert!(can_view_fpa(ROLE_MANAGER));
        assert!(!can_view_fpa(ROLE_EMPLOYEE));
        assert!(!can_view_fpa(ROLE_GUEST));
        assert!(!can_view_fpa(""));
        assert!(!can_view_fpa("admin"));
    }

    fn admin_perms() -> Vec<PermissionSpec> {
        vec![
            PermissionSpec { access_level: "public".into(), can_read: true, can_upload: true },
            PermissionSpec { access_level: "internal".into(), can_read: true, can_upload: true },
            PermissionSpec { access_level: "team".into(), can_read: true, can_upload: true },
            PermissionSpec { access_level: "admin-only".into(), can_read: true, can_upload: true },
            PermissionSpec { access_level: "private".into(), can_read: false, can_upload: true },
        ]
    }

    #[test]
    fn admin_only_capabilities_match_role() {
        assert!(can_admin(ROLE_ADMIN));
        assert!(can_manage_users(ROLE_ADMIN));
        assert!(can_manage_org(ROLE_ADMIN));
        assert!(can_view_audit(ROLE_ADMIN));

        for r in [ROLE_MANAGER, ROLE_EMPLOYEE, ROLE_GUEST] {
            assert!(!can_admin(r));
            assert!(!can_manage_users(r));
            assert!(!can_manage_org(r));
            assert!(!can_view_audit(r));
        }
    }

    #[test]
    fn private_items_are_strictly_owner_only_even_for_admin() {
        let perms = admin_perms();
        assert!(can_read_item(ROLE_ADMIN, 1, None, &perms, LEVEL_PRIVATE, None, 1));
        assert!(!can_read_item(ROLE_ADMIN, 1, None, &perms, LEVEL_PRIVATE, None, 2));
        assert!(!can_edit_or_delete_item(ROLE_ADMIN, 1, None, LEVEL_PRIVATE, None, 2));
        assert!(can_edit_or_delete_item(ROLE_ADMIN, 1, None, LEVEL_INTERNAL, None, 2));
    }

    #[test]
    fn team_and_folder_hierarchy_enforced() {
        let emp_perms = vec![
            PermissionSpec { access_level: "public".into(), can_read: true, can_upload: true },
            PermissionSpec { access_level: "team".into(), can_read: true, can_upload: true },
            PermissionSpec { access_level: "admin-only".into(), can_read: false, can_upload: false },
        ];
        assert!(can_read_item(ROLE_EMPLOYEE, 5, Some(10), &emp_perms, LEVEL_TEAM, Some(10), 99));
        assert!(!can_read_item(ROLE_EMPLOYEE, 5, Some(11), &emp_perms, LEVEL_TEAM, Some(10), 99));
        assert!(!can_upload_level(ROLE_EMPLOYEE, Some(10), &emp_perms, LEVEL_TEAM, Some(11)));
        assert!(folder_fits_under(LEVEL_INTERNAL, None, LEVEL_TEAM, Some(1)));
        assert!(!folder_fits_under(LEVEL_ADMIN_ONLY, None, LEVEL_INTERNAL, None));
        assert!(!folder_fits_under(LEVEL_TEAM, Some(1), LEVEL_TEAM, Some(2)));
    }

    #[test]
    fn forced_gate_and_permission_invariants_behave_per_spec() {
        assert_eq!(next_forced_step(ROLE_EMPLOYEE, true, false, false), Some("password_change"));
        assert_eq!(next_forced_step(ROLE_ADMIN, false, false, false), Some("mfa_setup"));
        assert_eq!(next_forced_step(ROLE_EMPLOYEE, false, false, true), Some("mfa_setup"));
        assert_eq!(next_forced_step(ROLE_EMPLOYEE, false, false, false), None);

        let base = vec![
            ("Admin", "public", true, true),
            ("Admin", "internal", true, true),
            ("Admin", "team", true, true),
            ("Admin", "admin-only", true, true),
            ("Manager", "public", true, true),
            ("Manager", "internal", true, true),
            ("Manager", "team", true, true),
            ("Manager", "admin-only", false, false),
            ("Employee", "public", true, true),
            ("Employee", "internal", true, true),
            ("Employee", "team", true, false),
            ("Employee", "admin-only", false, false),
            ("Guest", "public", true, false),
            ("Guest", "internal", false, false),
            ("Guest", "team", false, false),
            ("Guest", "admin-only", false, false),
        ];

        assert_eq!(
            validate_permission_matrix_changes(
                &base,
                &[PermissionCellChange {
                    role: "Admin".into(),
                    access_level: "public".into(),
                    can_read: false,
                    can_upload: false,
                }]
            )
            .unwrap_err()
            .rule,
            "a"
        );
        assert_eq!(
            validate_permission_matrix_changes(
                &base,
                &[PermissionCellChange {
                    role: "Guest".into(),
                    access_level: "internal".into(),
                    can_read: false,
                    can_upload: true,
                }]
            )
            .unwrap_err()
            .rule,
            "b"
        );
        assert_eq!(
            validate_permission_matrix_changes(
                &base,
                &[PermissionCellChange {
                    role: "Guest".into(),
                    access_level: "admin-only".into(),
                    can_read: true,
                    can_upload: false,
                }]
            )
            .unwrap_err()
            .rule,
            "c"
        );
        assert_eq!(
            validate_permission_matrix_changes(
                &base,
                &[PermissionCellChange {
                    role: "Guest".into(),
                    access_level: "private".into(),
                    can_read: true,
                    can_upload: false,
                }]
            )
            .unwrap_err()
            .rule,
            "d"
        );
        assert_eq!(
            validate_permission_matrix_changes(
                &base,
                &[PermissionCellChange {
                    role: "Guest".into(),
                    access_level: "public".into(),
                    can_read: true,
                    can_upload: false,
                }]
            )
            .unwrap_err()
            .rule,
            "e"
        );
        assert_eq!(
            validate_permission_matrix_changes(
                &base,
                &[PermissionCellChange {
                    role: "Guest".into(),
                    access_level: "team".into(),
                    can_read: true,
                    can_upload: false,
                }]
            )
            .unwrap_err()
            .rule,
            "f"
        );

        let ok = validate_permission_matrix_changes(
            &base,
            &[PermissionCellChange {
                role: "Employee".into(),
                access_level: "team".into(),
                can_read: true,
                can_upload: true,
            }],
        )
        .expect("monotonic upload toggle should succeed");
        assert_eq!(ok.len(), 1);
        assert!(ok[0].after_upload);
    }

    #[test]
    fn token_scope_helpers_match_contract() {
        let perms = admin_perms();
        let scopes_no_mfa = token_scopes_for(&perms, false);
        assert!(scopes_no_mfa.contains(&"read"));
        assert!(scopes_no_mfa.contains(&"upload"));
        assert!(!scopes_no_mfa.contains(&"session.open"));

        let scopes_mfa = token_scopes_for(&perms, true);
        assert!(scopes_mfa.contains(&"session.open"));

        assert_eq!(
            normalize_scope(&["delete".into(), "community.write".into()]).unwrap(),
            "read+upload+delete+community.read+community.write"
        );
        assert_eq!(
            normalize_scope(&["assistant.run".into()]).unwrap(),
            "assistant.run"
        );
        assert!(normalize_scope(&["assistant.run".into(), "read".into()]).is_err());
        assert!(token_scope_allows("read+upload", "upload"));
        assert!(!token_scope_allows("read+upload", "delete"));
        assert!(scope_has_session_open("read+session.open"));
        assert!(can_fetch(ROLE_ADMIN));
        assert!(can_fetch(ROLE_MANAGER));
        assert!(!can_fetch(ROLE_EMPLOYEE));
    }
}
