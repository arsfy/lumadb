#!/usr/bin/env bash
# Isolated, disposable MySQL and PostgreSQL instances. No host data mounts.
set -euo pipefail
cd "$(dirname "$0")/.."
mysql_id=''
pg_id=''
cleanup() {
    if [[ -n "$mysql_id" ]]; then docker stop -t 3 "$mysql_id" >/dev/null || true; fi
    if [[ -n "$pg_id" ]]; then docker stop -t 3 "$pg_id" >/dev/null || true; fi
}
trap cleanup EXIT
export LUMA_DB_TEST_PASSWORD="$(openssl rand -hex 20)"
export MYSQL_ROOT_PASSWORD="$LUMA_DB_TEST_PASSWORD" POSTGRES_PASSWORD="$LUMA_DB_TEST_PASSWORD"
mysql_id=$(docker run --rm -d -p 127.0.0.1::3306 -e MYSQL_ROOT_PASSWORD -e MYSQL_DATABASE=lumadb_test mysql:8.4)
pg_id=$(docker run --rm -d -p 127.0.0.1::5432 -e POSTGRES_PASSWORD -e POSTGRES_DB=lumadb_test postgres:17-alpine)
export LUMA_MYSQL_PORT="$(docker port "$mysql_id" 3306/tcp | cut -d: -f2)"
export LUMA_PG_PORT="$(docker port "$pg_id" 5432/tcp | cut -d: -f2)"
for attempt in {1..90}; do
    if docker exec "$mysql_id" mysqladmin ping --host=127.0.0.1 --silent >/dev/null 2>&1 &&
       docker exec "$pg_id" pg_isready -h 127.0.0.1 -U postgres -d lumadb_test >/dev/null 2>&1; then
        cargo test --locked --offline driver_integration -- --ignored --nocapture --test-threads=1
        exit 0
    fi
    sleep 1
done
echo "Timed out waiting for test databases" >&2
exit 1
