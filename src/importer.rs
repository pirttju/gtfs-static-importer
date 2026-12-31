use crate::auth::{HeaderAuthConfig, SecretResolver};
use crate::gtfs_csv::*;
use anyhow::{anyhow, Context, Result};
use bytes::Bytes;
use chrono::{NaiveDate, Utc};
use futures_util::{pin_mut, SinkExt, StreamExt};
use reqwest::header::{ETAG, IF_NONE_MATCH};
use reqwest::StatusCode;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use tokio::sync::mpsc;
use tokio_postgres::Client;
use tracing::{info, warn};
use zip::ZipArchive;

const STATIC_TABLES: &[&str] = &[
    "agencies",
    "routes",
    "stops",
    "calendar",
    "calendar_dates",
    "shapes",
    "trips",
    "stop_times",
];

/// Flush chunk size for streaming COPY (~256 KB balances syscalls and memory).
const COPY_CHUNK_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct FeedConfig {
    pub feed_id: i16,
    pub slug: String,
    pub static_url: String,
    pub static_etag: Option<String>,
    pub auth_headers: HeaderAuthConfig,
}

pub struct StaticImporter {
    http: reqwest::Client,
    secrets: SecretResolver,
}

impl StaticImporter {
    pub fn new(secrets: SecretResolver) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent("gtfs-enthusiast-backend/0.1")
            .timeout(std::time::Duration::from_secs(300))
            .build()?;
        Ok(Self { http, secrets })
    }

    /// Runs the full import lifecycle for a single feed.
    pub async fn sync_feed(&self, pg: &mut Client, feed: &FeedConfig) -> Result<bool> {
        info!(feed = %feed.slug, feed_id = feed.feed_id, "Checking static GTFS feed");

        // 1. Download ZIP to a temporary file on disk (respecting ETag)
        let Some((temp_zip, new_etag)) = self.download_zip(feed).await? else {
            info!(feed = %feed.slug, "Feed unchanged (HTTP 304), skipping import");
            return Ok(false);
        };

        let zip_path = temp_zip.path().to_path_buf();
        let version = Utc::now().timestamp();
        let fid = feed.feed_id;

        // 2. Create unattached versioned staging tables
        info!(feed = %feed.slug, version, "Creating staging tables");
        self.create_staging_tables(pg, fid, version).await?;

        // Ensure staging tables are cleaned up if anything fails before the swap
        let load_result = self
            .load_and_index_staging(pg, fid, version, &zip_path)
            .await;

        let (valid_from, valid_until) = match load_result {
            Ok(validity) => validity,
            Err(err) => {
                warn!(feed = %feed.slug, "Import failed, dropping staging tables: {err:#}");
                let _ = self.drop_staging_tables(pg, fid, version).await;
                return Err(err);
            }
        };

        // 3. Atomic partition swap + metadata update
        info!(feed = %feed.slug, version, "Swapping partitions atomically");
        self.swap_partitions(pg, fid, version, new_etag.as_deref(), valid_from, valid_until)
            .await?;

        info!(feed = %feed.slug, version, "Static GTFS import complete");
        Ok(true)
    }

    async fn download_zip(
        &self,
        feed: &FeedConfig,
    ) -> Result<Option<(NamedTempFile, Option<String>)>> {
        let auth_headers = self
            .secrets
            .resolve_headers(&feed.auth_headers)
            .await
            .with_context(|| format!("resolving auth headers for feed '{}'", feed.slug))?;

        let mut req = self.http.get(&feed.static_url).headers(auth_headers);
        if let Some(etag) = &feed.static_etag {
            req = req.header(IF_NONE_MATCH, etag);
        }

        let resp = req.send().await.context("downloading static GTFS zip")?;
        if resp.status() == StatusCode::NOT_MODIFIED {
            return Ok(None);
        }
        let resp = resp.error_for_status()?;

        let new_etag = resp
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);

        let mut tmp = NamedTempFile::new()?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let data = chunk?;
            tmp.write_all(&data)?;
        }
        tmp.flush()?;

        Ok(Some((tmp, new_etag)))
    }

    fn staging_name(table: &str, feed_id: i16, version: i64) -> String {
        format!("{table}_f{feed_id}_{version}")
    }

    async fn create_staging_tables(&self, pg: &Client, feed_id: i16, version: i64) -> Result<()> {
        for &table in STATIC_TABLES {
            let stg = Self::staging_name(table, feed_id, version);
            // INCLUDING DEFAULTS copies column types/defaults, NOT indexes (built post-COPY for speed)
            let sql = format!(
                "CREATE UNLOGGED TABLE gtfs_static.{stg} (LIKE gtfs_static.{table} INCLUDING DEFAULTS)"
            );
            // Note: UNLOGGED makes bulk COPY + index build much faster; we flip to LOGGED before ATTACH
            // (PostgreSQL requires attached partitions of logged tables to be logged).
            // Alternatively, omit UNLOGGED if you use streaming replication.
            pg.execute(&sql, &[]).await?;
        }
        Ok(())
    }

    async fn drop_staging_tables(&self, pg: &Client, feed_id: i16, version: i64) -> Result<()> {
        for &table in STATIC_TABLES {
            let stg = Self::staging_name(table, feed_id, version);
            let sql = format!("DROP TABLE IF EXISTS gtfs_static.{stg}");
            pg.execute(&sql, &[]).await?;
        }
        Ok(())
    }

    async fn load_and_index_staging(
        &self,
        pg: &Client,
        feed_id: i16,
        version: i64,
        zip_path: &Path,
    ) -> Result<(Option<NaiveDate>, Option<NaiveDate>)> {
        // --- 1. agency.txt ---
        self.copy_zip_entry::<AgencyCsv, _>(
            pg,
            zip_path,
            "agency.txt",
            true,
            &format!(
                "COPY gtfs_static.{} (feed_id, agency_id, agency_name, agency_url, agency_timezone) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("agencies", feed_id, version)
            ),
            move |row, w| {
                // GTFS allows omitting agency_id when there is only 1 agency
                let agency_id = row
                    .agency_id
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "_default_".to_string());
                w.serialize((feed_id, agency_id, row.agency_name, row.agency_url, row.agency_timezone))
            },
        )
        .await?;

        // --- 2. routes.txt ---
        self.copy_zip_entry::<RouteCsv, _>(
            pg,
            zip_path,
            "routes.txt",
            true,
            &format!(
                "COPY gtfs_static.{} (feed_id, route_id, agency_id, route_short_name, route_long_name, route_type, route_color, route_text_color) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("routes", feed_id, version)
            ),
            move |row, w| {
                w.serialize((
                    feed_id,
                    row.route_id,
                    row.agency_id,
                    row.route_short_name,
                    row.route_long_name,
                    row.route_type,
                    row.route_color.map(|c| c.chars().take(6).collect::<String>()),
                    row.route_text_color.map(|c| c.chars().take(6).collect::<String>()),
                ))
            },
        )
        .await?;

        // --- 3. stops.txt ---
        self.copy_zip_entry::<StopCsv, _>(
            pg,
            zip_path,
            "stops.txt",
            true,
            &format!(
                "COPY gtfs_static.{} (feed_id, stop_id, stop_code, stop_name, platform_code, location_type, parent_station, geom) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("stops", feed_id, version)
            ),
            move |row, w| {
                let ewkt = match (row.stop_lon, row.stop_lat) {
                    (Some(lon), Some(lat)) => Some(format!("SRID=4326;POINT({lon} {lat})")),
                    _ => None,
                };
                let stop_name = row.stop_name.filter(|s| !s.is_empty()).unwrap_or_else(|| "Unnamed".into());
                w.serialize((
                    feed_id,
                    row.stop_id,
                    row.stop_code,
                    stop_name,
                    row.platform_code,
                    row.location_type.unwrap_or(0),
                    row.parent_station,
                    ewkt,
                ))
            },
        )
        .await?;

        // --- 4. calendar.txt (optional) ---
        self.copy_zip_entry::<CalendarCsv, _>(
            pg,
            zip_path,
            "calendar.txt",
            false,
            &format!(
                "COPY gtfs_static.{} (feed_id, service_id, monday, tuesday, wednesday, thursday, friday, saturday, sunday, start_date, end_date) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("calendar", feed_id, version)
            ),
            move |row, w| {
                let start = parse_gtfs_date(&row.start_date)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                let end = parse_gtfs_date(&row.end_date)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                w.serialize((
                    feed_id,
                    row.service_id,
                    row.monday == 1,
                    row.tuesday == 1,
                    row.wednesday == 1,
                    row.thursday == 1,
                    row.friday == 1,
                    row.saturday == 1,
                    row.sunday == 1,
                    start.format("%Y-%m-%d").to_string(),
                    end.format("%Y-%m-%d").to_string(),
                ))
            },
        )
        .await?;

        // --- 5. calendar_dates.txt (optional) ---
        self.copy_zip_entry::<CalendarDateCsv, _>(
            pg,
            zip_path,
            "calendar_dates.txt",
            false,
            &format!(
                "COPY gtfs_static.{} (feed_id, service_id, service_date, exception_type) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("calendar_dates", feed_id, version)
            ),
            move |row, w| {
                let dt = parse_gtfs_date(&row.date)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                w.serialize((
                    feed_id,
                    row.service_id,
                    dt.format("%Y-%m-%d").to_string(),
                    row.exception_type,
                ))
            },
        )
        .await?;

        // --- 6. shapes.txt (optional) ---
        self.copy_zip_entry::<ShapeCsv, _>(
            pg,
            zip_path,
            "shapes.txt",
            false,
            &format!(
                "COPY gtfs_static.{} (feed_id, shape_id, shape_pt_sequence, shape_pt_lat, shape_pt_lon, shape_dist_traveled) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("shapes", feed_id, version)
            ),
            move |row, w| {
                w.serialize((
                    feed_id,
                    row.shape_id,
                    row.shape_pt_sequence,
                    row.shape_pt_lat,
                    row.shape_pt_lon,
                    row.shape_dist_traveled,
                ))
            },
        )
        .await?;

        // --- 7. trips.txt ---
        self.copy_zip_entry::<TripCsv, _>(
            pg,
            zip_path,
            "trips.txt",
            true,
            &format!(
                "COPY gtfs_static.{} (feed_id, trip_id, route_id, service_id, trip_headsign, trip_short_name, direction_id, block_id, shape_id, wheelchair_accessible, bikes_allowed) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("trips", feed_id, version)
            ),
            move |row, w| {
                w.serialize((
                    feed_id,
                    row.trip_id,
                    row.route_id,
                    row.service_id,
                    row.trip_headsign,
                    row.trip_short_name,
                    row.direction_id,
                    row.block_id,
                    row.shape_id,
                    row.wheelchair_accessible,
                    row.bikes_allowed,
                ))
            },
        )
        .await?;

        // --- 8. stop_times.txt (typically the largest file) ---
        self.copy_zip_entry::<StopTimeCsv, _>(
            pg,
            zip_path,
            "stop_times.txt",
            true,
            &format!(
                "COPY gtfs_static.{} (feed_id, trip_id, stop_sequence, stop_id, arrival_sec, departure_sec, stop_headsign, pickup_type, drop_off_type, shape_dist_traveled) FROM STDIN WITH (FORMAT csv)",
                Self::staging_name("stop_times", feed_id, version)
            ),
            move |row, w| {
                let arr = row
                    .arrival_time
                    .as_deref()
                    .map(parse_gtfs_time_sec)
                    .transpose()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
                    .flatten();
                let dep = row
                    .departure_time
                    .as_deref()
                    .map(parse_gtfs_time_sec)
                    .transpose()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
                    .flatten();

                w.serialize((
                    feed_id,
                    row.trip_id,
                    row.stop_sequence,
                    row.stop_id,
                    arr,
                    dep,
                    row.stop_headsign,
                    row.pickup_type.unwrap_or(0),
                    row.drop_off_type.unwrap_or(0),
                    row.shape_dist_traveled,
                ))
            },
        )
        .await?;

        // Populate trips.start_time_sec from each trip's first stop_time (used for composite RT matching)
        let trips_stg = Self::staging_name("trips", feed_id, version);
        let st_stg = Self::staging_name("stop_times", feed_id, version);
        pg.execute(
            &format!(
                "UPDATE gtfs_static.{trips_stg} t
                SET start_time_sec = fs.start_sec
                FROM (
                    SELECT DISTINCT ON (trip_id)
                            trip_id,
                            COALESCE(departure_sec, arrival_sec) AS start_sec
                    FROM gtfs_static.{st_stg}
                    ORDER BY trip_id, stop_sequence ASC
                ) fs
                WHERE t.trip_id = fs.trip_id"
            ),
            &[],
        )
        .await
        .context("populating trips.start_time_sec")?;

        // Read optional feed_info.txt for validity dates
        let validity = Self::read_feed_info_dates(zip_path)?;

        // Build PKs, secondary indexes, CHECK constraints, and convert to LOGGED before ATTACH
        self.build_staging_indexes_and_constraints(pg, feed_id, version)
            .await?;

        Ok(validity)
    }

    /// Streams a CSV file from the ZIP archive directly into a PostgreSQL COPY sink.
    /// Uses `spawn_blocking` + a bounded channel so synchronous ZIP decompression never blocks Tokio.
    async fn copy_zip_entry<T, F>(
        &self,
        pg: &Client,
        zip_path: &Path,
        entry_name: &str,
        required: bool,
        copy_sql: &str,
        transform: F,
    ) -> Result<u64>
    where
        T: serde::de::DeserializeOwned + Send + 'static,
        F: Fn(T, &mut csv::Writer<Vec<u8>>) -> csv::Result<()> + Send + 'static,
    {
        let zip_path: PathBuf = zip_path.to_path_buf();
        let entry_name_owned = entry_name.to_string();

        // Quick check whether the file exists in the archive
        {
            let file = File::open(&zip_path)?;
            let mut archive = ZipArchive::new(file)?;
            if archive.by_name(entry_name).is_err() {
                if required {
                    return Err(anyhow!("required GTFS file '{entry_name}' missing from archive"));
                }
                info!(file = entry_name, "Optional GTFS file not present, leaving partition empty");
                return Ok(0);
            }
        }

        let (tx, mut rx) = mpsc::channel::<Result<Bytes>>(8);

        // Producer task: unzip -> parse CSV -> serialize cleaned CSV chunks
        let producer = tokio::task::spawn_blocking(move || -> Result<()> {
            let file = File::open(&zip_path)?;
            let mut archive = ZipArchive::new(file)?;
            let entry = archive.by_name(&entry_name_owned)?;
            let reader = BomStrippingReader::new(entry);

            let mut csv_in = csv::ReaderBuilder::new()
                .trim(csv::Trim::All)
                .flexible(true) // Tolerate feeds with occasional trailing columns
                .from_reader(reader);

            let mut csv_out = csv::WriterBuilder::new()
                .has_headers(false)
                .from_writer(Vec::with_capacity(COPY_CHUNK_BYTES + 4096));

            for (idx, record) in csv_in.deserialize::<T>().enumerate() {
                let row = record.with_context(|| {
                    format!("parsing {entry_name_owned} at row {}", idx + 2)
                })?;

                transform(row, &mut csv_out).with_context(|| {
                    format!("transforming {entry_name_owned} at row {}", idx + 2)
                })?;

                if csv_out.get_ref().len() >= COPY_CHUNK_BYTES {
                    let old_writer = std::mem::replace(
                        &mut csv_out,
                        csv::WriterBuilder::new()
                            .has_headers(false)
                            .from_writer(Vec::with_capacity(COPY_CHUNK_BYTES + 4096)),
                    );
                    let chunk = old_writer.into_inner().map_err(|e| e.into_error())?;
                    if tx.blocking_send(Ok(Bytes::from(chunk))).is_err() {
                        return Ok(()); // Consumer aborted
                    }
                }
            }

            let tail = csv_out.into_inner()?;
            if !tail.is_empty() {
                let _ = tx.blocking_send(Ok(Bytes::from(tail)));
            }
            Ok(())
        });

        // Consumer (async): stream chunks into PostgreSQL COPY
        let sink = pg.copy_in(copy_sql).await.context("starting COPY")?;
        pin_mut!(sink);

        while let Some(msg) = rx.recv().await {
            let chunk = msg?;
            sink.as_mut().send(chunk).await.context("sending COPY chunk")?;
        }

        // Verify producer didn't fail before committing COPY
        producer.await.context("producer task panicked")??;

        let rows = sink.as_mut().finish().await.context("finishing COPY")?;
        info!(file = entry_name, rows, "Loaded via COPY");
        Ok(rows)
    }

    /// Builds PKs, query indexes, and partition CHECK constraints on staging tables
    /// BEFORE acquiring any lock on the parent partitioned tables.
    async fn build_staging_indexes_and_constraints(
        &self,
        pg: &Client,
        feed_id: i16,
        version: i64,
    ) -> Result<()> {
        info!(feed_id, version, "Building indexes & constraints on staging tables");

        let s = |t: &str| Self::staging_name(t, feed_id, version);

        // 1. Flip UNLOGGED -> LOGGED + add CHECK (feed_id = X) so ATTACH skips table scans
        for &table in STATIC_TABLES {
            let stg = s(table);
            pg.batch_execute(&format!(
                "ALTER TABLE gtfs_static.{stg} SET LOGGED;
                 ALTER TABLE gtfs_static.{stg} ADD CONSTRAINT chk_{stg}_fid CHECK (feed_id = {feed_id});"
            ))
            .await?;
        }

        // 2. Primary keys (must match parent partition table PKs) + enthusiast query indexes
        let ddl = format!(
            "
            ALTER TABLE gtfs_static.{agencies} ADD PRIMARY KEY (feed_id, agency_id);

            ALTER TABLE gtfs_static.{routes} ADD PRIMARY KEY (feed_id, route_id);

            ALTER TABLE gtfs_static.{stops} ADD PRIMARY KEY (feed_id, stop_id);
            CREATE INDEX idx_{stops}_geom ON gtfs_static.{stops} USING GIST (geom);
            CREATE INDEX idx_{stops}_code ON gtfs_static.{stops} (feed_id, stop_code);

            ALTER TABLE gtfs_static.{calendar} ADD PRIMARY KEY (feed_id, service_id);
            ALTER TABLE gtfs_static.{calendar_dates} ADD PRIMARY KEY (feed_id, service_id, service_date);
            ALTER TABLE gtfs_static.{shapes} ADD PRIMARY KEY (feed_id, shape_id, shape_pt_sequence);

            ALTER TABLE gtfs_static.{trips} ADD PRIMARY KEY (feed_id, trip_id);
            CREATE INDEX idx_{trips}_route ON gtfs_static.{trips} (feed_id, route_id);
            CREATE INDEX idx_{trips}_block ON gtfs_static.{trips} (feed_id, block_id) WHERE block_id IS NOT NULL;
            CREATE INDEX idx_{trips}_composite
                ON gtfs_static.{trips} (feed_id, route_id, COALESCE(direction_id, -1), start_time_sec)
                WHERE start_time_sec IS NOT NULL;

            ALTER TABLE gtfs_static.{stop_times} ADD PRIMARY KEY (feed_id, trip_id, stop_sequence);
            CREATE INDEX idx_{stop_times}_stop_dep ON gtfs_static.{stop_times} (feed_id, stop_id, departure_sec);
            ",
            agencies = s("agencies"),
            routes = s("routes"),
            stops = s("stops"),
            calendar = s("calendar"),
            calendar_dates = s("calendar_dates"),
            shapes = s("shapes"),
            trips = s("trips"),
            stop_times = s("stop_times"),
        );

        pg.batch_execute(&ddl).await.context("building staging indexes")?;

        // 3. ANALYZE so the query planner has fresh statistics the instant we swap
        for &table in STATIC_TABLES {
            pg.execute(&format!("ANALYZE gtfs_static.{}", s(table)), &[]).await?;
        }

        Ok(())
    }

    /// Atomically swaps all static partitions for `feed_id` in a single transaction.
    async fn swap_partitions(
        &self,
        pg: &mut Client,
        feed_id: i16,
        version: i64,
        new_etag: Option<&str>,
        valid_from: Option<NaiveDate>,
        valid_until: Option<NaiveDate>,
    ) -> Result<()> {
        let tx = pg.transaction().await?;
        let mut old_tables = Vec::new();

        for &table in STATIC_TABLES {
            // Find currently attached partition (if any) for this feed_id
            let existing: Option<String> = tx
                .query_opt(
                    r#"SELECT c.relname
                    FROM pg_inherits i
                    JOIN pg_class c ON c.oid = i.inhrelid
                    JOIN pg_class p ON p.oid = i.inhparent
                    JOIN pg_namespace n ON n.oid = p.relnamespace
                    WHERE n.nspname = 'gtfs_static'
                        AND p.relname = $1
                        AND pg_get_expr(c.relpartbound, c.oid) ~ format('^FOR VALUES IN \(''?%s''?(::smallint)?\)$', $2::smallint)"#,
                    &[&table, &feed_id],
                )
                .await?
                .map(|r| r.get(0));

            if let Some(old_name) = existing {
                tx.execute(
                    &format!("ALTER TABLE gtfs_static.{table} DETACH PARTITION gtfs_static.{old_name}"),
                    &[],
                )
                .await?;
                old_tables.push(old_name);
            }

            let stg = Self::staging_name(table, feed_id, version);
            tx.execute(
                &format!(
                    "ALTER TABLE gtfs_static.{table} ATTACH PARTITION gtfs_static.{stg} FOR VALUES IN ({feed_id})"
                ),
                &[],
            )
            .await?;

            // Once attached, the partition boundary enforces feed_id = X; drop the temporary CHECK constraint
            tx.execute(
                &format!("ALTER TABLE gtfs_static.{stg} DROP CONSTRAINT chk_{stg}_fid"),
                &[],
            )
            .await?;
        }

        tx.execute(
            "UPDATE meta.feeds
             SET static_etag = $2,
                 static_last_synced = NOW(),
                 static_valid_from = $3,
                 static_valid_until = $4
             WHERE feed_id = $1",
            &[&feed_id, &new_etag, &valid_from, &valid_until],
        )
        .await?;

        tx.commit().await?;

        // Drop detached old partitions outside the swap transaction to minimize lock duration
        for old_name in old_tables {
            pg.execute(&format!("DROP TABLE IF EXISTS gtfs_static.{old_name}"), &[])
                .await?;
        }

        Ok(())
    }

    fn read_feed_info_dates(zip_path: &Path) -> Result<(Option<NaiveDate>, Option<NaiveDate>)> {
        let file = File::open(zip_path)?;
        let mut archive = ZipArchive::new(file)?;
        let Ok(entry) = archive.by_name("feed_info.txt") else {
            return Ok((None, None));
        };
        let mut rdr = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(BomStrippingReader::new(entry));

        if let Some(Ok(info)) = rdr.deserialize::<FeedInfoCsv>().next() {
            let from = info.feed_start_date.as_deref().and_then(|s| parse_gtfs_date(s).ok());
            let until = info.feed_end_date.as_deref().and_then(|s| parse_gtfs_date(s).ok());
            return Ok((from, until));
        }
        Ok((None, None))
    }
}