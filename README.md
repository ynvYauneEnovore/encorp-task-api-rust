# WORKER API en Rust

> **Experimental.** Reescritura de la API de WORKER. Todavía no reemplaza a la versión en uso.

## Tecnología

| Pieza | Uso |
|---|---|
| [Axum](https://docs.rs/axum) + Tokio | Framework web |
| [sqlx](https://docs.rs/sqlx) | SQL directo sobre MariaDB y migraciones |
| jsonwebtoken | Verificación de tokens de Keycloak |
| utoipa + Scalar | Documentación en `/reference` |

## Uso local

Requiere Rust 1.94 o posterior y MariaDB 10.10 o posterior.

```bash
cp .env.example .env
```

```bash
cargo run
```

Las migraciones se aplican al arrancar. Para las pruebas, `DATABASE_URL` debe apuntar a un usuario que pueda crear bases de datos: cada prueba usa la suya.

```bash
DATABASE_URL=mysql://usuario:clave@127.0.0.1:3306/etask_dev cargo test
```

## Convenciones

- Rutas versionadas en `/v1`.
- Respuestas: `{ "data": … }`; las listas agregan `meta` con `page`, `limit` y `total`.
- Errores: `application/problem+json` (RFC 9457). El frontend debe usar `code`, que es estable; `detail` es para personas.
- Un PR por módulo y un commit por archivo, con mensajes en español.
- Nunca se suben datos ni volcados: solo migraciones.
