-- Tampere / Nysse
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_updates_url, vehicle_pos_url, alerts_url)
VALUES (
    'tampere',
    'Tampere',
    'Europe/Helsinki',
    'https://data.itsfactory.fi/journeys/files/gtfs/latest/extended_gtfs_tampere.zip',
    'https://data.waltti.fi/tampere/api/gtfsrealtime/v1.0/feed/tripupdate',
    'https://data.waltti.fi/tampere/api/gtfsrealtime/v1.0/feed/vehicleposition',
    'https://data.waltti.fi/tampere/api/gtfsrealtime/v1.0/feed/servicealert'
);

UPDATE meta.feeds
SET auth_headers = '{
  "static": {},
  "realtime": {
    "Authorization": { "type": "file", "name": "waltti_token", "prefix": "Basic " }
  }
}'::jsonb
WHERE slug = 'tampere';

-- Lahti
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_updates_url, vehicle_pos_url, alerts_url)
VALUES (
    'lahti',
    'Lahti',
    'Europe/Helsinki',
    'https://tvv.fra1.digitaloceanspaces.com/223.zip',
    'https://data.waltti.fi/lahti/api/gtfsrealtime/v1.0/feed/tripupdate',
    'https://data.waltti.fi/lahti/api/gtfsrealtime/v1.0/feed/vehicleposition',
    'https://data.waltti.fi/lahti/api/gtfsrealtime/v1.0/feed/servicealert'
);

UPDATE meta.feeds
SET auth_headers = '{
  "static": {},
  "realtime": {
    "Authorization": { "type": "file", "name": "waltti_token", "prefix": "Basic " }
  }
}'::jsonb
WHERE slug = 'lahti';

-- Joensuu
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_updates_url, vehicle_pos_url, alerts_url)
VALUES (
    'joensuu',
    'Joensuu',
    'Europe/Helsinki',
    'https://tvv.fra1.digitaloceanspaces.com/207.zip',
    'https://data.waltti.fi/joensuu/api/gtfsrealtime/v1.0/feed/tripupdate',
    'https://data.waltti.fi/joensuu/api/gtfsrealtime/v1.0/feed/vehicleposition',
    'https://data.waltti.fi/joensuu/api/gtfsrealtime/v1.0/feed/servicealert'
);

UPDATE meta.feeds
SET auth_headers = '{
  "static": {},
  "realtime": {
    "Authorization": { "type": "file", "name": "waltti_token", "prefix": "Basic " }
  }
}'::jsonb
WHERE slug = 'joensuu';

-- Jyväskylä
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_updates_url, vehicle_pos_url, alerts_url)
VALUES (
    'jyvaskyla',
    'Jyväskylä',
    'Europe/Helsinki',
    'https://tvv.fra1.digitaloceanspaces.com/209.zip',
    'https://data.waltti.fi/jyvaskyla/api/gtfsrealtime/v1.0/feed/tripupdate',
    'https://data.waltti.fi/jyvaskyla/api/gtfsrealtime/v1.0/feed/vehicleposition',
    'https://data.waltti.fi/jyvaskyla/api/gtfsrealtime/v1.0/feed/servicealert'
);

UPDATE meta.feeds
SET auth_headers = '{
  "static": {},
  "realtime": {
    "Authorization": { "type": "file", "name": "waltti_token", "prefix": "Basic " }
  }
}'::jsonb
WHERE slug = 'jyvaskyla';

-- Oulu
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_updates_url, vehicle_pos_url, alerts_url)
VALUES (
    'oulu',
    'Oulu',
    'Europe/Helsinki',
    'https://tvv.fra1.digitaloceanspaces.com/229.zip',
    'https://data.waltti.fi/oulu/api/gtfsrealtime/v1.0/feed/tripupdate',
    'https://data.waltti.fi/oulu/api/gtfsrealtime/v1.0/feed/vehicleposition',
    'https://data.waltti.fi/oulu/api/gtfsrealtime/v1.0/feed/servicealert'
);

UPDATE meta.feeds
SET auth_headers = '{
  "static": {},
  "realtime": {
    "Authorization": { "type": "file", "name": "waltti_token", "prefix": "Basic " }
  }
}'::jsonb
WHERE slug = 'oulu';

-- HSL
INSERT INTO meta.feeds (slug, city, timezone, static_url, trip_updates_url, vehicle_pos_url, alerts_url, trip_key_mode)
VALUES (
    'hsl',
    'Helsinki',
    'Europe/Helsinki',
    'https://infopalvelut.storage.hsldev.com/gtfs/hsl.zip',
    'https://realtime.hsl.fi/realtime/trip-updates/v2/hsl',
    'https://realtime.hsl.fi/realtime/vehicle-positions/v2/hsl',
    'https://realtime.hsl.fi/realtime/service-alerts/v2/hsl',
    'composite'
);
