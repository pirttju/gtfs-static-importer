# gtfs-static-importer

A fast, low-memory Rust service for importing and maintaining static GTFS schedule for multiple feeds inside PostgreSQL + PostGIS database.

## Prerequisites

- **Rust** 1.80+ (`cargo`)
- **PostgreSQL** 16+ with the **PostGIS** extension installed

## Quick Start

### 1. Initialize the Database

Create a database and apply the schema migration:

```bash
createdb gtfs
psql "$DATABASE_URL" -f migrations/001_static_schema.sql
```

### 2. Register One or More GTFS feeds

Insert feed configurations into `meta.feeds`:

```sql
INSERT INTO meta.feeds (slug, city, timezone, static_url)
VALUES (
    'tampere',
    'Tampere',
    'Europe/Helsinki',
    'https://api.digitransit.fi/routing-data/v3/waltti/tampere-gtfs.zip'
);
```

And for example, HSL feeds require the use of composite trip matching:

```sql
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_key_mode)
VALUES (
    'hsl',
    'Helsinki',
    'Europe/Helsinki',
    'https://infopalvelut.storage.hsldev.com/gtfs/hsl.zip',
    'composite'
);
```

### 3. Run the Importer

Build in release mode:

```bash
cargo build --release
```

Run a single import pass:

```bash
DATABASE_URL="postgres://postgres:postgres@localhost:5432/gtfs" \
RUST_LOG="gtfs_static_importer=info" \
./target/release/gtfs-static-importer --once
```

Or run as a long-lived daemon (syncs all active feeds every 24 hours):

```bash
DATABASE_URL="postgres://postgres:postgres@localhost:5432/gtfs" \
RUST_LOG="gtfs_static_importer=info" \
./target/release/gtfs-static-importer
```

## Configuration

| Environment Variable | Default                                            | Description                                           |
| :------------------- | :------------------------------------------------- | :---------------------------------------------------- |
| `DATABASE_URL`       | `postgres://postgres:postgres@localhost:5432/gtfs` | PostgreSQL connection string                          |
| `RUST_LOG`           | `gtfs_static_importer=info`                        | Tracing log filter (`debug`, `info`, `warn`, `error`) |

### CLI Flags

- `--once`: Sync all active feeds once and exit with status `0`.

## Authenticated Feeds (Custom Headers & Tokens)

Feeds requiring API keys or Bearer tokens are configured via secret indirection in the `meta.feeds.auth_headers` JSONB column. Raw tokens are never stored in PostgreSQL.

### Per-URL Scoping & Precedence

`auth_headers` is scoped by endpoint so static and realtime URLs can have independent credentials (or no credentials at all). Unknown keys are rejected at startup to prevent silent typos.

| Key                 | Applies To                                                                           |
| :------------------ | :----------------------------------------------------------------------------------- |
| `default`           | Fallback for any endpoint without a more specific section                            |
| `static`            | `static_url`                                                                         |
| `realtime`          | Shared fallback for all GTFS-RT URLs (`trip_updates`, `vehicle_positions`, `alerts`) |
| `trip_updates`      | `trip_updates_url`                                                                   |
| `vehicle_positions` | `vehicle_pos_url`                                                                    |
| `alerts`            | `alerts_url`                                                                         |

Resolution order (most specific wins):

- **Static:** `static` → `default`
- **TripUpdates:** `trip_updates` → `realtime` → `default`
- **VehiclePositions:** `vehicle_positions` → `realtime` → `default`
- **ServiceAlerts:** `alerts` → `realtime` → `default`

> Setting an endpoint to `{}` explicitly sends **no headers** (useful for opting one public URL out of `realtime` or `default`).

### Header Value Sources

| `type`  | Fields                        | Description                                                                                                              |
| :------ | :---------------------------- | :----------------------------------------------------------------------------------------------------------------------- |
| `env`   | `name`, `prefix` _(optional)_ | Reads env var `GTFS_SECRET_<name>` (`name` must match `[A-Z0-9_]+`).                                                     |
| `file`  | `name`, `prefix` _(optional)_ | Reads a plain filename inside `SECRETS_DIR` (e.g., `/run/secrets/<name>`). Trailing newlines are stripped automatically. |
| `plain` | `value`                       | Static non-secret header (e.g., `Accept-Language`). Do not store tokens here.                                            |

### Examples

For Nysse in Tampere, use Digitransit key for static feed + Waltti token for all realtime feeds:

```sql
UPDATE meta.feeds
SET auth_headers = '{
  "static": {
    "digitransit-subscription-key": { "type": "file", "name": "digitransit_key" }
  },
  "realtime": {
    "Authorization": { "type": "file", "name": "waltti_token", "prefix": "Basic " }
  }
}'::jsonb
WHERE slug = 'tampere';
```

Supplying secrets at runtime:

```bash
DATABASE_URL="postgres://postgres:postgres@localhost:5432/gtfs" \
SECRETS_DIR="/run/secrets" \
RUST_LOG="gtfs_static_importer=info" \
./target/release/gtfs-static-importer --once
```
