#!/bin/sh
# Back up a registry, and restore it.
#
# A backup has two parts:
#   db/<time>.dump         one dump of the database for each backup
#   files/sha256/<digest>  the files of all releases, which never change
#
# The database is dumped first. A release becomes visible only after its files are stored, so the
# files copied afterwards include all files that the dump refers to.
#
# "set -e" does not work everywhere: a command that fails in a condition, or in a function that is
# called as $(function), does not stop the script. Functions with several steps therefore return
# their result in a variable.
set -euo pipefail

: "${BACKUP_DESTINATION:=/backup}"
: "${BACKUP_INTERVAL_HOURS:=24}"
: "${BACKUP_KEEP_DAYS:=30}"
: "${BACKUP_MAX_DISK_PERCENT:=85}"
: "${MMMPM_STORAGE:=/data/files}"
RETRY_SECONDS=3600
STATE=/state
LOADED=mmmpm_loaded_backup
ONLY_FILES='/sha256/{{[0-9a-f]{64}}}'

usage() {
    cat <<'TEXT'
Usage: mmmpm-backup <command>

  schedule                  back up now, and then in regular intervals
  backup                    back up once
  list                      list the dumps of the database
  verify                    check that the newest dump and all its files can be restored
  verify --content          also download every file and check its digest
  restore [<dump>]          restore the newest or the given dump into an empty registry
  restore --replace <dump>  delete the data of the registry, and restore the dump
TEXT
}

log() { echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*"; }
fail() { log "Error: $*" >&2; exit 1; }

# Connect rclone to the storage of the server, with the settings of the server.
case $MMMPM_STORAGE in
    s3://*)
        STORE="store:${MMMPM_STORAGE#s3://}"
        export RCLONE_CONFIG_STORE_TYPE=s3
        export RCLONE_CONFIG_STORE_ACCESS_KEY_ID="${AWS_ACCESS_KEY_ID:-}"
        export RCLONE_CONFIG_STORE_SECRET_ACCESS_KEY="${AWS_SECRET_ACCESS_KEY:-}"
        export RCLONE_CONFIG_STORE_REGION="${AWS_REGION:-}"
        export RCLONE_CONFIG_STORE_ENDPOINT="${AWS_ENDPOINT:-}"
        export RCLONE_CONFIG_STORE_NO_CHECK_BUCKET=true
        case ${AWS_ENDPOINT:-} in
            '') export RCLONE_CONFIG_STORE_PROVIDER=AWS ;;
            *.r2.cloudflarestorage.com*) export RCLONE_CONFIG_STORE_PROVIDER=Cloudflare ;;
            *) export RCLONE_CONFIG_STORE_PROVIDER=Other ;;
        esac
        ;;
    *) STORE=$MMMPM_STORAGE ;;
esac
STORE=${STORE%/}
DESTINATION=${BACKUP_DESTINATION%/}

query() { # <database> <statement>
    PGOPTIONS='-c client_min_messages=warning' \
        psql -X -q -At -v ON_ERROR_STOP=1 -d "$1" -c "$2"
}

# Names of all dumps. A destination without any backup has no directory (3).
dumps() {
    { rclone lsf "$DESTINATION/db" --files-only --include '*.dump' || [ $? -eq 3 ]; } | sort
}

find_newest_dump() { # sets $dump
    dump=$(dumps | tail -n 1)
    [ -n "$dump" ] || fail "There is no backup in $DESTINATION"
}

fetch_dump() { # <dump>
    rclone copyto "$DESTINATION/db/$1" "$WORK/dump"
}

# Load "$WORK/dump" into a database of its own, and check that the backup has all files it needs.
# "$WORK/needed" lists these files afterwards.
load() {
    query postgres "DROP DATABASE IF EXISTS $LOADED"
    query postgres "CREATE DATABASE $LOADED"
    pg_restore --exit-on-error --single-transaction --no-owner -d "$LOADED" "$WORK/dump"
    query "$LOADED" "SELECT DISTINCT file FROM release_files
        JOIN releases ON releases.digest = release_files.release
        WHERE releases.removed_at IS NULL" >"$WORK/digests"
    tr : / <"$WORK/digests" | sort >"$WORK/needed"
    if [ -s "$WORK/needed" ]; then
        rclone lsf --files-only -R "$DESTINATION/files" | sort >"$WORK/stored"
        comm -23 "$WORK/needed" "$WORK/stored" >"$WORK/missing"
        if [ -s "$WORK/missing" ]; then
            cat "$WORK/missing" >&2
            fail "The backup lacks the files above"
        fi
    fi
}

verify() { # <dump> [--content]
    fetch_dump "$1"
    load
    query postgres "DROP DATABASE $LOADED"
    if [ "${2:-}" = --content ] && [ -s "$WORK/needed" ]; then
        rclone hashsum sha256 --download "$DESTINATION/files/sha256" >"$WORK/content"
        awk '$1 != $2 { print $2 }' "$WORK/content" >"$WORK/damaged"
        if [ -s "$WORK/damaged" ]; then
            cat "$WORK/damaged" >&2
            fail "The files above are damaged in the backup"
        fi
    fi
    log "$1 can be restored and has all $(wc -l <"$WORK/needed") files"
}

