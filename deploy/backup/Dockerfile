# Image that backs up a registry. Build it from the root of the repository:
#   docker build -f deploy/backup/Dockerfile .
FROM rclone/rclone:1.76 AS rclone

# pg_dump has to be at least as new as the server in compose.yml.
FROM postgres:16-alpine
RUN adduser -D -H -u 10001 mmmpm && install -d -o mmmpm -g mmmpm /data/files /backup /state
COPY --from=rclone /usr/local/bin/rclone /usr/local/bin/
COPY deploy/backup/backup.sh /usr/local/bin/mmmpm-backup
USER mmmpm
# rclone keeps no configuration file. All settings are environment variables.
ENV RCLONE_CONFIG=/dev/null
ENTRYPOINT ["mmmpm-backup"]
CMD ["schedule"]
# The last complete backup must not be older than two intervals.
HEALTHCHECK --interval=5m --timeout=5s --start-period=1h --start-interval=5s \
    CMD ["mmmpm-backup", "healthy"]
