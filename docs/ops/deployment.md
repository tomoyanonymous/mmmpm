# Run a registry

The directory [deploy/](../../deploy) runs a registry on one Linux machine with Docker Compose:

| Service | Task |
|---|---|
| `caddy` | Receives all requests, gets the certificate for HTTPS and renews it |
| `server` | The registry |
| `postgres` | Names and releases |
| `backup` | Copies the database and the files to another place every day |

The files of releases are in a volume on the machine, or in an S3-compatible service such as Cloudflare R2. Only the settings differ.

## Install

You need a machine with Docker Engine 27 or later, the Compose plugin, and a domain. Files that the server is receiving need up to about 8 GiB of the disk, also if the files of releases are in S3.

1. Point the DNS records of the domain (`A`, and `AAAA` for IPv6) to the machine. If the DNS is at Cloudflare, select "DNS only": its proxy [refuses requests above 100 MB](https://developers.cloudflare.com/support/troubleshooting/http-status-codes/4xx-client-error/error-413/) on the free plan, and releases can have 1 GiB.
2. Open the ports 22, 80 and 443 in the firewall of the provider, and close all others. A firewall on the machine such as `ufw` [does not apply to ports that Docker publishes](https://docs.docker.com/engine/network/packet-filtering-firewalls/#docker-and-ufw).
3. Get the repository, and fill in the settings. **Choose the domain carefully: every registered name is signed for it, so it cannot change later.**

   ```bash
   git clone https://github.com/tomoyanonymous/mmmpm.git
   cd mmmpm/deploy
   cp .env.example .env
   cp backup.env.example backup.env
   chmod 600 .env backup.env
   ```

   If the files of releases stay on the machine, set `MMMPM_MAX_REGISTRY_TOTAL` below the free space. Before the registry is public, also set up the [protection against abuse](README.md#protection-against-abuse), and write a policy for authors. `MMMPM_POLICY_FILE` in `.env` is its path on the machine. To change the policy later, edit the file, change `MMMPM_POLICY_VERSION`, and run `docker compose up -d server`.

4. Start the registry, and check it:

   ```bash
   docker compose up -d --wait
   curl https://registry.example.org/health     # {"status":"ok"}
   ```

Compose downloads the images from `ghcr.io`. While they are private, run `docker login ghcr.io` before, with a [token](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry#authenticating-with-a-personal-access-token-classic) that has the scope `read:packages`. To build them on the machine instead, use `docker compose up -d --build --wait`; compiling needs about 4 GB of memory.

All commands below have to run in `deploy/`.

### Files in Cloudflare R2

1. Create a bucket, and an API token with the permission "Object Read & Write" for only this bucket.
2. [Connect a domain](https://developers.cloudflare.com/r2/buckets/public-buckets/#custom-domains) such as `files.example.org` to the bucket. The address under `r2.dev` is limited and not meant for production.
3. Add the lines for S3 to `.env`, with `MMMPM_DOWNLOAD_URL=https://files.example.org`.

Downloads then go directly from R2 to the user. Uploads still pass through the server, which checks them.

To move an existing registry from the volume to a bucket, stop the server, back up, change `.env`, and run `docker compose up -d backup`. Then [restore](#restore) the newest dump with `--replace`, which copies all files to the new place, and run `docker compose up -d --wait`. `docker compose start` would keep the old settings.

## Backup

The `backup` service runs once a day, and when it starts. After a failure it tries again every hour. It does nothing until the first name is registered. Each run

1. dumps the whole database, including the agreements of authors to the policy,
2. copies new files of releases to `files/sha256/<digest>`,
3. loads the dump into a temporary database, and checks that the backup has all files that its releases need,
4. stores the dump as `db/<time>.dump`, and deletes dumps that are older than 30 days. It never deletes files of releases.

If the registry is empty although there are backups, the run fails, because the database was probably lost.

Signed releases cannot be created again by the operator, so put the backup in **another place** with `backup.env`. After the first name is registered, run `docker compose exec backup mmmpm-backup backup` once to check the settings. Without this file, the backup is only in a volume of the same machine, which protects against mistakes but not against the loss of the machine. Every [remote of rclone](https://rclone.org/overview/) works, for example an S3-compatible service or SFTP.

Someone who takes over the machine can also delete the backup. If the service allows it, protect the bucket with a rule against early deletion, such as the [bucket locks of R2](https://developers.cloudflare.com/r2/buckets/bucket-locks/). It has to be shorter than `BACKUP_KEEP_DAYS`.

`.env`, `backup.env` and the file with the policy are not in the backup. Keep a copy, the first two in a password manager.

```bash
docker compose exec backup mmmpm-backup backup             # back up now
docker compose exec backup mmmpm-backup list               # list the dumps
docker compose exec backup mmmpm-backup verify             # check the newest backup
docker compose exec backup mmmpm-backup verify --content   # also read all files and check their digests
```

Run the last one every few months. It downloads all files.

### Restore

On a new machine, follow the steps under "Install" with the saved `.env` and `backup.env`, but restore before the first start:

```bash
docker compose run --rm backup restore
docker compose up -d --wait
```

Point the DNS records to the new machine at the end. To go back to an older dump on a running machine:

```bash
docker compose stop server
docker compose exec backup mmmpm-backup backup             # keep the current state
docker compose exec backup mmmpm-backup list
docker compose exec backup mmmpm-backup restore --replace <time>.dump
docker compose start server
```

Everything that happened after the dump is lost. This has two consequences:

- Authors have to publish later releases again. `mmmpm publish` with the same key works.
- **Releases that the operator removed after the dump are visible again. Remove them again.**

## Monitoring

Two checks from outside are enough for a small registry. Both services have a free plan.

- **Is the registry reachable?** Let a service such as [UptimeRobot](https://uptimerobot.com) load `https://registry.example.org/health` every 5 minutes. It answers with the status 200 only if the server reaches the database. It does not check the storage.
- **Does the backup work, and is there space on the disk?** Create a check with a period of one day at a service such as [Healthchecks.io](https://healthchecks.io), and write its address to `BACKUP_PING_URL` in `backup.env`. The service sends an alert after a failure, and also if the backup does not run at all.

On the machine:

```bash
docker compose ps                        # all services have to be healthy
docker compose logs --since 1h server    # errors of the registry
docker compose logs --since 1h caddy     # requests, and problems with the certificate
docker system df                         # used space
```

The commands for the operator run in the container of the server, where all settings are present: `docker compose exec server mmmpm-server <command>`.

## Update

```bash
git pull
docker compose exec backup mmmpm-backup backup
docker compose pull
docker compose up -d --wait
docker compose restart caddy    # read a changed Caddyfile
```

If you build the images on the machine, replace the third and fourth command by `docker compose up -d --build --wait`.

The server updates the tables of the database when it starts. An older server may not work with the new tables, so to go back, set `MMMPM_VERSION` in `.env` to the tag of the old image, `sha-<full commit id>`, and restore the dump from before the update.

PostgreSQL stays at version 16. A new major version cannot read the files of the old one: that needs a backup, new images, an empty volume `mmmpm_postgres_data` and a restoration. Also compare the path of the volume, which [changed in the images from version 18](https://hub.docker.com/_/postgres).

Updates of the system need a restart from time to time. The services start again by themselves.

## Problems

| Sign | Reason and solution |
|---|---|
| The browser warns about the certificate | Caddy did not get one. The DNS records have to point to the machine, and the ports 80 and 443 have to be open. `docker compose logs caddy` names the reason |
| `password authentication failed` | `POSTGRES_PASSWORD` was changed in `.env`. It is only used when the database is created. Use the old one, or change it with `docker compose exec postgres psql -U mmmpm mmmpm_registry -c '\password'` too |
| `server` starts again and again | `docker compose logs server` shows the setting or the service that fails |
| `immutable file modified` in the backup | A file in the storage and its copy have different sizes, so one is damaged. Compare them with the digest in the name, and delete the wrong one |
| The disk is full | Look for the reason with `docker system df`. `docker image prune` deletes old images. Larger releases belong in S3 |
