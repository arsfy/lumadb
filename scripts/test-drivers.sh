#!/usr/bin/env bash
# Disposable database servers and an OpenSSH bastion. No host mounts.
set -euo pipefail
mode=${1:---full}
case "$mode" in
    --workflows|--full) ;;
    *) echo "Usage: $0 [--workflows|--full]" >&2; exit 2 ;;
esac
cd "$(dirname "$0")/.."
mysql_id=''
pg_id=''
ssh_id=''
network=''
work=$(mktemp -d /tmp/lumadb-drivers.XXXXXXXX)
cleanup() {
    for id in "$mysql_id" "$pg_id" "$ssh_id"; do
        if [[ -n "$id" ]]; then docker stop -t 3 "$id" >/dev/null || true; fi
    done
    if [[ -n "$network" ]]; then docker network rm "$network" >/dev/null || true; fi
    rm -f "$work/identity" "$work/identity.pub" "$work/known_hosts" "$work/known_hosts.old"
    rmdir "$work"
}
trap cleanup EXIT
export LUMA_DB_TEST_PASSWORD="$(openssl rand -hex 20)"
export MYSQL_ROOT_PASSWORD="$LUMA_DB_TEST_PASSWORD" POSTGRES_PASSWORD="$LUMA_DB_TEST_PASSWORD"
network=$(docker network create "lumadb-test-$(openssl rand -hex 6)")
if [[ "$mode" == --full ]]; then
    export LUMA_SSH_PASSWORD="$(openssl rand -hex 20)"
    export LUMA_TEST_KNOWN_HOSTS="$work/known_hosts" LUMA_SSH_KEY="$work/identity"
    ssh-keygen -q -t ed25519 -f "$LUMA_SSH_KEY" -N "$LUMA_SSH_PASSWORD"
    export LUMA_SSH_PUBLIC="$(cat "$work/identity.pub")"
    ssh_id=$(docker run --rm -d --network "$network" -p 127.0.0.1::22 -e LUMA_SSH_PASSWORD -e LUMA_SSH_PUBLIC alpine:3.21 sh -ec '
        apk add --no-cache openssh-server
        adduser -D tunnel
        printf "tunnel:%s\n" "$LUMA_SSH_PASSWORD" | chpasswd
        mkdir -p /home/tunnel/.ssh
        printf "%s\n" "$LUMA_SSH_PUBLIC" > /home/tunnel/.ssh/authorized_keys
        chown -R tunnel:tunnel /home/tunnel/.ssh
        unset LUMA_SSH_PASSWORD LUMA_SSH_PUBLIC
        ssh-keygen -A
        exec /usr/sbin/sshd -D -e -o PasswordAuthentication=yes -o AllowTcpForwarding=local -o PermitRootLogin=no -o PidFile=/run/lumadb-sshd.pid')
    export LUMA_SSH_PORT="$(docker port "$ssh_id" 22/tcp | cut -d: -f2)"
fi
mysql_id=$(docker run --rm -d --network "$network" --network-alias mysql-db -p 127.0.0.1::3306 -e MYSQL_ROOT_PASSWORD -e MYSQL_DATABASE=lumadb_test mysql:8.4)
pg_id=$(docker run --rm -d --network "$network" --network-alias pg-db -p 127.0.0.1::5432 -e POSTGRES_PASSWORD -e POSTGRES_DB=lumadb_test postgres:17-alpine)
export LUMA_MYSQL_PORT="$(docker port "$mysql_id" 3306/tcp | cut -d: -f2)"
export LUMA_PG_PORT="$(docker port "$pg_id" 5432/tcp | cut -d: -f2)"
for attempt in {1..90}; do
    if [[ -n "$ssh_id" ]] && ! docker exec "$ssh_id" true >/dev/null 2>&1; then
        echo "SSH test container exited" >&2
        exit 1
    fi
    if docker exec "$mysql_id" mysqladmin ping --host=127.0.0.1 --silent >/dev/null 2>&1 &&
       docker exec "$pg_id" pg_isready -h 127.0.0.1 -U postgres -d lumadb_test >/dev/null 2>&1 &&
       { [[ -z "$ssh_id" ]] || docker exec "$ssh_id" test -s /run/lumadb-sshd.pid; }; then
        if [[ "$mode" == --workflows ]]; then
            cargo test --locked --offline driver_integration::data_workflow -- --include-ignored --nocapture --test-threads=1
        else
            cargo test --locked --offline driver_integration -- --include-ignored --nocapture --test-threads=1
        fi
        exit 0
    fi
    sleep 1
done
echo "Timed out waiting for test servers" >&2
exit 1
