//! Daily totals per catalog node, shared by the local proxy and TUN.
//! Only the desktop service writes, including when closing the previous node.
use super::{Day, Snapshot, Usage, local_now};
use crate::catalog;
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufWriter, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use time::{Date, util::days_in_month};

const DAYS: usize = 31;
const FLUSH_PERIOD: Duration = Duration::from_secs(15);
const MAX_APPS: usize = 512;
const MAX_SITES: usize = 4096;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

// Distinguish identical endpoints from different feeds, as well as a manual
// replacement that reuses a catalog ID. A display-name change keeps history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeKey([u8; 32]);

impl From<&catalog::Entry> for NodeKey {
    fn from(entry: &catalog::Entry) -> Self {
        Self::new(entry.id, &entry.link)
    }
}

impl NodeKey {
    pub fn new(id: catalog::Id, link: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(id.to_be_bytes());
        hash.update(catalog::identity(link).as_bytes());
        Self(hash.finalize().into())
    }

    fn path(self, dir: &Path) -> PathBuf {
        use std::fmt::Write;
        let mut name = String::with_capacity(69);
        for byte in self.0 {
            write!(name, "{byte:02x}").unwrap();
        }
        name.push_str(".json");
        dir.join(name)
    }
}

fn directory() -> Result<PathBuf> {
    Ok(crate::store::directory()?.join("traffic.v3"))
}

// The anniversary in the preceding month is the exclusive lower bound.
pub fn month_start(today: Date) -> String {
    let month = today.month().previous();
    let year = today.year() - i32::from(month == time::Month::December);
    let day = today.day().min(days_in_month(month, year));
    Date::from_calendar_date(year, month, day)
        .unwrap()
        .next_day()
        .unwrap()
        .to_string()
}

type Buckets = HashMap<String, (u64, u64)>;

fn count(map: &mut Buckets, name: &str, limit: usize, up: u64, down: u64) {
    // Reserve the empty key for unidentifiable traffic and excess cardinality.
    let key = if name.len() > 255
        || name.chars().any(char::is_control)
        || (map.len() >= limit
            && !map.contains_key(name)
            && map.len() - usize::from(map.contains_key("")) >= limit)
    {
        ""
    } else {
        name
    };
    let entry = map.entry(key.to_owned()).or_default();
    entry.0 = entry.0.saturating_add(up);
    entry.1 = entry.1.saturating_add(down);
}

fn totals(map: &Buckets) -> (u64, u64) {
    map.values().fold((0u64, 0u64), |(up, down), &(u, d)| {
        (up.saturating_add(u), down.saturating_add(d))
    })
}

// TUN totals and category deltas describe the same proxied traffic. Fill in
// unclassified bytes and shrink any excess without losing bytes to rounding.
fn reconcile(map: &mut Buckets, up: u64, down: u64) {
    let (sent, received) = totals(map);
    fn fit(n: &mut u64, seen: u64, limit: u64, carry: &mut u128) {
        if seen > limit {
            let scaled = u128::from(*n) * u128::from(limit) + *carry;
            *n = (scaled / u128::from(seen)) as u64;
            *carry = scaled % u128::from(seen);
        }
    }
    if sent > up || received > down {
        let (mut a, mut b) = (0, 0);
        map.retain(|_, (u, d)| {
            fit(u, sent, up, &mut a);
            fit(d, received, down, &mut b);
            *u != 0 || *d != 0
        });
    }
    if sent < up || received < down {
        let unknown = map.entry(String::new()).or_default();
        unknown.0 += up.saturating_sub(sent);
        unknown.1 += down.saturating_sub(received);
    }
}

impl Usage {
    pub(crate) fn record(&mut self, app: &str, site: &str, up: u64, down: u64) {
        count(&mut self.apps, app, MAX_APPS, up, down);
        count(&mut self.sites, site, MAX_SITES, up, down);
    }

    fn merge(&mut self, delta: Self) {
        for (app, (up, down)) in delta.apps {
            count(&mut self.apps, &app, MAX_APPS, up, down);
        }
        for (site, (up, down)) in delta.sites {
            count(&mut self.sites, &site, MAX_SITES, up, down);
        }
    }
}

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
        ensure!(day.usage.apps.len() <= MAX_APPS + 1 && day.usage.sites.len() <= MAX_SITES + 1);
        ensure!(totals(&day.usage.apps) == (day.up, day.down));
        ensure!(totals(&day.usage.sites) == (day.up, day.down));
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
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    {
        let mut buffer = BufWriter::with_capacity(64 * 1024, &mut file);
        serde_json::to_writer(&mut buffer, days)?;
        buffer.flush()?;
    }
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

