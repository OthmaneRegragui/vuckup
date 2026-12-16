<p align="center">
  <img src="src/static/icon.svg" width="88" height="88" alt="vuckup icon">
</p>

# vuckup

Versioned, restorable backups for SQL databases — PostgreSQL, MySQL/MariaDB, and SQLite — with a CLI, an HTTP API, a small web UI, and optional uploads to a [Keystone](https://github.com/OthmaneRegragui/Keystone) bucket through a bot API key.

Every backup run produces a new immutable **version directory** containing the dump artifacts and a `manifest.json`. vuckup keeps metadata (sources, versions, upload state) in a local SQLite database, stores database passwords and Keystone bot keys in the OS keyring or an encrypted file, and never keeps credentials in the metadata store.

Source and releases: <https://github.com/OthmaneRegragui/vuckup> · Keystone server: <https://github.com/OthmaneRegragui/Keystone> · License: [Apache-2.0](LICENSE).

```
data/
├── vuckup.db                     # metadata (sources, versions, manifests)
├── secret.key                    # only when the encrypted-file fallback is used
├── secrets/                      # encrypted-file secret blobs
└── backups/
    └── prod-postgres/            # one directory per source (slugified name)
        ├── 2026-12-11-19-50-00/
        │   ├── postgres.sql
        │   ├── globals.sql      # when PostgreSQL role export is enabled
        │   └── manifest.json
        └── 2026-12-12-03-00-00/
            └── ...
```

## Features

- **PostgreSQL, MySQL/MariaDB, SQLite** — schema, data, functions/routines, triggers, events, views, and sequences.
- **Sensible TLS defaults** — PostgreSQL `sslmode` is passed through; MySQL/MariaDB connections are encrypted without certificate validation unless you ask for verification, matching `mysqldump`'s behaviour and working with the self-signed certificates that local servers use.
- **Versioned output** — one directory per run named after the start time (`2026-12-14-10-12-50`, UTC), plus a manifest with per-artifact BLAKE3 hashes and a stable checksum.
- **Keystone uploads** — keep several Keystone servers in Settings with their own bot keys, mark one as the default, and pick a bucket per source. Each version lands in `<bucket>/<backup folder>/<version>/`, mirroring the local layout; folders are created on demand.
- **Automatic backups** — give each source a daily, weekly, or monthly schedule in its own time zone. The server runs due backups itself, uploads them like manual runs, and catches up once if it was stopped when a slot passed.
- **Secrets outside the database** — OS keyring preferred; AES-256-GCM encrypted-file fallback for headless machines.
- **CLI + HTTP API + web UI** — manage sources, trigger backups, browse/download artifacts, prune, and re-upload. The UI uses a password login from `VUCKUP_ADMIN_PASSWORD`; API clients can keep using a bearer token.
- **Guarded restore** — restore to a separate target database, SQL dump or SQLite snapshot, require `--yes`.
- **Interrupted-run recovery** — versions left `pending` by a crash are marked failed when the server starts, on `vuckup init`, or on demand with `vuckup repair`.

## Requirements

- Rust 1.75+ to build (edition 2021).
- The native client tools for the engines you back up:

  | Engine | Dump | Probe / restore |
  | --- | --- | --- |
  | PostgreSQL | `pg_dump`, optional `pg_dumpall` | `psql` |
  | MySQL / MariaDB | `mysqldump` | `mysql` |
  | SQLite | `sqlite3` (optional; a binary snapshot via `rusqlite` is the fallback) | `sqlite3` (snapshot restores need nothing) |

  On Debian/Ubuntu: `postgresql-client`, `default-mysql-client`, `sqlite3`. On Fedora: `postgresql`, `mysql`, `sqlite`. On Arch: `postgresql-libs`, `mariadb-clients`, `sqlite`.

- Optional: Docker (with Compose) if you prefer the bundled container image; it includes all three client tool sets.

## Build

```bash
git clone https://github.com/OthmaneRegragui/vuckup.git
cd vuckup
cargo build --release
# binary at target/release/vuckup
```

Run the test suite with `cargo test`. Unit tests cover command construction, restore streaming/error handling, and SQLite; the PostgreSQL/MySQL integration tests run when their connection env vars are set (see `tests/database_integration.rs`).

To run the real database tests against Docker on custom ports:

```bash
docker run -d --name vuckup-test-pg \
  -e POSTGRES_USER=testuser -e POSTGRES_PASSWORD=testpass -e POSTGRES_DB=testdb \
  -p 5433:5432 postgres:16-alpine
docker run -d --name vuckup-test-mysql \
  -e MYSQL_ROOT_PASSWORD=rootpass -e MYSQL_ROOT_HOST=% \
  -p 3307:3306 mysql:8.4

VUCKUP_TEST_PG_HOST=127.0.0.1 VUCKUP_TEST_PG_PORT=5433 \
VUCKUP_TEST_PG_USER=testuser VUCKUP_TEST_PG_PASSWORD=testpass \
VUCKUP_TEST_MYSQL_HOST=127.0.0.1 VUCKUP_TEST_MYSQL_PORT=3307 \
VUCKUP_TEST_MYSQL_USER=root VUCKUP_TEST_MYSQL_PASSWORD=rootpass \
cargo test --test database_integration -- --nocapture

docker rm -f vuckup-test-pg vuckup-test-mysql
```

The test process needs `psql`/`pg_dump` and `mysql`/`mysqldump` on `PATH`; install the client packages or run the test binary in the vuckup image.

## Docker

A multi-stage `Dockerfile` and a `docker-compose.yml` are included. The image bundles the `vuckup` binary plus `pg_dump`/`psql`, `mysqldump`/`mysql`, and `sqlite3`, runs as UID/GID `10001`, and keeps state in two volumes:

| Path | Contents |
| --- | --- |
| `/data` | Metadata database, secret-store key, encrypted secrets |
| `/backups` | Version directories |

### Compose

```bash
# Optional but recommended once the API is reachable from anything else:
echo 'VUCKUP_ADMIN_PASSWORD=change-me-too' > .env

docker compose up -d --build
docker compose logs -f vuckup
```

The UI is then at <http://127.0.0.1:8080> — or `http://<this-host-ip>:8080` from another machine — and asks for the admin password. Docker publishes the port on every host interface; set `VUCKUP_PUBLISH_HOST=127.0.0.1` in `.env` to keep it on this host only. Set `VUCKUP_SERVER_PORT` to publish a different port; Compose maps and configures the container with the same value. Configure Keystone servers in **Settings** (or per source) — no Keystone environment variables are needed. Manage sources through the running container so it shares the same metadata and secret store:

```bash
docker compose exec vuckup vuckup source add \
  --name prod-postgres --engine postgres \
  --host db.internal --database appdb --username backup --password-stdin
docker compose exec vuckup vuckup source list
docker compose exec vuckup vuckup backup prod-postgres --label before-migration
```

The container defaults to `VUCKUP_SECRET_BACKEND=file` because there is no session keyring inside it. Either set `VUCKUP_ENCRYPTION_TOKEN` in `.env` (so the master key is not tied to the volume) or keep `/data/secret.key` together with the `vuckup-data` volume.

### Standalone

```bash
docker build -t vuckup .
docker run -d --name vuckup \
  -p 8080:8080 \
  -e VUCKUP_API_TOKEN=change-me \
  -v vuckup-data:/data \
  -v vuckup-backups:/backups \
  --stop-timeout 60 \
  vuckup
```

`-p 8080:8080` publishes on every host interface; use `-p 127.0.0.1:8080:8080` to keep the UI local to the host.

The entrypoint is the binary, so one-off commands work the same way:

```bash
docker run --rm -v vuckup-data:/data -v vuckup-backups:/backups \
  vuckup versions prod-postgres
```

### Reaching databases and Keystone from the container

Inside the container, `localhost` is the vuckup container itself — not the host, and not the machine running your database. It is the most common source of connection failures, so `docker-compose.yml` already adds a host-gateway alias:

```yaml
    extra_hosts:
      - "host.docker.internal:host-gateway"
```

Use that name wherever you would use `localhost` outside Docker:

- A MySQL server published on the host (`0.0.0.0:3306`): register the source with `--host host.docker.internal --port 3306`.
- A database container in another Compose project: publish its port and use `host.docker.internal`, or join its network and use the service name. For a database started as `wamp-mysql`:

  ```bash
  docker network connect wamp_default vuckup-vuckup-1
  docker compose exec vuckup vuckup source add --name app --engine mysql \
    --host wamp-mysql --database app --username appuser --password-stdin
  ```

- Keystone: use `http://host.docker.internal:3000` as the server's base URL in Settings, or `http://keystone:3000` when both services share a Docker network.

When a dump cannot connect to a loopback host from inside a container, vuckup says so and points at `host.docker.internal` instead of only repeating the client error.

MySQL and MariaDB servers started from the official images present a self-signed certificate. The default `--mysql-tls prefer` keeps those connections encrypted without certificate validation; pick `verify` only when the client can trust the server's certificate.

### Reaching the UI from another machine

`vuckup serve` binds `0.0.0.0` (every interface) and Compose publishes the port on every host interface, so `http://<host-ip>:<port>` works from another machine when:

1. the process listens on `0.0.0.0`, not loopback:

   ```bash
   sudo ss -ltn '( sport = :9500 )'      # want 0.0.0.0:9500
   ```

2. Docker publishes the port on `0.0.0.0`; a `127.0.0.1:` entry means only the host can connect:

   ```bash
   docker compose port vuckup 9500       # want 0.0.0.0:9500
   ```

   Set `VUCKUP_PUBLISH_HOST=0.0.0.0` in `.env` (the default) and recreate the container with `docker compose up -d`.
3. the host firewall allows the port — `sudo ufw allow 9500/tcp`, `sudo firewall-cmd --add-port=9500/tcp --permanent && sudo firewall-cmd --reload`, or the cloud provider's security group equivalent.

Set `VUCKUP_ADMIN_PASSWORD` or `VUCKUP_API_TOKEN` before opening the port: anything that can reach it can otherwise drive the API.

### Keeping backups on the host

The compose file uses a named volume (`vuckup-backups`). To write artifacts into a host directory instead, replace the `/backups` mount with a bind mount:

```yaml
    volumes:
      - vuckup-data:/data
      - ./backups:/backups
```

The container runs as UID/GID `10001`, so the host directory must be writable by that user:

```bash
sudo install -d -o 10001 -g 10001 ./backups
```

Named volumes inherit the correct ownership on first use and need no preparation. Per-source custom folders such as `./database1` are created under `VUCKUP_BACKUP_ROOT` (`/backups` in the image).

### SQLite sources

A SQLite database has to be visible inside the container. Mount its directory and register the in-container path:

```bash
# add -v /srv/app:/srv/app:ro to the docker run / compose service
docker compose exec vuckup vuckup source add --name local-sqlite \
  --engine sqlite --database /srv/app/data.db
```

`pg_dump` and `mysqldump` connect over the network, so PostgreSQL/MySQL sources need no extra mounts.

### Scheduling

The container runs the built-in scheduler while it is up: configure a schedule in each source's editor (or with `docker compose exec vuckup vuckup source schedule …`). To also back up sources when the container is stopped, add an external cron/systemd timer that runs:

```bash
docker compose exec -T vuckup vuckup backup-all
```

### Client versions

The runtime is Debian trixie, which ships PostgreSQL 17 and MariaDB 11.x clients. PostgreSQL refuses to dump a server newer than `pg_dump`, so for PostgreSQL 18+ build a variant with a matching client (for example, add the PGDG repository and install `postgresql-client-18`).

## Quick start

```bash
export VUCKUP_DATA_DIR="$HOME/.local/share/vuckup"
./vuckup init

# PostgreSQL (password read from a prompt, --password-stdin, or --password)
./vuckup source add \
  --name prod-postgres \
  --engine postgres \
  --host db.internal --port 5432 \
  --database appdb --username backup \
  --sslmode require --include-globals \
  --backup-dir ./database1 \
  --password-stdin

# MySQL / MariaDB
./vuckup source add --name prod-mysql --engine mysql \
  --host db.internal --database appdb --username backup \
  --backup-dir ./database2 --password-stdin
# Add --mysql-tls verify for a server with a trusted certificate,
# or --mysql-tls disable for a server without TLS.

# SQLite (the file must exist; give an absolute path if vuckup runs elsewhere)
./vuckup source add --name local-sqlite --engine sqlite \
  --database /var/lib/app/data.db --backup-dir ./database3
# Add --sqlite-snapshot to also keep a byte-exact binary copy per version.

./vuckup source list
./vuckup source test prod-postgres
./vuckup backup prod-postgres --label "before-migration"
./vuckup versions prod-postgres
./vuckup show <version-id>          # full metadata + manifest JSON
```

`--backup-dir` puts a source's versions in a custom folder. Relative values such as `./database1` and `./database2` are created under `VUCKUP_BACKUP_ROOT`; absolute paths are used as-is. Without it, vuckup uses a slug of the source name. The same field is available in the web UI as **Backup folder**.

`--mysql-tls` controls the MySQL client's TLS policy. The default, `prefer`, encrypts the connection when the server supports it but does not validate the certificate, which is what `mysqldump` traditionally did and what self-signed local servers need. `verify` validates the certificate chain and host name; `disable` turns TLS off for servers that do not offer it. MariaDB 11.4+ clients verify certificates by default, so vuckup passes the equivalent of MySQL's `PREFERRED` mode explicitly.

`backup` uploads to Keystone when the source (or the deployment default in Settings) has a target and a bot key is configured; pass `--no-upload` to force local-only. `backup-all` walks every source and reports per-source failures.

### Automatic backups

Each source can run itself on a schedule. The source editor has an **Automatic backups** section: turn it on, pick **daily**, **weekly** (with a weekday), or **monthly** (with a day of month), choose a time, and choose the time zone. The list of sources shows the rule and the next run.

```bash
# Every night at 03:00 Berlin time.
./vuckup source schedule prod-postgres \
  --frequency daily --time 03:00 --timezone Europe/Berlin

# Fridays at 22:30 UTC.
./vuckup source schedule prod-postgres \
  --frequency weekly --weekday 5 --time 22:30 --timezone UTC

# The 1st of each month, keeping the stored time zone.
./vuckup source schedule prod-postgres --frequency monthly --day 1

./vuckup source schedule prod-postgres --disable
```

Rules are wall-clock times in the chosen IANA time zone, so a nightly 03:00 backup stays at 03:00 local time across daylight-saving changes. Months without the chosen day (for example the 31st) run on their last day. `vuckup serve` checks for due runs every few seconds; schedules do not fire while the server is stopped. After downtime, each source runs once at the next check and then continues on its normal cadence. Scheduled runs use the label `scheduled` and upload to Keystone exactly like manual backups.

### Restore

```bash
./vuckup restore <version-id> --target appdb_restore --yes
```

- PostgreSQL: streams `postgres.sql` through `psql --no-psqlrc --set=ON_ERROR_STOP=1`; `COPY ... FROM stdin` data blocks and sequences are replayed. Host, port, and username default to the backup manifest (so custom Docker ports such as 5433 work) and can be overridden with `--host`, `--port`, `--username`, and `--sslmode`; `--target` also accepts a libpq URI or conninfo string.
- MySQL: streams `mysql.sql` through `mysql`, applying the source host/port/username with the same overrides. Source-database `USE`/`CREATE DATABASE` statements are stripped so `--target` selects the destination database.
- SQLite: `snapshot.sqlite` is copied byte-for-byte to the target path; `sqlite.sql` is replayed through `sqlite3`.
- `--artifact <name>` picks a specific artifact; otherwise the engine's primary dump is used.
- `--target-password` sets `PGPASSWORD`/`MYSQL_PWD` for the restore client; if omitted, an existing `PGPASSWORD`/`MYSQL_PWD` wins, then the source's stored password, then native auth.
- Restore is refused unless `--yes` is passed. A non-zero client exit code fails the restore and reports stderr.

### Prune

```bash
# Keep the newest 14 versions of a source (older ones are deleted)
./vuckup prune prod-postgres --keep 14 --dry-run
./vuckup prune prod-postgres --keep 14

# Or delete completed versions older than 30 days
./vuckup prune prod-postgres --older-than-days 30
```

A version is deleted only when it satisfies **both** conditions (when both are given). `pending` versions are never pruned. Set `VUCKUP_VERSION_KEEP` to provide a default `--keep`.

### Crash recovery

A backup writes a `pending` row before dumping. If the process dies mid-run, the row stays pending (and is protected from pruning). `vuckup serve` and `vuckup init` clear these when they start; a pure-CLI setup can run:

```bash
./vuckup repair
```

Recovery is not run by every short-lived CLI command, so a `vuckup versions` call during a server-run backup cannot mark that active backup as failed.

## Keystone uploads

Keystone is configured in the web UI, not through environment variables. Open **Settings** to keep a list of servers (name, base URL, bot key); exactly one is the deployment default. Both the **bucket** and the **folder** belong to the source: in the source editor under **Keystone upload** you pick a bucket from the ones the bot can write to, and the **Backup folder** is used as the folder inside that bucket. A source still supports a legacy inline target. Resolution order is: inline per-source target → saved server selected on the source → deployment default. Bot keys are stored per server in the secret store, so several Keystone instances can each have their own key.

Create a bot in Keystone, give it at least `can_upload` (and `can_list`, which the folder-resolution calls need) on the target bucket, and copy its API key. Enable path rules if the bot should only see one subtree.

The same target can be set from the CLI:

```bash
./vuckup source set-keystone prod-postgres \
  --url https://keystone.example.com \
  --bucket backups \
  --bot-key-stdin

./vuckup keystone test prod-postgres
./vuckup keystone upload <version-id>     # re-upload any completed local version
```

The bucket is a property of the source; the folder inside it is the source's **Backup folder** (`--backup-dir` when adding a source). Values are normalized: `./database1`, `/database1/`, and `database1` all mean the same folder; nested paths such as `backups/prod` are supported. Each upload resolves/creates `<backup folder>/<version-dir>/` in the bucket and uploads every artifact, plus `manifest.json` (disable per source with `source set-keystone ... --no-manifest`). Without a backup folder, a slug of the source name is used. Files are sent with `on_conflict=overwrite`, so a retried upload replaces partial results.

If a folder name exists in the bucket but only as a trashed entry (Keystone hides trashed folders from listings while keeping the name reserved), the upload stops with an actionable error: empty that bucket's trash in Keystone, or give the source a different backup folder.

A failed upload does **not** fail the backup — the local version stays `completed` and the remote state is recorded as `failed` with the error.

## `manifest.json`

```json
{
  "format_version": 1,
  "version": { "id": "…", "label": "before-migration", "created_at": "…" },
  "source": {
    "id": "…", "name": "prod-postgres", "engine": "postgres",
    "host": "db.internal", "port": 5432, "database": "appdb", "username": "backup"
  },
  "artifacts": [
    { "name": "postgres.sql", "kind": "schema+data", "size_bytes": 1048576, "blake3": "…" }
  ],
  "tools": ["pg_dump (PostgreSQL) 16.2"],
  "duration_ms": 8421,
  "checksum": "…"
}
```

`checksum` is a BLAKE3 digest over the sorted artifact names and hashes, so it is stable regardless of dump order. Artifact downloads from the API are restricted to names listed in the manifest (or `manifest.json` itself); traversal and separators are rejected.

## HTTP API and web UI

```bash
./vuckup serve                    # every interface, port 8080
./vuckup serve --port 9000        # every interface, port 9000
./vuckup serve --host 127.0.0.1   # this host only
# UI: http://127.0.0.1:8080/
```

If `VUCKUP_ADMIN_PASSWORD` is set, the browser UI requires a sign-in at `/login`; the resulting session is an HttpOnly cookie valid for seven days (sessions live in memory, so restarting the server signs everyone out). `VUCKUP_API_TOKEN` and the password can be used together: API clients send `Authorization: Bearer <token>`, while browsers use either the password login or the API token from the login page. The server listens on every interface by default, so set one of them; without either, the API and UI are unauthenticated — pass `--host 127.0.0.1` or put it behind a reverse proxy.

The web UI is a set of HTML pages that load their data from the API. Shared chrome lives in `src/static/widgets/` — `head.html` (title/CSS/favicon), `sidebar.html` (brand and navigation), `account.html` (sign-out control in the top bar) and `footer.html` (toasts/script) — and is expanded server-side from `<!-- widget:head -->`, `<!-- widget:sidebar -->`, `<!-- widget:account -->` and `<!-- widget:footer -->` slots, so each page file only contains its own content.

The sources list filters client-side by free text (name, endpoint, database, folder, bucket, server), engine, schedule, and upload state. Filters are kept in the URL, so refreshing or returning from a source preserves the view. On narrow screens the table collapses into one card per source, with each value labelled, instead of scrolling sideways.

| Path | Page |
| --- | --- |
| `/` | Overview: totals and recent versions |
| `/sources` | Source list with search and filters, plus row actions |
| `/sources/new` | Add-source form |
| `/sources/:id/edit` | Edit-source form |
| `/sources/:id/versions` | Versions, manifest, upload and prune actions |
| `/settings` | Keystone servers table and access status |
| `/login` | Password / API-token sign-in |

| Method | Path | Purpose |
| --- | --- | --- |
| `GET` | `/api/health` | Public liveness + `auth_required` flag |
| `GET` | `/api/auth/session` | Public: whether this request is signed in |
| `POST` | `/api/auth/login` | `{ "password" }` → session cookie |
| `POST` | `/api/auth/logout` | Revoke the current session |
| `GET` | `/api/config` | Runtime settings (secret backend, paths, version) |
| `GET` | `/api/stats` | Source/version counts, total bytes, recent versions |
| `GET` | `/api/settings` | Default server plus the full Keystone server list |
| `PUT` / `DELETE` | `/api/settings/keystone` | Legacy single-target form of the default server |
| `POST` | `/api/settings/keystone/test` | Verify a bot key + bucket |
| `GET` | `/api/keystone/buckets?target_id=…` or `?source_id=…` | Buckets the bot can see, for the source bucket picker |
| `GET` / `POST` | `/api/keystone-targets` | List / create saved Keystone servers |
| `PUT` / `DELETE` | `/api/keystone-targets/:id` | Update / delete a saved server |
| `POST` | `/api/keystone-targets/:id/default` | Promote a server to deployment default |
| `POST` | `/api/keystone-targets/:id/test` | Verify one saved server |
| `POST` | `/api/keystone-targets/test` | Verify unsaved form values |
| `GET` / `POST` | `/api/sources` | List / create sources |
| `GET` / `PUT` / `DELETE` | `/api/sources/:id` | Read / update / delete a source |
| `POST` | `/api/sources/:id/test` | Probe database connectivity |
| `POST` | `/api/sources/:id/keystone/test` | Verify bot key + bucket access |
| `POST` | `/api/sources/:id/backup` | Run a backup (`{ "label", "upload" }`) |
| `GET` | `/api/sources/:id/versions?limit=50` | Versions for a source |
| `POST` | `/api/sources/:id/prune` | `{ "keep", "older_than_days", "dry_run" }` |
| `POST` | `/api/backup-all` | Back up every source |
| `GET` | `/api/versions?limit=50` | Recent versions across sources |
| `GET` / `DELETE` | `/api/versions/:id` | Version detail (with manifest) / delete |
| `GET` | `/api/versions/:id/artifacts/:name` | Download one artifact |
| `POST` | `/api/versions/:id/upload` | Re-upload a completed version |

Source IDs may be UUIDs or names (case-insensitive) in CLI and API paths. Errors use `application/problem+json` with `type`, `title`, `status`, and `detail`.

Source payload (create/update):

```json
{
  "name": "prod-postgres",
  "engine": "postgres",
  "host": "db.internal",
  "port": 5432,
  "database": "appdb",
  "username": "backup",
  "password": "…",
  "options": {
    "sslmode": "require",
    "mysql_tls": null,
    "include_globals": true,
    "sqlite_snapshot": false,
    "extra_args": [],
    "timeout_secs": 3600
  },
  "backup_dir": "./database1",
  "keystone_target_id": "…uuid of a server saved in Settings…",
  "keystone_bucket": "backups",
  "schedule": {
    "frequency": "weekly",
    "weekday": 5,
    "time": "03:30",
    "timezone": "Europe/Berlin"
  },
  "keystone": {
    "base_url": "https://keystone.example.com",
    "bot_key": "…",
    "upload_manifest": true
  }
}
```

`schedule.frequency` is `daily`, `weekly`, or `monthly`. Weekly rules use `weekday` (1 = Monday … 7 = Sunday); monthly rules use `day` (1..=31). `time` is a 24-hour `HH:MM` wall-clock time in the IANA `timezone`. The server validates the rule, computes `next_backup_at`, and returns it on the source (read-only). On update, omit `schedule` to keep the current rule, send `null` to disable automatic backups, or send a complete rule to replace it.

On update, omit `password` (or send `null`) to keep the stored one; send `""` to clear it. Likewise omit `keystone` to keep an inline target, or send `"clear_keystone": true` to remove it. Send `keystone_target_id` to point the source at a saved server; omit it to keep the current reference and set `"clear_keystone_target": true` to fall back to the deployment default.

`backup_dir` is stored normalized (`./database1` becomes `database1`) and resolved under `VUCKUP_BACKUP_ROOT`; absolute paths are used unchanged. `..` is rejected. It also names the folder inside the Keystone bucket. `keystone_bucket` selects the bucket that receives this source's uploads; send `null` to stop uploading even when a server is configured.

## Configuration

Runtime configuration is environment-driven (there is no config file); values are read at startup. Keystone targets and bot keys are the exception: they are configured in the web UI (or the CLI) and stored in the metadata database and secret store.

| Variable | Default | Meaning |
| --- | --- | --- |
| `VUCKUP_DATA_DIR` | `./data` | Metadata, secrets, and default backup root |
| `VUCKUP_BACKUP_ROOT` | `<data_dir>/backups` | Root for version directories |
| `VUCKUP_DATABASE_PATH` | `<data_dir>/vuckup.db` | Metadata SQLite file |
| `VUCKUP_SERVER_HOST` | `0.0.0.0` | `serve` bind address (every interface) |
| `VUCKUP_SERVER_PORT` | `8080` | `serve` port |
| `VUCKUP_API_TOKEN` | unset | Bearer token for `/api/*` |
| `VUCKUP_ADMIN_PASSWORD` | unset | Password for the `/login` page (minimum 8 characters) |
| `VUCKUP_SECRET_BACKEND` | `auto` | `auto`, `keyring`, or `file` |
| `VUCKUP_ENCRYPTION_TOKEN` | unset | Master key for the encrypted-file fallback |
| `VUCKUP_KEYRING_SERVICE` | `vuckup` | Keyring service name |
| `VUCKUP_VERSION_KEEP` | unset | Default `--keep` for `prune` |
| `VUCKUP_DB_PASSWORD` | unset | Password fallback for `source add` / `set-password` |
| `RUST_LOG` | `info` | Tracing filter (`vuckup=debug`, etc.) |

`VUCKUP_DB_PASSWORD` is only a fallback for interactive commands; normal operation reads secrets from the secret store. Keystone targets and bot keys are configured in the web UI (or with `vuckup source set-keystone`) and stored in the metadata database / secret store, not in the environment.

### Secrets

`auto` tries the OS keyring (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows) and transparently falls back to an encrypted file when no keyring is reachable — typical in containers and on headless servers. The fallback uses AES-256-GCM with a random nonce per value; the key comes from `VUCKUP_ENCRYPTION_TOKEN`, or from `<data_dir>/secret.key` (created mode `0600`). Back up that key (or set the token) if you need to move the data directory.

`VUCKUP_SECRET_BACKEND=keyring` fails loudly if no keyring is available; `file` never touches the keyring.

## Security notes

- `vuckup serve` binds every interface (`0.0.0.0`) by default, and Compose publishes the port on every host interface. Set `VUCKUP_ADMIN_PASSWORD` or `VUCKUP_API_TOKEN`, or restrict access with `--host 127.0.0.1` / `VUCKUP_PUBLISH_HOST=127.0.0.1`.
- Passwords are passed to native tools through the environment, not argv, so they are not visible in `ps` output.
- The API never returns stored passwords or bot keys — only `has_password` / `has_bot_key` flags.
- Keystone bot keys need only bucket/file/folder permissions; do not reuse a personal API key.
- Dumps contain full data. Treat version directories and the data directory as sensitive; vuckup creates directories with `0700` where the platform supports it.
- The metadata database stores source definitions and manifests, never credentials.

## Architecture

```
src/
├── models/        domain types, one file per model (source, version, manifest, …)
├── engines/       native dump plans + execution, probes (postgres, mysql, sqlite)
├── services/
│   ├── backup.rs  pending record → dump → hash → manifest → complete → upload
│   ├── versions/  paths, slugs, hashing, manifests, prune/delete
│   ├── keystone/  bot client, folder resolution, multipart upload, target checks
│   ├── schedule.rs  automatic backups: rule math, due-run worker
│   └── restore.rs guarded restore paths
├── store/
│   ├── mod.rs     connection, schema, interrupted-run recovery
│   ├── sources.rs / versions.rs / stats.rs / rows.rs
│   └── secrets/   keyring + encrypted-file fallback
├── config/        environment settings, server, secrets
├── api/           router, auth, DTOs, handlers per resource
├── cli/           clap args + one module per command family
└── static/        embedded web UI (one HTML page per view, shared widgets, JS/CSS, icon.svg)
```

Backups are serialized process-wide (`backup_lock`), which keeps disk/network load predictable and prevents two runs from racing on one source. Dump stdout is streamed straight to disk, so large databases never have to fit in memory. Each dump tool runs with an optional timeout; a non-zero exit or an empty artifact fails the version and leaves no partial file behind.

## Limitations

- PostgreSQL dumps are plain SQL (`pg_dump --format=plain`), not the custom format, so restore uses `psql`.
- `pg_dump`/`mysqldump` must be the same major version as (or newer than) the server, per the usual native-tool rules.
- vuckup's built-in schedules run while `vuckup serve` (or the container) is running. For backups that must survive a stopped server, keep an external cron/systemd timer around `vuckup backup-all` as well.
- Uploading is per-version; deleting a local version does not delete the uploaded copy in Keystone.

## License

Apache License 2.0 — see [LICENSE](LICENSE).

Copyright 2026 Othmane Regragui.
