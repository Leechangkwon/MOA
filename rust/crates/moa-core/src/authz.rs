pub const ROLE_ADMIN: &str = "Admin";
pub const ROLE_MANAGER: &str = "Manager";
pub const ROLE_EMPLOYEE: &str = "Employee";
pub const ROLE_GUEST: &str = "Guest";

pub fn is_valid_role(role: &str) -> bool {
    matches!(role, ROLE_ADMIN | ROLE_MANAGER | ROLE_EMPLOYEE | ROLE_GUEST)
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
