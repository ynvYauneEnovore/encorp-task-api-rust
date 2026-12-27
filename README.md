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

## Módulos

| Rutas | Qué hacen |
|---|---|
| `/v1/me` | Perfil, preferencias, foto, avisos y teléfonos |
| `/v1/tenants`, `/v1/tenant`, `/v1/members` | Organizaciones, personas, roles y permisos |
| `/v1/projects`, `/v1/milestones` | Proyectos, equipo e hitos |
| `/v1/tasks` | Tareas, comentarios, adjuntos y tiempo |
| `/v1/templates` | Plantillas y tareas que se repiten |
| `/v1/reports` | Avance y horas, también en Excel y PDF |
| `/v1/activity`, `/v1/audit` | Lo que pasó y quién lo hizo |
| `/v1/commits`, `/v1/repositories`, `/v1/github`, `/webhooks/github` | Commits que crean o cierran tareas |
| `/v1/ai` | Explicaciones de commits y su consumo |
| `/v1/web` | Administración del sitio: blog, testimonios, comentarios y mensajes |
| `/v1/site` | Lectura pública y formularios del sitio, sin sesión |
| Socket.IO | Cambios en vivo |

La lista completa está en `/reference`. Las integraciones son opcionales: cada una se activa con sus variables, explicadas en `.env.example`.

## Despliegue

Cada cambio en `main` publica la imagen para `linux/amd64` en GitHub Packages, después de probar que arranca:

```bash
docker run --env-file .env -p 3000:3000 ghcr.io/ynvyauneenovore/encorp-task-api-rust:latest
```

Dentro del contenedor, `localhost` es el propio contenedor: `DB_HOST` debe apuntar al servidor de la base.

El mismo flujo anota la imagen nueva en `k8s/despliegue.yaml`, y Argo CD la lleva al clúster. Se prepara una sola vez:

1. Crear el secreto `encorp-task-api-rust-env` en el espacio `ynvbo` con las variables de `.env.example`. **Las migraciones se aplican solas al arrancar**, así que `DB_DATABASE` debe ser una base propia o una copia, nunca la de otra API en uso.
2. Aplicar `k8s/argocd/aplicacion.yaml`.

El servicio interno es `encorp-task-api-rust:3000`; no recibe tráfico de fuera hasta que se le asigne un dominio.

Debe correr **una sola réplica**: los cambios en vivo y los límites de peticiones se guardan en memoria.

## Convenciones

- Rutas versionadas en `/v1`.
- Respuestas: `{ "data": … }`; las listas agregan `meta` con `page`, `limit` y `total`.
- Errores: `application/problem+json` (RFC 9457). El frontend debe usar `code`, que es estable; `detail` es para personas.
- Un PR por módulo y un commit por archivo, con mensajes en español.
- Nunca se suben datos ni volcados: solo migraciones.
