//! UTC daily totals shared by the local proxy and TUN. The desktop service
//! samples one session at a time while holding the app's single-instance lock.
use super::{Day, Snapshot};
use anyhow::{Result, ensure};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use time::OffsetDateTime;

const DAYS: usize = 31;
const FLUSH_PERIOD: Duration = Duration::from_secs(15);
const MAX_BYTES: u64 = 64 * 1024;

fn load(path: &Path) -> Result<Vec<Day>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES);
    let days: Vec<Day> = serde_json::from_slice(&bytes)?;
    ensure!(days.len() <= DAYS);
    for day in &days {
        ensure!(day.date.len() == 10);
        ensure!(day.date.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        }));
    }
    ensure!(days.windows(2).all(|d| d[0].date > d[1].date));
    Ok(days)
}

fn save(path: &Path, days: &[Day]) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().unwrap_or_else(|| Path::new(".")))?;
    serde_json::to_writer(&mut file, days)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub struct TrafficCounter {
    path: Option<PathBuf>,
    days: Vec<Day>,
    last: Instant,
    last_write: Option<Instant>,
    up: u64,
    down: u64,
    dirty: bool,
    error: bool,
}

impl TrafficCounter {
    pub fn new() -> Self {
        Self::at(
            crate::store::directory()
                .ok()
                .map(|dir| dir.join("traffic.v1.json")),
        )
    }

    fn at(path: Option<PathBuf>) -> Self {
        // In case of corruption keep counting in memory without replacing the file.
        let days = path.as_deref().and_then(|p| load(p).ok());
        let error = days.is_none();
        Self {
            path: path.filter(|_| !error),
            days: days.unwrap_or_default(),
            last: Instant::now(),
            last_write: None,
            up: 0,
            down: 0,
            dirty: false,
            error,
        }
    }

    pub fn snapshot(&mut self, up: u64, down: u64) -> Snapshot {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64().max(0.001);
        // A network interface can be recreated with its counters reset.
        let du = up.checked_sub(self.up).unwrap_or(up);
        let dd = down.checked_sub(self.down).unwrap_or(down);
        self.up = up;
        self.down = down;
        self.last = now;
        if du != 0 || dd != 0 {
            self.add(OffsetDateTime::now_utc().date().to_string(), du, dd);
        }
        if self.last_write.is_none_or(|t| t.elapsed() >= FLUSH_PERIOD) {
            self.flush();
        }
        Snapshot {
            up,
            down,
            tx: (du as f64 / elapsed) as u64,
            rx: (dd as f64 / elapsed) as u64,
            history: self.days.clone(),
            history_error: self.error,
            ..Snapshot::default()
        }
    }

    fn add(&mut self, date: String, up: u64, down: u64) {
        match self.days.binary_search_by(|d| date.cmp(&d.date)) {
            Ok(i) => {
                self.days[i].up = self.days[i].up.saturating_add(up);
                self.days[i].down = self.days[i].down.saturating_add(down);
            }
            Err(i) => {
                self.days.insert(i, Day { date, up, down });
                self.days.truncate(DAYS);
            }
        }
        self.dirty = true;
    }

    fn flush(&mut self) {
        if self.dirty
            && let Some(path) = &self.path
        {
            self.last_write = Some(Instant::now());
            self.error = save(path, &self.days).is_err();
            self.dirty = self.error;
        }
    }
}

impl Drop for TrafficCounter {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_accumulates_deltas_across_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("traffic.json"));
        {
            let mut meter = TrafficCounter::at(path.clone());
            let first = meter.snapshot(100, 200);
            assert!(!first.history_error);
            assert_eq!(first.history[0].down, 200);
            let idle = meter.snapshot(100, 200);
            assert_eq!((idle.tx, idle.rx), (0, 0));
            meter.snapshot(120, 210);
        }
        let mut meter = TrafficCounter::at(path);
        let data = meter.snapshot(5, 6);
        assert_eq!((data.up, data.down), (5, 6));
        assert_eq!(data.history.iter().map(|d| d.up).sum::<u64>(), 125);
        assert_eq!(data.history.iter().map(|d| d.down).sum::<u64>(), 216);
    }

    #[test]
    fn invalid_file_is_preserved_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("traffic.json");
        std::fs::write(&path, b"corrupt").unwrap();
        let sample = TrafficCounter::at(Some(path.clone())).snapshot(5, 10);
        assert!(sample.history_error);
        assert_eq!(sample.history[0].up, 5);
        assert_eq!(std::fs::read(path).unwrap(), b"corrupt");
    }

    #[test]
    fn history_keeps_latest_active_days_even_if_clock_moves_backward() {
        let mut meter = TrafficCounter::at(None);
        for i in 1..=31 {
            meter.add(format!("2026-01-{i:02}"), i, i);
        }
        meter.add("2026-02-01".into(), 9, 3);
        meter.add("2026-01-31".into(), 4, 2);
        assert_eq!(meter.days.len(), DAYS);
        assert_eq!(meter.days[0].date, "2026-02-01");
        assert_eq!(meter.days[1].up, 35);
        assert_eq!(meter.days[DAYS - 1].date, "2026-01-02");
    }
}
