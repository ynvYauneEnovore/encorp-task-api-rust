//! Piezas comunes de las rutas: extractores con errores uniformes y sobres de respuesta.

use axum::extract::FromRequestParts;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::error::AppError;

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(AppError))]
pub struct Query<T>(pub T);

#[derive(Serialize, ToSchema)]
pub struct Data<T: ToSchema> {
    pub data: T,
}

#[derive(Serialize, ToSchema)]
pub struct Page<T: ToSchema> {
    pub data: Vec<T>,
    pub meta: PageMeta,
}

#[derive(Serialize, ToSchema)]
pub struct PageMeta {
    pub page: u32,
    pub limit: u32,
    pub total: i64,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Paging {
    /// Página, desde 1.
    pub page: Option<u32>,
    /// Elementos por página (máximo 100).
    pub limit: Option<u32>,
}

impl Paging {
    pub fn page(&self) -> u32 {
        self.page.unwrap_or(1).max(1)
    }

    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(25).clamp(1, 100)
    }

    pub fn offset(&self) -> u64 {
        u64::from(self.page() - 1) * u64::from(self.limit())
    }

    pub fn meta(&self, total: i64) -> PageMeta {
        PageMeta {
            page: self.page(),
            limit: self.limit(),
            total,
        }
    }
}
