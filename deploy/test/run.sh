#!/usr/bin/env bash
# Start a registry like in production, publish a package, lose the machine, and restore the backup.
#
# Usage: deploy/test/run.sh <local|s3> <path of mmmpm>
#
# The argument selects where the registry keeps the files of releases. The images have to exist, or
# are built. The test uses the ports 80 and 443, and volumes of its own.
set -euo pipefail

storage=${1:?Choose local or s3}
mmmpm=$(realpath "${2:?Name the mmmpm executable}")
cd "$(dirname "$0")/.."
work=$(mktemp -d)

export MMMPM_DOMAIN=localhost
export POSTGRES_PASSWORD=test_password
if [ "$storage" = s3 ]; then
    export MMMPM_STORAGE=s3://files AWS_ENDPOINT=http://s3:8333 AWS_ALLOW_HTTP=true
    export AWS_REGION=us-east-1 AWS_ACCESS_KEY_ID=test-key AWS_SECRET_ACCESS_KEY=test-secret
fi

compose() {
    # The empty file replaces a real .env in the same directory.
    docker compose -p mmmpm-test --env-file /dev/null -f compose.yml -f test/compose.yml "$@"
}
finish() {
    status=$?
    [ $status -eq 0 ] || compose logs --tail 30 caddy server postgres backup
    compose down --volumes --timeout 2 >/dev/null 2>&1
    rm -rf "$work"
    exit $status
}
trap finish EXIT
step() { echo "== $*"; }
expect_failure() { # <text of the message> <command>...
    local text=$1 output
    shift
    if output=$("$@" 2>&1); then
        echo "This should have failed: $*"
        return 1
    fi
    grep -qF "$text" <<<"$output" || { echo "$output"; return 1; }
}

start() {
    compose up -d --wait --wait-timeout 90
    # Caddy signs the certificate of localhost with a certificate authority of its own.
    until compose exec -T caddy cat /data/caddy/pki/authorities/local/root.crt >"$work/ca.crt" 2>/dev/null; do
        sleep 0.2
    done
    curl -fsS --noproxy localhost --retry 20 --retry-all-errors --retry-delay 1 \
        --cacert "$work/ca.crt" https://localhost/health
    echo
}

client() ( # <directory> <arguments>...
    cd "$work/$1"
    shift
    export SSL_CERT_FILE=$work/ca.crt NO_PROXY=localhost MMMPM_REGISTRY=https://localhost
    export MMMPM_KEY_FILE=$work/key MMMPM_KEY_PASSPHRASE=test MMMPM_CACHE_DIR=$work/cache
    "$mmmpm" "$@"
)

package() { # <name> <more lines of the manifest>
    mkdir "$work/$1"
    printf 'name = "%s"\nversion = "1.0.0"\nauthors = ["test"]\nlicense = "MIT"\ntype = "library"\n%s\n' "$1" "$2" >"$work/$1/mmmpm.toml"
    echo 'fn one(){ 1.0 }' >"$work/$1/$1.mmm"
}

step "Start the registry, and publish a package of 25 MB"
start
[ "$(curl -s --noproxy localhost -o /dev/null -w '%{http_code}' http://localhost/health)" = 308 ]
package kick 'assets = ["kick.wav"]'
head -c 25000001 /dev/urandom >"$work/kick/kick.wav"
client kick key new
client kick publish

step "Back up"
package spam ''
client spam publish
compose exec -T backup mmmpm-backup backup
compose exec -T server mmmpm-server remove spam --reason test --yes
# A file of a removed release stays in the backup, but is not restored.
sleep 1
compose exec -T backup mmmpm-backup backup | tee "$work/log"
grep -q "with 2 files" "$work/log"
compose exec -T backup mmmpm-backup verify --content
compose exec -T backup mmmpm-backup healthy
expect_failure "The database is in use" compose exec -T backup mmmpm-backup restore

step "Refuse to delete a registry"
compose stop server
expect_failure "has 2 names" compose exec -T backup mmmpm-backup restore
newest=$(compose exec -T backup mmmpm-backup list | tail -n 1)
compose exec -T backup mmmpm-backup restore --replace "$newest"

step "Notice a lost database"
compose stop postgres
expect_failure "psql: error" compose exec -T backup mmmpm-backup backup
compose up -d --wait postgres
compose exec -T postgres psql -q -U mmmpm mmmpm_registry -c 'TRUNCATE works CASCADE'
expect_failure "Was the database lost?" compose exec -T backup mmmpm-backup backup

step "Lose everything except the backup"
compose rm -fsv caddy server backup postgres
docker volume rm mmmpm-test_{caddy_data,caddy_config,files,postgres_data,backup_state} >/dev/null
if [ "$storage" = s3 ]; then
    compose run --rm -T --no-deps --entrypoint rclone \
        -e RCLONE_CONFIG_BACKUP_PROVIDER=Other backup delete backup:files
fi

step "Restore"
compose run --rm -T backup restore
start
package song ''
client song add kick
client song install
# mmmpm_packages contains a link to the entry file, and the asset is next to that file.
cmp "$work/kick/kick.wav" "$(dirname "$(realpath "$work/song/mmmpm_packages/kick.mmm")")/kick.wav"

step "Notice files that are missing or damaged in the backup"
rclone() { compose exec -T backup rclone "$@"; }
# The file of the removed package is also in the backup, but nothing needs it.
file=sha256/$(sha256sum "$work/kick/kick.wav" | cut -d ' ' -f 1)
compose exec -T backup sh -c "echo damaged | rclone rcat 'backup:backup/registry/files/$file'"
expect_failure "are damaged" compose exec -T backup mmmpm-backup verify --content
rclone deletefile "backup:backup/registry/files/$file"
expect_failure "lacks the files" compose exec -T backup mmmpm-backup verify

echo "All steps succeeded"
