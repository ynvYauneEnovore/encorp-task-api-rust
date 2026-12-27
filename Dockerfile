FROM rust:1.94-slim-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
# Compila solo las dependencias para que Docker reutilice esta capa.
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
  && cargo build --release --locked && rm -rf src
COPY src ./src
COPY migrations ./migrations
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

# Sin shell ni gestor de paquetes; ya trae los certificados raíz y corre sin privilegios.
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /app/target/release/encorp-task-api /usr/local/bin/
EXPOSE 3000
CMD ["encorp-task-api"]
