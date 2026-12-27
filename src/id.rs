use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};
use sqlx::{
    Decode, Encode, MySql, Type,
    encode::IsNull,
    error::BoxDynError,
    mysql::{MySqlTypeInfo, MySqlValueRef},
};
use utoipa::ToSchema;
use uuid::{Uuid, fmt::Hyphenated};

/// Identificador de una fila. MariaDB envía sus columnas `uuid` como texto y
/// sqlx espera 16 bytes; este tipo hace la conversión en un solo lugar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(transparent)]
#[schema(value_type = Uuid)]
pub struct Id(pub Uuid);

impl Id {
    /// Identificador nuevo, ordenado por fecha de creación.
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for Id {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for Id {
    type Err = uuid::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(value.trim()).map(Self)
    }
}

impl Type<MySql> for Id {
    fn type_info() -> MySqlTypeInfo {
        <Hyphenated as Type<MySql>>::type_info()
    }

    fn compatible(ty: &MySqlTypeInfo) -> bool {
        <Hyphenated as Type<MySql>>::compatible(ty)
    }
}

impl Encode<'_, MySql> for Id {
    fn encode_by_ref(&self, buffer: &mut Vec<u8>) -> Result<IsNull, BoxDynError> {
        <Hyphenated as Encode<MySql>>::encode_by_ref(&self.0.hyphenated(), buffer)
    }
}

impl<'r> Decode<'r, MySql> for Id {
    fn decode(value: MySqlValueRef<'r>) -> Result<Self, BoxDynError> {
        <Hyphenated as Decode<MySql>>::decode(value).map(|id| Self(id.into()))
    }
}
