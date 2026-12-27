/// Enumeración guardada como texto en la base y en JSON, con un solo nombre
/// para ambos. sqlx entrega los `ENUM` de MariaDB como texto.
#[macro_export]
macro_rules! text_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

        $crate::text_schema!($name: $($text),+);

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::text_enum::UnknownValue;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                match value.as_str() {
                    $($text => Ok(Self::$variant),)+
                    _ => Err($crate::text_enum::UnknownValue(value)),
                }
            }
        }
    };
}

/// Documenta la enumeración con los textos que viajan en JSON. El derivado de
/// utoipa no lee un `rename` que llega desde una macro y publicaría el nombre interno.
#[macro_export]
macro_rules! text_schema {
    ($name:ident: $($text:literal),+) => {
        impl utoipa::PartialSchema for $name {
            fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
                utoipa::openapi::ObjectBuilder::new()
                    .schema_type(utoipa::openapi::schema::Type::String)
                    .enum_values(Some([$($text),+]))
                    .into()
            }
        }

        impl utoipa::ToSchema for $name {}
    };
}

#[derive(Debug, thiserror::Error)]
#[error("valor desconocido en la base: {0}")]
pub struct UnknownValue(pub String);
