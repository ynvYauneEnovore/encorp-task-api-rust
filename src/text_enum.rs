/// Enumeración guardada como texto en la base y en JSON, con un solo nombre
/// para ambos. sqlx entrega los `ENUM` de MariaDB como texto.
#[macro_export]
macro_rules! text_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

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

#[derive(Debug, thiserror::Error)]
#[error("valor desconocido en la base: {0}")]
pub struct UnknownValue(pub String);