# Number of registered names. A server that never started has no tables, and an interrupted
# restoration leaves no database.
count_names() { # sets $names
    names=0
    exists=$(query postgres "SELECT count(*) FROM pg_database WHERE datname = '$PGDATABASE'")
    if [ "$exists" -eq 1 ]; then
        exists=$(query "$PGDATABASE" "SELECT count(to_regclass('works'))")
    fi
    if [ "$exists" -eq 1 ]; then
        names=$(query "$PGDATABASE" "SELECT count(*) FROM works")
    fi
}

backup() {
    count_names
    if [ "$names" -eq 0 ]; then
        # An empty dump would be the newest one, and hide the dump to restore.
        old=$(dumps)
        [ -z "$old" ] || fail "The registry is empty, but there are backups. Was the database lost?"
        date +%s >"$STATE/last-backup"
        log "The registry is empty, so there is nothing to back up"
        return
    fi
    name=$(date -u +%Y%m%dT%H%M%SZ).dump
    pg_dump --format=custom --file="$WORK/dump"
    # A file with the same name has the same content. If the size differs, one of them is damaged,
    # and --immutable keeps the copy in the backup. A new S3 storage without any file is reported
    # as a missing directory (3). If files are really missing, the check of the dump finds that.
    rclone copy --size-only --immutable --include "$ONLY_FILES" "$STORE" "$DESTINATION/files" ||
        [ $? -eq 3 ] || fail "Failed to copy the files"
    load
    query postgres "DROP DATABASE $LOADED"
    # The dump comes last, so that every dump in the backup is complete.
    rclone copyto "$WORK/dump" "$DESTINATION/db/$name"
    rclone delete "$DESTINATION/db" --include '*.dump' --min-age "${BACKUP_KEEP_DAYS}d"
    date +%s >"$STATE/last-backup"
    log "Backup $name is complete, with $(wc -l <"$WORK/needed") files"
}

restore() { # <dump> [--replace]
    others=$(query postgres "SELECT count(*) FROM pg_stat_activity WHERE datname = '$PGDATABASE'")
    [ "$others" -eq 0 ] || fail "The database is in use. Stop the server first"
    count_names
    [ "$names" -eq 0 ] || [ "${2:-}" = --replace ] ||
        fail "The registry has $names names. Use --replace to delete them"
    fetch_dump "$1"
    load
    # Only files that a release needs are copied, so that removed files do not come back.
    if [ -s "$WORK/needed" ]; then
        rclone copy --size-only --files-from "$WORK/needed" "$DESTINATION/files" "$STORE"
    fi
    # The old data is deleted only now, when nothing is left that is likely to fail.
    query postgres "DROP DATABASE IF EXISTS $PGDATABASE"
    query postgres "ALTER DATABASE $LOADED RENAME TO $PGDATABASE"
    log "Restored $1"
}

# Let only one command use the backup at a time. The lock ends with the process.
lock() {
    exec 9>"$STATE/lock"
    flock 9
}

# Tell the monitoring service about the result. The address without a suffix means success.
ping_monitor() { # <suffix>
    [ -z "${BACKUP_PING_URL:-}" ] ||
        wget -q -T 20 -O /dev/null "$BACKUP_PING_URL$1" || log "Failed to reach the monitoring service"
}

disk_has_space() {
    used=$(df -P /data/files | awk 'NR == 2 { print int($5) }')
    [ "$used" -lt "$BACKUP_MAX_DISK_PERCENT" ] || {
        log "Error: The disk is $used % full" >&2
        return 1
    }
}

schedule() {
    case $DESTINATION in
        /*) log "Warning: The backup is on this machine. Set BACKUP_DESTINATION to another place" ;;
    esac
    # A signal ends the shell only while it waits, not while it sleeps in the foreground.
    trap 'exit 0' TERM INT
    # After a restart of the machine, Docker does not wait for the database.
    pg_isready -q -t 60 || true
    while true; do
        pause=$((BACKUP_INTERVAL_HOURS * 3600))
        if ! "$0" backup; then
            ping_monitor /fail
            pause=$RETRY_SECONDS
        elif ! disk_has_space; then
            ping_monitor /fail
        else
            ping_monitor ''
        fi
        sleep "$pause" &
        wait $!
    done
}

healthy() {
    [ -f "$STATE/last-backup" ] &&
        [ $(($(date +%s) - $(cat "$STATE/last-backup"))) -lt $((BACKUP_INTERVAL_HOURS * 7200)) ]
}

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

case ${1:-} in
    schedule) schedule ;;
    backup) lock && backup ;;
    list) dumps ;;
    verify)
        lock
        find_newest_dump
        verify "$dump" "${2:-}"
        ;;
    restore)
        lock
        if [ "${2:-}" = --replace ]; then
            restore "${3:?Name the dump to restore}" --replace
        else
            dump=${2:-}
            [ -n "$dump" ] || find_newest_dump
            restore "$dump"
        fi
        ;;
    healthy) healthy ;;
    *)
        usage >&2
        exit 2
        ;;
esac
