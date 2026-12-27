//! Modelo de acceso: Keycloak dice quién es la persona; el rol de su membresía
//! dice qué puede hacer en cada organización.

mod context;
mod permission;

pub use context::{Actor, TenantContext, TenantSlot};
pub use permission::{Permission, Role, effective};
