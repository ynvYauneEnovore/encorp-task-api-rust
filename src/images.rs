//! Imágenes guardadas en la base: fotos y portadas.

use axum::{
    http::{HeaderName, header},
    response::IntoResponse,
};

use crate::{
    error::{ApiResult, AppError},
    http::Form,
};

/// Tipo real de la imagen según sus primeros bytes, sin fiarse del que declara el cliente.
fn detect(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// Recibe una imagen PNG, JPG o WebP y devuelve su tipo y su contenido.
pub async fn receive(form: Form, max: usize) -> ApiResult<(&'static str, Vec<u8>)> {
    let file = form.file(max).await?;
    let mime = detect(&file.bytes)
        .ok_or_else(|| AppError::invalid("Formato no permitido. Usa PNG, JPG o WebP."))?;
    Ok((mime, file.bytes.into()))
}

/// La dirección cambia con cada imagen nueva, así que el navegador puede guardarla.
pub fn respond((mime, data): (String, Vec<u8>)) -> impl IntoResponse {
    let headers = [
        (header::CONTENT_TYPE, mime),
        (
            header::CACHE_CONTROL,
            "public, max-age=86400, immutable".into(),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "cross-origin".into(),
        ),
    ];
    (headers, data)
}

#[cfg(test)]
mod tests {
    use super::detect;

    #[test]
    fn detects_images_by_content() {
        assert_eq!(detect(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(detect(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(detect(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(detect(b"RIFF\0\0"), None);
        assert_eq!(detect(b"<svg onload=alert(1)>"), None);
        assert_eq!(detect(b""), None);
    }
}
