CREATE EXTENSION IF NOT EXISTS postgis;

CREATE SCHEMA IF NOT EXISTS meta;
CREATE SCHEMA IF NOT EXISTS gtfs_static;

CREATE TABLE IF NOT EXISTS meta.feeds (
    feed_id                    SMALLINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    slug                       TEXT UNIQUE NOT NULL,
    city                       TEXT NOT NULL,
    timezone                   TEXT NOT NULL,
    static_url                 TEXT NOT NULL,
    auth_headers               JSONB NOT NULL DEFAULT '{}'::jsonb,
    trip_updates_url           TEXT,
    vehicle_pos_url            TEXT,
    alerts_url                 TEXT,
    is_active                  BOOLEAN NOT NULL DEFAULT TRUE,
    static_etag                TEXT,
    static_last_synced         TIMESTAMPTZ,
    static_valid_from          DATE,
    static_valid_until         DATE,
    trip_key_mode              TEXT NOT NULL DEFAULT 'trip_id' CHECK (trip_key_mode IN ('trip_id', 'composite')),
    trip_updates_interval_secs INTEGER DEFAULT 60,
    vehicle_pos_interval_secs  INTEGER DEFAULT 15,
    alerts_interval_secs       INTEGER DEFAULT 300
);

-- All static tables are LIST-partitioned by feed_id for atomic zero-bloat swaps

CREATE TABLE IF NOT EXISTS gtfs_static.agencies (
    feed_id         SMALLINT NOT NULL,
    agency_id       TEXT NOT NULL,
    agency_name     TEXT NOT NULL,
    agency_url      TEXT,
    agency_timezone TEXT,
    PRIMARY KEY (feed_id, agency_id)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.routes (
    feed_id          SMALLINT NOT NULL,
    route_id         TEXT NOT NULL,
    agency_id        TEXT,
    route_short_name TEXT,
    route_long_name  TEXT,
    route_type       SMALLINT NOT NULL,
    route_color      VARCHAR(6),
    route_text_color VARCHAR(6),
    PRIMARY KEY (feed_id, route_id)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.stops (
    feed_id        SMALLINT NOT NULL,
    stop_id        TEXT NOT NULL,
    stop_code      TEXT,
    stop_name      TEXT NOT NULL,
    platform_code  TEXT,
    location_type  SMALLINT NOT NULL DEFAULT 0,
    parent_station TEXT,
    geom           GEOGRAPHY(Point, 4326),
    PRIMARY KEY (feed_id, stop_id)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.calendar (
    feed_id    SMALLINT NOT NULL,
    service_id TEXT NOT NULL,
    monday     BOOLEAN NOT NULL,
    tuesday    BOOLEAN NOT NULL,
    wednesday  BOOLEAN NOT NULL,
    thursday   BOOLEAN NOT NULL,
    friday     BOOLEAN NOT NULL,
    saturday   BOOLEAN NOT NULL,
    sunday     BOOLEAN NOT NULL,
    start_date DATE NOT NULL,
    end_date   DATE NOT NULL,
    PRIMARY KEY (feed_id, service_id)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.calendar_dates (
    feed_id        SMALLINT NOT NULL,
    service_id     TEXT NOT NULL,
    service_date   DATE NOT NULL,
    exception_type SMALLINT NOT NULL,
    PRIMARY KEY (feed_id, service_id, service_date)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.shapes (
    feed_id             SMALLINT NOT NULL,
    shape_id            TEXT NOT NULL,
    shape_pt_sequence   INTEGER NOT NULL,
    shape_pt_lat        DOUBLE PRECISION NOT NULL,
    shape_pt_lon        DOUBLE PRECISION NOT NULL,
    shape_dist_traveled REAL,
    PRIMARY KEY (feed_id, shape_id, shape_pt_sequence)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.trips (
    feed_id               SMALLINT NOT NULL,
    trip_id               TEXT NOT NULL,
    route_id              TEXT NOT NULL,
    service_id            TEXT NOT NULL,
    trip_headsign         TEXT,
    trip_short_name       TEXT,
    direction_id          SMALLINT,
    block_id              TEXT,
    shape_id              TEXT,
    wheelchair_accessible SMALLINT,
    bikes_allowed         SMALLINT,
    start_time_sec        INTEGER,
    PRIMARY KEY (feed_id, trip_id)
) PARTITION BY LIST (feed_id);

CREATE TABLE IF NOT EXISTS gtfs_static.stop_times (
    feed_id             SMALLINT NOT NULL,
    trip_id             TEXT NOT NULL,
    stop_sequence       INTEGER NOT NULL,
    stop_id             TEXT NOT NULL,
    arrival_sec         INTEGER,
    departure_sec       INTEGER,
    stop_headsign       TEXT,
    pickup_type         SMALLINT NOT NULL DEFAULT 0,
    drop_off_type       SMALLINT NOT NULL DEFAULT 0,
    shape_dist_traveled REAL,
    PRIMARY KEY (feed_id, trip_id, stop_sequence)
) PARTITION BY LIST (feed_id);