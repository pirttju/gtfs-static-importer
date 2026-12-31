-- 1. Configure trip matching mode per feed ('trip_id' default vs 'composite' for HSL/Waltti/Digitransit)
ALTER TABLE meta.feeds
ADD COLUMN IF NOT EXISTS trip_key_mode TEXT NOT NULL DEFAULT 'trip_id'
    CHECK (trip_key_mode IN ('trip_id', 'composite'));

-- 2. Store first-stop departure time on gtfs_static.trips (automatically propagates to existing partitions)
ALTER TABLE gtfs_static.trips
ADD COLUMN IF NOT EXISTS start_time_sec INTEGER;