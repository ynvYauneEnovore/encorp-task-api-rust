# WORKER API

[![Verificar](https://github.com/ynvYauneEnovore/encorp-task-api-rust/actions/workflows/verificar.yml/badge.svg?branch=main)](https://github.com/ynvYauneEnovore/encorp-task-api-rust/actions/workflows/verificar.yml)
[![Imagen Docker](https://github.com/ynvYauneEnovore/encorp-task-api-rust/actions/workflows/imagen.yml/badge.svg?branch=main)](https://github.com/ynvYauneEnovore/encorp-task-api-rust/actions/workflows/imagen.yml)
[![Licencia MIT](https://img.shields.io/badge/licencia-MIT-blue.svg)](LICENSE)
[![Rust 1.94+](https://img.shields.io/badge/rust-1.94%2B-orange.svg)](https://www.rust-lang.org)

API para gestionar el trabajo de un equipo: proyectos, tareas, tiempo, reportes y cambios en vivo. Conecta los commits de GitHub con las tareas y también administra el blog y los mensajes de un sitio web. Está escrita en Rust con Axum y MariaDB.

*Task management API for teams, written in Rust: multi-tenant projects and tasks, time tracking, live updates, GitHub commits linked to tasks, and Excel/PDF reports. Documentation is in Spanish; issues in English are welcome.*

> **Experimental.** Las rutas y las tablas todavía pueden cambiar entre versiones.

## Qué hace

- **Varias organizaciones** en una misma instalación, con roles y permisos propios en cada una.
- **Tareas** con subtareas, dependencias, comentarios, adjuntos, hitos, historial y tiempo trabajado.
- **Plantillas** que crean tareas de forma periódica.
- **GitHub:** un commit puede crear una tarea o cerrarla, por ejemplo con `cierra WEB-12`. Gemini puede explicarlo en español e inglés.
- **Avisos** dentro de la aplicación, por correo y al teléfono.
- **Reportes** en Excel y PDF, e importación de tareas desde Excel o CSV.
- **Cambios en vivo** con Socket.IO.
- **Sitio web:** blog, testimonios, comentarios y formulario de contacto, con protección contra spam.

GitHub, Gemini, el correo, los avisos al teléfono y el sitio son opcionales: cada uno se activa con sus variables.

## Empezar

Solo necesitas [Docker](https://docs.docker.com/get-docker/). Esto levanta la API, la base de datos y el inicio de sesión:

```bash
git clone https://github.com/ynvYauneEnovore/encorp-task-api-rust.git
```

```bash
cd encorp-task-api-rust
```

```bash
docker compose up -d
```

La primera vez tarda, porque descarga las imágenes. Para comprobar que quedó bien, este script inicia sesión y crea una organización, un proyecto y una tarea:

```bash
./docker/probar.sh
```

| Dirección | Qué es | Entrar con |
|---|---|---|
| <http://localhost:3000/reference> | Documentación para probar cada ruta | Un token |
| <http://localhost:8080> | Keycloak, para crear personas y clientes | `admin` / `admin` |
| `localhost:3307` | MariaDB, base `worker` | `root` / `worker` |

La persona de prueba es `demo`, con clave `demo`, y administra la plataforma. Este comando devuelve su token en `access_token`:

```bash
curl http://localhost:8080/realms/worker/protocol/openid-connect/token -d client_id=worker -d grant_type=password -d username=demo -d password=demo
```

Para apagar todo, usa `docker compose down`; los datos se conservan. Las claves son de ejemplo: no uses `compose.yml` en un servidor.

### Desarrollar

Con [Rust](https://rustup.rs) 1.94 o posterior puedes correr tu propio código. Deja la base y Keycloak en Docker y detén la API:

```bash
docker compose stop api
```

Copia `.env.example` a `.env` y completa `DB_PORT=3307`, `DB_USERNAME=root`, `DB_PASSWORD=worker`, `DB_DATABASE=worker`, `KEYCLOAK_AUTH_SERVER_URL=http://localhost:8080`, `KEYCLOAK_REALM=worker` y `KEYCLOAK_CLIENT_ID=worker`. El puerto 3000 lo reserva Docker, así que usa otro, como `PORT=3001`.

```bash
cargo run
```

### Primer uso con tu propio Keycloak

1. En Keycloak, asigna el rol de realm `ADMIN` a quien administrará la plataforma.
2. Esa persona inicia sesión y llama a `PUT /v1/me`, que registra su perfil.
3. Crea la organización con `POST /v1/tenants` y queda como su primera administradora.
4. El resto del equipo inicia sesión una vez y se agrega con `POST /v1/members`.

```bash
curl -X POST http://localhost:3000/v1/tenants -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" -d '{"name":"Mi empresa","subdomain":"mi-empresa"}'
```

## Configuración

Todas las variables están explicadas en [`.env.example`](.env.example). Estas no pueden faltar:

| Variable | Qué es |
|---|---|
| `DB_HOST`, `DB_USERNAME`, `DB_PASSWORD`, `DB_DATABASE` | Conexión a MariaDB |
| `KEYCLOAK_AUTH_SERVER_URL`, `KEYCLOAK_REALM`, `KEYCLOAK_CLIENT_ID` | Quién emite los tokens |

Los correos del sitio usan el nombre, el enlace y el contacto de las variables `WEB_BRAND_*`.

En producción, define también `CORS_ORIGINS` con la dirección de tu frontend.

## Roles

Cada persona tiene un rol por organización. Se le pueden sumar permisos sueltos sin cambiarle el rol.

| Rol | Puede |
|---|---|
| `ADMIN` | Todo dentro de su organización |
| `MANAGER` | Crear y editar proyectos y tareas, y ver el equipo |
| `USER` | Crear y editar tareas, comentar y ver reportes |
| `VIEWER` | Solo ver proyectos y tareas |

## API

- Las rutas empiezan con `/v1`. Con más de una organización, se elige con la cabecera `X-Tenant-Id`.
- Las respuestas son `{ "data": … }`; las listas agregan `meta` con `page`, `limit` y `total`.
- Los errores siguen el [RFC 9457](https://www.rfc-editor.org/rfc/rfc9457). El campo `code` es estable y sirve para programar; `detail` es para personas.

| Rutas | Qué hacen |
|---|---|
| `/v1/me` | Perfil, preferencias, foto, avisos y teléfonos |
| `/v1/tenants`, `/v1/tenant`, `/v1/members` | Organizaciones, personas, roles y permisos |
| `/v1/projects`, `/v1/milestones` | Proyectos, equipo e hitos |
| `/v1/tasks` | Tareas, comentarios, adjuntos y tiempo |
| `/v1/templates` | Plantillas y tareas que se repiten |
| `/v1/reports` | Avance y horas |
| `/v1/activity`, `/v1/audit` | Lo que pasó y quién lo hizo |
| `/v1/commits`, `/v1/repositories`, `/v1/github`, `/webhooks/github` | Conexión con GitHub |
| `/v1/ai` | Explicaciones de commits y su consumo |
| `/v1/web` | Administración del sitio |
| `/v1/site` | Lectura pública y formularios del sitio, sin sesión |

## Cómo está hecha

| Pieza | Uso |
|---|---|
| [Axum](https://docs.rs/axum) y Tokio | Servidor web |
| [sqlx](https://docs.rs/sqlx) | SQL directo y migraciones |
| jsonwebtoken | Verificación de los tokens de Keycloak |
| utoipa y Scalar | Documentación en `/reference` |
| socketioxide | Cambios en vivo |

El código está en `src/`, con un archivo o carpeta por módulo. `src/access` decide quién puede hacer qué. Las migraciones están en `migrations/` y las pruebas en `tests/`.

## Pruebas

Cada prueba crea su propia base, así que el usuario de `DATABASE_URL` debe poder crear bases. No necesitan Keycloak ni otros servicios: los simulan.

```bash
DATABASE_URL=mysql://root:worker@127.0.0.1:3307/worker cargo test
```

## Despliegue

Cada cambio en `main` publica la imagen para `linux/amd64`, después de probar que arranca:

```bash
docker run --env-file .env -p 3000:3000 ghcr.io/ynvyauneenovore/encorp-task-api-rust:latest
```

Dentro del contenedor, `localhost` es el propio contenedor: `DB_HOST` debe apuntar al servidor de la base.

- **Las migraciones se aplican solas al arrancar.** Haz una copia de la base antes de actualizar, y no la compartas con otra aplicación.
- **Debe correr una sola réplica:** los cambios en vivo y los límites de peticiones se guardan en memoria.

En `k8s/` hay un ejemplo para Kubernetes con Argo CD. El flujo anota ahí cada imagen nueva y Argo CD la despliega. Para usarlo, cambia el espacio `ynvbo` y la imagen por los tuyos, crea el secreto `encorp-task-api-rust-env` con tus variables y aplica una vez `k8s/argocd/aplicacion.yaml`.

## Colaborar

Las ideas, los reportes y los cambios son bienvenidos: empieza por [CONTRIBUTING.md](CONTRIBUTING.md). Los fallos de seguridad van por [un canal privado](SECURITY.md).

## Licencia

[MIT](LICENSE) © 2026 Yovan R. Enovore.
