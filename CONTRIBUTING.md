# Cómo colaborar

Gracias por el interés. Para un cambio grande, abre primero un issue y así lo conversamos antes de que escribas código.

## Preparar el entorno

Sigue [Empezar](README.md#empezar). Para las pruebas basta la base: `docker compose up -d db`.

## Antes de abrir un PR

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
DATABASE_URL=mysql://root:worker@127.0.0.1:3307/worker cargo test
```

## Reglas

- Un PR por tema y un commit por archivo, con mensajes en español: `feat(tareas): permitir subtareas`.
- Cada comportamiento nuevo lleva su prueba.
- Una migración publicada no se edita: se agrega otra.
- Las rutas que leen o cambian datos de una organización pasan por `TenantContext`, que comprueba el acceso.
- Nunca subas datos reales, volcados, claves ni archivos `.env`.

Al enviar un cambio aceptas que se publique con la [licencia MIT](LICENSE).
