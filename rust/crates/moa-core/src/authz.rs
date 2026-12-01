pub const ROLE_ADMIN: &str = "Admin";
pub const ROLE_MANAGER: &str = "Manager";
pub const ROLE_EMPLOYEE: &str = "Employee";
pub const ROLE_GUEST: &str = "Guest";

pub const LEVEL_PUBLIC: &str = "public";
pub const LEVEL_INTERNAL: &str = "internal";
pub const LEVEL_TEAM: &str = "team";
pub const LEVEL_ADMIN_ONLY: &str = "admin-only";
pub const LEVEL_PRIVATE: &str = "private";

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
