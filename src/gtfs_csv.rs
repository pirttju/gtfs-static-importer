use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use serde::Deserialize;
use std::io::{self, Read};

/// Strips a leading UTF-8 BOM (0xEF 0xBB 0xBF) if present.
/// Many agency GTFS exports include a BOM, which otherwise breaks CSV header matching.
pub struct BomStrippingReader<R> {
    inner: R,
    checked: bool,
    buf: [u8; 3],
    buf_pos: usize,
    buf_len: usize,
}

impl<R: Read> BomStrippingReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            checked: false,
            buf: [0; 3],
            buf_pos: 0,
            buf_len: 0,
        }
    }
}

impl<R: Read> Read for BomStrippingReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if !self.checked {
            self.checked = true;
            let mut read_total = 0;
            while read_total < 3 {
                match self.inner.read(&mut self.buf[read_total..])? {
                    0 => break,
                    n => read_total += n,
                }
            }
            if read_total == 3 && self.buf == [0xEF, 0xBB, 0xBF] {
                self.buf_len = 0;
            } else {
                self.buf_len = read_total;
            }
        }

        if self.buf_pos < self.buf_len {
            let n = (self.buf_len - self.buf_pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.buf_pos..self.buf_pos + n]);
            self.buf_pos += n;
            return Ok(n);
        }

        self.inner.read(out)
    }
}

/// Parses GTFS time strings like "08:15:00" or "25:45:30" into seconds since service-day 00:00.
pub fn parse_gtfs_time_sec(s: &str) -> Result<Option<i32>> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut parts = trimmed.split(':');
    let h: i32 = parts
        .next()
        .ok_or_else(|| anyhow!("invalid gtfs time: {s}"))?
        .parse()?;
    let m: i32 = parts
        .next()
        .ok_or_else(|| anyhow!("invalid gtfs time: {s}"))?
        .parse()?;
    let sec: i32 = parts
        .next()
        .ok_or_else(|| anyhow!("invalid gtfs time: {s}"))?
        .parse()?;
    Ok(Some(h * 3600 + m * 60 + sec))
}

/// Parses GTFS date strings "YYYYMMDD" into NaiveDate.
pub fn parse_gtfs_date(s: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y%m%d")
        .map_err(|e| anyhow!("invalid gtfs date '{s}': {e}"))
}

// --- Raw GTFS CSV Row Structs ---

#[derive(Debug, Deserialize)]
pub struct AgencyCsv {
    pub agency_id: Option<String>,
    pub agency_name: String,
    pub agency_url: Option<String>,
    pub agency_timezone: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RouteCsv {
    pub route_id: String,
    pub agency_id: Option<String>,
    pub route_short_name: Option<String>,
    pub route_long_name: Option<String>,
    pub route_type: i16,
    pub route_color: Option<String>,
    pub route_text_color: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StopCsv {
    pub stop_id: String,
    pub stop_code: Option<String>,
    pub stop_name: Option<String>,
    pub platform_code: Option<String>,
    pub location_type: Option<i16>,
    pub parent_station: Option<String>,
    pub stop_lat: Option<f64>,
    pub stop_lon: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct CalendarCsv {
    pub service_id: String,
    pub monday: u8,
    pub tuesday: u8,
    pub wednesday: u8,
    pub thursday: u8,
    pub friday: u8,
    pub saturday: u8,
    pub sunday: u8,
    pub start_date: String,
    pub end_date: String,
}

#[derive(Debug, Deserialize)]
pub struct CalendarDateCsv {
    pub service_id: String,
    pub date: String,
    pub exception_type: i16,
}

#[derive(Debug, Deserialize)]
pub struct ShapeCsv {
    pub shape_id: String,
    pub shape_pt_sequence: i32,
    pub shape_pt_lat: f64,
    pub shape_pt_lon: f64,
    pub shape_dist_traveled: Option<f32>,
}

#[derive(Debug, Deserialize)]
pub struct TripCsv {
    pub trip_id: String,
    pub route_id: String,
    pub service_id: String,
    pub trip_headsign: Option<String>,
    pub trip_short_name: Option<String>,
    pub direction_id: Option<i16>,
    pub block_id: Option<String>,
    pub shape_id: Option<String>,
    pub wheelchair_accessible: Option<i16>,
    pub bikes_allowed: Option<i16>,
}

#[derive(Debug, Deserialize)]
pub struct StopTimeCsv {
    pub trip_id: String,
    pub stop_sequence: i32,
    pub stop_id: String,
    pub arrival_time: Option<String>,
    pub departure_time: Option<String>,
    pub stop_headsign: Option<String>,
    pub pickup_type: Option<i16>,
    pub drop_off_type: Option<i16>,
    pub shape_dist_traveled: Option<f32>,
}

#[derive(Debug, Deserialize)]
pub struct FeedInfoCsv {
    pub feed_start_date: Option<String>,
    pub feed_end_date: Option<String>,
}