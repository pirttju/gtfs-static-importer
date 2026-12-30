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

Feeds requiring API keys or Bearer tokens are configured using secret indirection via the `meta.feeds.auth_headers` JSONB column. Raw tokens are never stored in PostgreSQL.

### Supported Header Sources

| `type`  | Fields                        | Description                                                                                                               |
| :------ | :---------------------------- | :------------------------------------------------------------------------------------------------------------------------ |
| `env`   | `name`, `prefix` _(optional)_ | Reads from env var `GTFS_SECRET_<name>` (`name` must match `[A-Z0-9_]+`).                                                 |
| `file`  | `name`, `prefix` _(optional)_ | Reads a single filename inside `SECRETS_DIR` (e.g., `/run/secrets/<name>`). Trailing newlines are stripped automatically. |
| `plain` | `value`                       | Static non-secret header (e.g., `Accept-Language`). Do not store tokens here.                                             |

### Configuration Example

1. Register the header mapping in PostgreSQL:

   ```sql
   UPDATE meta.feeds
   SET auth_headers = '{
     "digitransit-subscription-key": { "type": "file", "name": "digitransit_sub_key" }
   }'::jsonb
   WHERE slug = 'tampere';
   ```

2. Supply the secrets via environment variables and/or mounted secret files at runtime:

```bash
DATABASE_URL="postgres://postgres:postgres@localhost:5432/gtfs" \
SECRETS_DIR="/run/secrets" \
RUST_LOG="gtfs_static_importer=info" \
./target/release/gtfs-static-importer --once
```
