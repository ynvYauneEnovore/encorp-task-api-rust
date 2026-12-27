#!/usr/bin/env bash
# Recorre lo básico contra `docker compose up`: entrar, crear una organización, un proyecto y una tarea.
set -euo pipefail
api=http://localhost:3000
keycloak=http://localhost:8080

esperar() { curl --fail --silent --show-error --output /dev/null --retry 90 --retry-delay 2 --retry-all-errors "$1" 2>/dev/null; }
esperar "$keycloak/realms/worker"
esperar "$api/health"

token=$(curl --fail --silent --show-error "$keycloak/realms/worker/protocol/openid-connect/token" \
  -d client_id=worker -d grant_type=password -d username=demo -d password=demo -d scope=openid |
  sed -E 's/.*"access_token":"([^"]+)".*/\1/')

organizacion=
pedir() { # método, ruta, cuerpo
  curl --fail-with-body --silent --show-error -X "$1" "$api$2" -H "Authorization: Bearer $token" \
    -H 'Content-Type: application/json' ${organizacion:+-H "X-Tenant-Id: $organizacion"} ${3:+-d "$3"}
}
id() { grep -oE '"id":"[^"]+"' | head -1 | cut -d'"' -f4; }

pedir PUT /v1/me >/dev/null
organizacion=$(pedir POST /v1/tenants "{\"name\":\"Prueba\",\"subdomain\":\"prueba-$(date +%s)\"}" | id)
proyecto=$(pedir POST /v1/projects '{"name":"Demo","key_code":"DEMO"}' | id)
pedir POST /v1/tasks "{\"project_id\":\"$proyecto\",\"title\":\"Mi primera tarea\"}"
echo
echo "Todo funciona."