// Inactive and removed nodes do not get a new session that could rotate
// their records. Leave corrupt files and other versions untouched.
fn prune(dir: &Path, today: Date) -> Result<()> {
    let first = month_start(today);
    for entry in fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_file())
            || path.extension().is_none_or(|ext| ext != "json")
            || !path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            continue;
        }
        let Ok(mut days) = load(&path) else {
            continue;
        };
        let keep = days.partition_point(|d| d.date >= first);
        if keep == days.len() {
            continue;
        }
        if keep == 0 {
            let _ = fs::remove_file(path);
        } else {
            days.truncate(keep);
            let _ = save(&path, &days);
        }
    }
    Ok(())
}

pub struct TrafficCounter {
    node: Option<NodeKey>,
    path: Option<PathBuf>,
    days: Vec<Day>,
    today: String,
    last: Instant,
    last_write: Option<Instant>,
    last_tun: (u64, u64),
    up: u64,
    down: u64,
    dirty: bool,
    error: bool,
}

impl TrafficCounter {
    pub fn prune_expired() {
        if let Ok(dir) = directory() {
            let _ = prune(&dir, local_now().date());
        }
    }

    pub fn new(node: Option<NodeKey>) -> Self {
        let path = node.and_then(|key| directory().ok().map(|dir| key.path(&dir)));
        Self::open(node, path)
    }

    // A selection may change while the old service counter is still flushing.
    // This UI read must never persist a stale copy, even across a date change.
    pub fn load(node: Option<NodeKey>) -> Snapshot {
        let mut counter = Self::new(node);
        counter.path = None;
        counter.snapshot(0, 0)
    }

    fn open(node: Option<NodeKey>, path: Option<PathBuf>) -> Self {
        // In case of corruption keep counting in memory without replacing the file.
        let days = path.as_deref().and_then(|p| load(p).ok());
        let error = node.is_some() && days.is_none();
        Self {
            node,
            path: path.filter(|_| !error),
            days: days.unwrap_or_default(),
            today: String::new(),
            last: Instant::now(),
            last_write: None,
            last_tun: (0, 0),
            up: 0,
            down: 0,
            dirty: false,
            error,
        }
    }

    pub fn snapshot(&mut self, up: u64, down: u64) -> Snapshot {
        self.tunnel(up, down, Usage::default(), Usage::default())
    }

    pub fn tunnel(&mut self, up: u64, down: u64, mut delta: Usage, local: Usage) -> Snapshot {
        // Only the adapter portion is cumulative. Local listeners deliver
        // independent deltas even when a TUN sample is delayed or skipped.
        let du = up.checked_sub(self.last_tun.0).unwrap_or(up);
        let dd = down.checked_sub(self.last_tun.1).unwrap_or(down);
        self.last_tun = (up, down);
        reconcile(&mut delta.apps, du, dd);
        reconcile(&mut delta.sites, du, dd);
        delta.merge(local);
        self.record(delta)
    }

    pub fn record(&mut self, delta: Usage) -> Snapshot {
        let (du, dd) = totals(&delta.apps);
        self.up = self.up.saturating_add(du);
        self.down = self.down.saturating_add(dd);
        self.sample(delta, du, dd)
    }

