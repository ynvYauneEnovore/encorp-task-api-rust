use std::{collections::BTreeSet, str::FromStr};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

macro_rules! permissions {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
        pub enum Permission {
            $(#[serde(rename = $name)] $variant),+
        }

        impl Permission {
            pub const ALL: &'static [Permission] = &[$(Permission::$variant),+];

            pub const fn as_str(self) -> &'static str {
                match self { $(Permission::$variant => $name),+ }
            }
        }
    };
}

permissions! {
    TenantUpdate => "tenant:update",
    MembershipRead => "membership:read",
    MembershipManage => "membership:manage",
    ProjectRead => "project:read",
    ProjectCreate => "project:create",
    ProjectUpdate => "project:update",
    ProjectDelete => "project:delete",
    TaskRead => "task:read",
    TaskCreate => "task:create",
    TaskUpdate => "task:update",
    TaskDelete => "task:delete",
    CommentCreate => "comment:create",
    ReportRead => "report:read",
    AuditRead => "audit:read",
    IntegrationManage => "integration:manage",
    WebRead => "web:read",
    WebWrite => "web:write",
    WebModerate => "web:moderate",
}

impl FromStr for Permission {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, ()> {
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.as_str() == value)
            .ok_or(())
    }
}

/// Rol de una persona dentro de una organización.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum Role {
    Admin,
    Manager,
    User,
    Viewer,
}

/// La columna es un `ENUM` de MariaDB y sqlx la entrega como texto.
impl TryFrom<String> for Role {
    type Error = UnknownRole;

    fn try_from(value: String) -> Result<Self, UnknownRole> {
        match value.as_str() {
            "ADMIN" => Ok(Self::Admin),
            "MANAGER" => Ok(Self::Manager),
            "USER" => Ok(Self::User),
            "VIEWER" => Ok(Self::Viewer),
            _ => Err(UnknownRole(value)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("rol desconocido: {0}")]
pub struct UnknownRole(String);

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "ADMIN",
            Self::Manager => "MANAGER",
            Self::User => "USER",
            Self::Viewer => "VIEWER",
        }
    }

    pub fn permissions(self) -> &'static [Permission] {
        use Permission::*;
        match self {
            Role::Admin => Permission::ALL,
            Role::Manager => &[
                MembershipRead,
                ProjectRead,
                ProjectCreate,
                ProjectUpdate,
                TaskRead,
                TaskCreate,
                TaskUpdate,
                TaskDelete,
                CommentCreate,
                ReportRead,
            ],
            Role::User => &[
                ProjectRead,
                TaskRead,
                TaskCreate,
                TaskUpdate,
                CommentCreate,
                ReportRead,
            ],
            Role::Viewer => &[ProjectRead, TaskRead],
        }
    }
}

/// Permisos del rol más los concedidos aparte a la membresía. Un permiso
/// guardado que ya no existe en el código se ignora.
pub fn effective<'a>(role: Role, extra: impl IntoIterator<Item = &'a str>) -> BTreeSet<Permission> {
    role.permissions()
        .iter()
        .copied()
        .chain(extra.into_iter().filter_map(|name| name.parse().ok()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_is_read_only() {
        let granted = effective(Role::Viewer, []);
        assert!(granted.iter().all(|p| p.as_str().ends_with(":read")));
    }

    #[test]
    fn only_admin_manages_members_and_reads_audit() {
        for role in [Role::Manager, Role::User, Role::Viewer] {
            let granted = effective(role, []);
            assert!(!granted.contains(&Permission::MembershipManage));
            assert!(!granted.contains(&Permission::AuditRead));
        }
        assert_eq!(effective(Role::Admin, []).len(), Permission::ALL.len());
    }

    #[test]
    fn extra_grants_add_up_and_unknown_ones_are_ignored() {
        let granted = effective(Role::User, ["web:write", "nope:nope"]);
        assert!(granted.contains(&Permission::WebWrite));
        assert_eq!(granted.len(), Role::User.permissions().len() + 1);
    }

    #[test]
    fn names_round_trip() {
        for permission in Permission::ALL {
            assert_eq!(permission.as_str().parse(), Ok(*permission));
        }
    }
}
