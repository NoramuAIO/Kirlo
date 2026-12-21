//! Persistent AI quota history & analytics stored in `%APPDATA%\Muelle\ai-usage-history.json`.
//!
//! Records real quota samples over time so the detailed AI Usage dashboard can
//! render hourly consumption bar charts, quota trend curves, peak usage time,
//! remaining percentages, and reset-window pacing without fabricating data.

use std::{
    collections::HashMap,
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

const MAX_SAMPLES: usize = 2048;
const RETENTION_SECS: i64 = 7 * 24 * 60 * 60;
const MIN_SAMPLE_INTERVAL_SECS: i64 = 5 * 60;
const RESET_MATCH_TOLERANCE_SECS: i64 = 10 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUsageSample {
    pub timestamp: i64,
    pub provider: String,
    pub used_percent: u8,
    pub window_minutes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderLastReading {
    pub used_percent: u8,
    pub window_minutes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    pub timestamp: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacingSummary {
    /// Percentage of the quota window already elapsed (`0..=100`).
    pub elapsed_percent: u8,
    /// Seconds left until quota reset (`>= 0`).
    pub remaining_secs: i64,
    /// Projected total usage percentage by reset at the current average rate (`0..=999`).
    pub projected_percent: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct AiUsageHistoryStore {
    pub samples: Vec<AiUsageSample>,
    /// Cumulative observed quota consumption per local hour (`0..24`), keyed by provider ID.
    pub hourly_totals: HashMap<String, [u32; 24]>,
    /// Cumulative observed quota consumption per weekday (`0 = Monday .. 6 = Sunday`), keyed by provider ID.
    pub weekday_totals: HashMap<String, [u32; 7]>,
    /// Most recent observed main-window reading per provider.
    pub last_readings: HashMap<String, ProviderLastReading>,
}

/// Default location `%APPDATA%\Muelle\ai-usage-history.json`.
#[must_use]
pub fn default_ai_usage_history_path() -> PathBuf {
    PathBuf::from(env::var_os("APPDATA").unwrap_or_default())
        .join("Muelle")
        .join("ai-usage-history.json")
}

/// Returns remaining quota percentage (`100 - used`, clamped cleanly).
#[must_use]
pub const fn remaining_percent(used_percent: u8) -> u8 {
    100u8.saturating_sub(used_percent)
}

/// Computes elapsed fraction and projected end-of-window usage for a quota window.
#[must_use]
pub fn window_pacing(
    used_percent: u8,
    window_minutes: i64,
    resets_at: Option<i64>,
    now_unix: i64,
) -> Option<PacingSummary> {
    let reset = resets_at?;
    let window_secs = window_minutes.saturating_mul(60);
    if window_secs <= 0 {
        return None;
    }
    let remaining_secs = (reset - now_unix).max(0);
    let elapsed_secs = (window_secs - remaining_secs).clamp(0, window_secs);
    let elapsed_ratio = elapsed_secs as f64 / window_secs as f64;
    let elapsed_percent = (elapsed_ratio * 100.0).round().clamp(0.0, 100.0) as u8;
    let projected_percent = if elapsed_ratio >= 0.05 {
        (f64::from(used_percent) / elapsed_ratio)
            .round()
            .clamp(0.0, 999.0) as u16
    } else {
        u16::from(used_percent)
    };
    Some(PacingSummary {
        elapsed_percent,
        remaining_secs,
        projected_percent,
    })
}

fn same_reset_cycle(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => (x - y).abs() <= RESET_MATCH_TOLERANCE_SECS,
        (None, None) => true,
        _ => false,
    }
}

impl AiUsageHistoryStore {
    /// Loads existing history or returns an empty store on missing/corrupt files.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        let text = String::from_utf8_lossy(&bytes);
        let trimmed = text.trim_start_matches('\u{FEFF}');
        serde_json::from_str(trimmed).unwrap_or_default()
    }

    /// Saves history atomically using a sibling temporary file + rename.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let mut file = fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        if fs::rename(&temp, path).is_err() {
            let _ = fs::remove_file(path);
            fs::rename(&temp, path)?;
        }
        Ok(())
    }

    /// Records a live provider main-window reading. Returns `true` when history changed.
    #[expect(
        clippy::too_many_arguments,
        reason = "Recording a reading takes provider identity, quota window fields, and caller-supplied local calendar coordinates for deterministic testing"
    )]
    pub fn record_reading(
        &mut self,
        provider: &str,
        used_percent: u8,
        window_minutes: i64,
        resets_at: Option<i64>,
        timestamp: i64,
        local_hour: u8,
        local_weekday: u8,
    ) -> bool {
        let key = provider.trim().to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        let used = used_percent.min(100);
        let hour = usize::from(local_hour.min(23));
        let weekday = usize::from(local_weekday.min(6));

        let mut changed = false;
        let prev = self.last_readings.get(&key).copied();

        let delta = match prev {
            Some(previous)
                if previous.window_minutes == window_minutes
                    && same_reset_cycle(previous.resets_at, resets_at)
                    && used > previous.used_percent =>
            {
                u32::from(used - previous.used_percent)
            }
            Some(previous) if !same_reset_cycle(previous.resets_at, resets_at) && used > 0 => {
                // New quota cycle started and already accumulated usage.
                u32::from(used)
            }
            None if used > 0 => {
                let empty_hourly = self
                    .hourly_totals
                    .get(&key)
                    .is_none_or(|arr| arr.iter().all(|&v| v == 0));
                if empty_hourly { u32::from(used) } else { 0 }
            }
            _ => 0,
        };

        if delta > 0 {
            let hourly = self.hourly_totals.entry(key.clone()).or_insert([0; 24]);
            hourly[hour] = hourly[hour].saturating_add(delta);
            let weekdays = self.weekday_totals.entry(key.clone()).or_insert([0; 7]);
            weekdays[weekday] = weekdays[weekday].saturating_add(delta);
            changed = true;
        }

        let should_push_sample = match self.samples.iter().rev().find(|s| s.provider == key) {
            None => true,
            Some(last) => {
                last.used_percent != used
                    || last.window_minutes != window_minutes
                    || !same_reset_cycle(last.resets_at, resets_at)
                    || timestamp.saturating_sub(last.timestamp) >= MIN_SAMPLE_INTERVAL_SECS
            }
        };

        if should_push_sample {
            self.samples.push(AiUsageSample {
                timestamp,
                provider: key.clone(),
                used_percent: used,
                window_minutes,
                resets_at,
            });
            let cutoff = timestamp.saturating_sub(RETENTION_SECS);
            self.samples.retain(|s| s.timestamp >= cutoff);
            if self.samples.len() > MAX_SAMPLES {
                let excess = self.samples.len() - MAX_SAMPLES;
                self.samples.drain(0..excess);
            }
            changed = true;
        }

        let next_reading = ProviderLastReading {
            used_percent: used,
            window_minutes,
            resets_at,
            timestamp,
        };
        if prev != Some(next_reading) {
            self.last_readings.insert(key, next_reading);
            changed = true;
        }

        changed
    }

    /// Hourly activity totals (`0..24`), optionally filtered to one provider.
    #[must_use]
    pub fn hourly_distribution(&self, provider: Option<&str>) -> [u32; 24] {
        let mut out = [0u32; 24];
        match provider {
            Some(id) => {
                let key = id.trim().to_ascii_lowercase();
                if let Some(arr) = self.hourly_totals.get(&key) {
                    out = *arr;
                }
            }
            None => {
                for arr in self.hourly_totals.values() {
                    for (slot, val) in out.iter_mut().zip(arr) {
                        *slot = slot.saturating_add(*val);
                    }
                }
            }
        }
        out
    }

    /// Weekday activity totals (`0 = Monday .. 6 = Sunday`), optionally filtered to one provider.
    #[must_use]
    pub fn weekday_distribution(&self, provider: Option<&str>) -> [u32; 7] {
        let mut out = [0u32; 7];
        match provider {
            Some(id) => {
                let key = id.trim().to_ascii_lowercase();
                if let Some(arr) = self.weekday_totals.get(&key) {
                    out = *arr;
                }
            }
            None => {
                for arr in self.weekday_totals.values() {
                    for (slot, val) in out.iter_mut().zip(arr) {
                        *slot = slot.saturating_add(*val);
                    }
                }
            }
        }
        out
    }

    /// Returns `(hour_0_23, total)` with the highest recorded usage, or `None` if all zero.
    #[must_use]
    pub fn peak_hour(&self, provider: Option<&str>) -> Option<(u8, u32)> {
        let dist = self.hourly_distribution(provider);
        dist.into_iter()
            .enumerate()
            .filter(|(_, val)| *val > 0)
            .max_by_key(|&(_, val)| val)
            .map(|(hour, val)| (hour as u8, val))
    }

    /// Returns `(weekday_0_6, total)` with the highest recorded usage, or `None` if all zero.
    #[must_use]
    pub fn peak_weekday(&self, provider: Option<&str>) -> Option<(u8, u32)> {
        let dist = self.weekday_distribution(provider);
        dist.into_iter()
            .enumerate()
            .filter(|(_, val)| *val > 0)
            .max_by_key(|&(_, val)| val)
            .map(|(day, val)| (day as u8, val))
    }

    /// Chronological usage trend points `(timestamp, used_percent)` up to `max_points`.
    #[must_use]
    pub fn trend_points(&self, provider: Option<&str>, max_points: usize) -> Vec<(i64, u8)> {
        if max_points == 0 {
            return Vec::new();
        }
        let filter_key = provider.map(|p| p.trim().to_ascii_lowercase());
        let matching: Vec<(i64, u8)> = self
            .samples
            .iter()
            .filter(|s| filter_key.as_ref().is_none_or(|key| s.provider == *key))
            .map(|s| (s.timestamp, s.used_percent))
            .collect();
        if matching.len() <= max_points {
            return matching;
        }
        let start = matching.len() - max_points;
        matching[start..].to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_deltas_peak_hour_and_reset_cycles_accurately() {
        let mut store = AiUsageHistoryStore::default();
        let reset1 = Some(1_700_018_000);
        // First reading at 14:00 Wednesday (weekday = 2): 15% used.
        assert!(store.record_reading("claude", 15, 300, reset1, 1_700_000_000, 14, 2));
        // Repeated identical reading 1 minute later: only timestamp updates, no double counting.
        store.record_reading("claude", 15, 300, reset1, 1_700_000_060, 14, 2);
        assert_eq!(store.hourly_distribution(Some("claude"))[14], 15);

        // Heavy usage at 21:00 Wednesday: climbs from 15% -> 55% (+40).
        assert!(store.record_reading("claude", 55, 300, reset1, 1_700_003_600, 21, 2));
        assert_eq!(store.hourly_distribution(Some("claude"))[21], 40);
        assert_eq!(store.peak_hour(Some("claude")), Some((21, 40)));
        assert_eq!(store.peak_weekday(Some("claude")), Some((2, 55)));

        // New reset cycle starts next day at 10:00 Thursday (weekday = 3) with 12% used.
        let reset2 = Some(1_700_100_000);
        assert!(store.record_reading("claude", 12, 300, reset2, 1_700_080_000, 10, 3));
        assert_eq!(store.hourly_distribution(Some("claude"))[10], 12);
        assert_eq!(store.peak_hour(None), Some((21, 40)));
        assert_eq!(store.trend_points(Some("claude"), 10).len(), 3);
    }

    #[test]
    fn remaining_and_window_pacing_compute_expected_rates() {
        assert_eq!(remaining_percent(32), 68);
        assert_eq!(remaining_percent(100), 0);
        assert_eq!(remaining_percent(120), 0);

        // 5-hour window (18_000s), halfway through (9_000s left), 40% used => 80% projected.
        let Some(p) = window_pacing(40, 300, Some(100_000), 91_000) else {
            panic!("valid pacing");
        };
        assert_eq!(p.elapsed_percent, 50);
        assert_eq!(p.remaining_secs, 9_000);
        assert_eq!(p.projected_percent, 80);
    }

    #[test]
    fn store_round_trips_on_disk() -> io::Result<()> {
        let dir = env::temp_dir().join(format!("muelle-ai-hist-test-{}", std::process::id()));
        let path = dir.join("ai-usage-history.json");
        let _ = fs::remove_dir_all(&dir);

        let mut store = AiUsageHistoryStore::default();
        store.record_reading("gemini", 28, 300, Some(2_000_000_000), 1_999_990_000, 16, 4);
        store.save(&path)?;

        let loaded = AiUsageHistoryStore::load(&path);
        assert_eq!(loaded, store);
        assert_eq!(loaded.peak_hour(Some("gemini")), Some((16, 28)));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