    fn sample(&mut self, delta: Usage, du: u64, dd: u64) -> Snapshot {
        if self.node.is_none() {
            return Snapshot::default();
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64().max(0.001);
        self.last = now;
        self.rollover(local_now().date());
        // A time zone change can put earlier samples ahead of the local day.
        // Preserve them on disk and hide them until the clock catches up.
        let mut index = self.days.partition_point(|d| d.date > self.today);
        if du != 0 || dd != 0 {
            if self.days.get(index).is_none_or(|d| d.date != self.today) {
                if self.days.len() == DAYS {
                    if index > 0 {
                        self.days.remove(0);
                        index -= 1;
                    } else {
                        self.days.pop();
                    }
                }
                self.days.insert(
                    index,
                    Day {
                        date: self.today.clone(),
                        ..Default::default()
                    },
                );
            }
            let day = &mut self.days[index];
            day.up = day.up.saturating_add(du);
            day.down = day.down.saturating_add(dd);
            Arc::make_mut(&mut day.usage).merge(delta);
            self.dirty = true;
        }
        if self.last_write.is_none_or(|t| t.elapsed() >= FLUSH_PERIOD) {
            self.flush();
        }
        Snapshot {
            node: self.node,
            up: self.up,
            down: self.down,
            tx: (du as f64 / elapsed) as u64,
            rx: (dd as f64 / elapsed) as u64,
            history: self.days[index..].to_vec(),
            history_error: self.error,
            ..Snapshot::default()
        }
    }

    fn rollover(&mut self, date: Date) {
        let today = date.to_string();
        if self.today == today {
            return;
        }
        self.today = today;
        let first = month_start(date);
        let len = self.days.len();
        self.days.retain(|d| d.date >= first);
        self.dirty |= len != self.days.len();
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

    impl TrafficCounter {
        fn at(path: Option<PathBuf>) -> Self {
            Self::open(Some(NodeKey::new(1, "node")), path)
        }
    }

    #[test]
    fn node_history_survives_renames_and_separates_feeds_and_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let key = NodeKey::new(1, "secret@one#old");
        let same = NodeKey::new(1, "secret@one#new");
        let other_feed = NodeKey::new(2, "secret@one#old");
        let replaced = NodeKey::new(1, "secret@two#new");
        assert_eq!(key, same);
        let open = |key: NodeKey| TrafficCounter::open(Some(key), Some(key.path(dir.path())));
        let mut delta = Usage::default();
        delta.record("app", "one.test", 20, 30);
        open(key).record(delta);
        let view = open(other_feed).snapshot(3, 4);
        assert_eq!(view.node, Some(other_feed));
        assert_eq!(view.history[0].up, 3);
        assert!(!view.history[0].usage.sites.contains_key("one.test"));
        assert!(open(replaced).snapshot(0, 0).history.is_empty());
        let view = open(same).snapshot(2, 4);
        assert_eq!(view.node, Some(key));
        assert_eq!((view.history[0].up, view.history[0].down), (22, 34));
        assert_eq!(view.history[0].usage.sites["one.test"], (20, 30));
        let file = key.path(dir.path());
        assert!(
            !file
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("secret")
        );
        assert!(!fs::read_to_string(file).unwrap().contains("secret"));
    }

    #[test]
    fn without_a_selection_there_is_no_history_or_session_usage() {
        let mut counter = TrafficCounter::new(None);
        let mut usage = Usage::default();
        usage.record("browser", "one.test", 3, 4);
        for sample in [counter.record(usage), counter.snapshot(5, 6)] {
            assert_eq!(sample.node, None);
            assert_eq!((sample.up, sample.down), (0, 0));
            assert!(sample.history.is_empty());
            assert!(!sample.history_error);
        }
        assert!(counter.path.is_none());
    }

    #[test]
    fn prune_removes_only_expired_history_from_other_nodes() {
        let dir = tempfile::tempdir().unwrap();
        let path = |id| NodeKey::new(id, "node").path(dir.path());
        let day = |date: &str| Day {
            date: date.into(),
            ..Day::default()
        };
        let old = day("2026-02-10");
        let fresh = day("2026-03-18");
        save(&path(1), &[fresh, old.clone()]).unwrap();
        save(&path(2), std::slice::from_ref(&old)).unwrap();
        fs::write(path(3), b"corrupt").unwrap();
        let legacy = dir.path().join("traffic.v2.json");
        save(&legacy, &[old]).unwrap();
        prune(
            dir.path(),
            Date::from_calendar_date(2026, time::Month::April, 15).unwrap(),
        )
        .unwrap();
        let kept = load(&path(1)).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].date, "2026-03-18");
        assert!(!path(2).exists());
        assert_eq!(fs::read(path(3)).unwrap(), b"corrupt");
        assert!(legacy.exists());
    }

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
    fn one_month_expires_sparse_days_even_when_idle() {
        use time::Month::*;
        let date = |year, month, day| Date::from_calendar_date(year, month, day).unwrap();
        assert_eq!(month_start(date(2026, January, 5)), "2025-12-06");
        assert_eq!(month_start(date(2024, March, 31)), "2024-03-01");
        assert_eq!(month_start(date(2024, March, 28)), "2024-02-29");
        assert_eq!(month_start(date(2026, February, 28)), "2026-01-29");
        let mut meter = TrafficCounter::at(None);
        for date in ["2026-03-30", "2026-03-01", "2026-02-28", "2025-11-01"] {
            meter.days.push(Day {
                date: date.into(),
                ..Default::default()
            });
        }
        meter.rollover(date(2026, March, 31));
        assert_eq!(meter.days.len(), 2);
        assert!(meter.dirty);
        meter.rollover(date(2026, April, 1));
        assert_eq!(meter.days.len(), 1);
    }

    #[test]
    fn clock_rollback_hides_but_keeps_future_records() {
        let mut meter = TrafficCounter::at(None);
        let tomorrow = local_now().date().next_day().unwrap().to_string();
        meter.days.push(Day {
            date: tomorrow.clone(),
            ..Default::default()
        });
        let view = meter.snapshot(10, 5);
        assert_eq!(view.history.len(), 1);
        assert_eq!(view.history[0].up, 10);
        assert_eq!(meter.days[0].date, tomorrow);
        assert_eq!(meter.days[1].down, 5);
    }

    #[test]
    fn apps_and_sites_match_daily_totals_after_restart_and_tun() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("traffic.json"));
        {
            let mut meter = TrafficCounter::at(path.clone());
            let mut delta = Usage::default();
            delta.record("browser", "one.test", 12, 15);
            delta.record("browser", "two.test", 5, 6);
            let first = meter.record(delta);
            let mut delta = Usage::default();
            delta.record("other", "two.test", 9, 0);
            let last = meter.record(delta);
            assert_eq!((last.up, last.down), (26, 21));
            assert_eq!(first.history[0].usage.sites["two.test"], (5, 6));
        }
        let mut meter = TrafficCounter::at(path);
        meter.snapshot(14, 3);
        let data = meter.snapshot(1, 1);
        assert!(!data.history_error);
        let day = &data.history[0];
        assert_eq!(day.usage.apps["browser"], (17, 21));
        assert_eq!(day.usage.sites["two.test"], (14, 6));
        assert_eq!(day.usage.sites[""], (15, 4));
        assert_eq!(totals(&day.usage.apps), (41, 25));
        assert_eq!(totals(&day.usage.sites), (day.up, day.down));
    }

    #[test]
    fn tunnel_and_local_traffic_share_the_same_daily_buckets() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("traffic.json"));
        {
            let mut meter = TrafficCounter::at(path.clone());
            let mut traffic = Usage::default();
            traffic.record("browser", "one.test", 30, 80);
            meter.record(traffic);
        }
        let mut meter = TrafficCounter::at(path.clone());
        let mut seen = Usage::default();
        seen.record("browser", "one.test", 10, 50);
        seen.record("mail", "two.test", 20, 50);
        let sample = meter.tunnel(40, 90, seen, Usage::default());
        let day = &sample.history[0];
        assert_eq!((day.up, day.down), (70, 170));
        assert_eq!(day.usage.apps["browser"], (40, 125));
        assert_eq!(day.usage.sites["two.test"], (20, 45));
        assert_eq!(day.usage.apps[""], (10, 0));
        let mut seen = Usage::default();
        seen.record("mail", "two.test", 101, 12);
        seen.record("browser", "three.test", 27, 2);
        meter.tunnel(100, 115, seen, Usage::default());
        drop(meter);
        let data = TrafficCounter::at(path).snapshot(0, 0);
        assert!(!data.history_error);
        assert_eq!(totals(&data.history[0].usage.apps), (130, 195));
        assert_eq!(totals(&data.history[0].usage.sites), (130, 195));
    }

    #[test]
    fn explicit_proxy_during_tun_is_added_once_even_after_missed_samples() {
        let mut meter = TrafficCounter::at(None);
        let mut tun = Usage::default();
        tun.record("browser", "tun.test", 10, 20);
        let mut local = Usage::default();
        local.record("mail", "socks.test", 1, 2);
        let both = meter.tunnel(10, 20, tun, local.clone());
        assert_eq!((both.up, both.down), (11, 22));
        meter.record(local);
        let last = meter.snapshot(15, 23);
        assert_eq!((last.up, last.down), (17, 27));
        assert_eq!(last.history[0].usage.sites["socks.test"], (2, 4));
        assert_eq!(last.history[0].usage.sites["tun.test"], (10, 20));
        assert_eq!(last.history[0].usage.sites[""], (5, 3));
        let idle = meter.snapshot(15, 23);
        assert_eq!((idle.tx, idle.rx), (0, 0));
    }

    #[test]
    fn bounded_buckets_keep_total_and_existing_names() {
        let mut map = Buckets::new();
        for name in ["one", "two", "one", "three", "bad\nname"] {
            count(&mut map, name, 1, 1, 2);
        }
        assert_eq!(map.len(), 2);
        assert_eq!(map["one"], (2, 4));
        assert_eq!(map[""], (3, 6));
    }
}
