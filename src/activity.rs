// What the file system is doing, counted, for a line in the log each
// second it was busy: a production logs itself, but the requests around it
// (a maker's git walking its objects, say: thousands of lookups and reads)
// otherwise keep it busy silently.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

// a second with at least this much handling, or this many requests, is busy
const BUSY_TIME: Duration = Duration::from_millis(500);
const BUSY_COUNT: u64 = 2000;

#[derive(Default)]
struct Counts {
    // by kind of request: how many, and how long they took in all
    ops: HashMap<&'static str, (u64, Duration)>,
    // by inode: how many requests were about it (true: it's the directory
    // they were in, as a lookup's parent; false: its directory is)
    at: HashMap<(u64, bool), u64>,
}

// What it's done since it was mounted, never taken: for .status, which
// tools/mstat reads twice and takes the difference of, as iostat does of
// the kernel's counters (/proc/diskstats)
#[derive(Default)]
pub struct Events {
    // bytes read from the mount's files, and written to its sources
    pub read_bytes: AtomicU64,
    pub written_bytes: AtomicU64,
    // products (and lists) asked for: there, fresh (a failure kept too), or
    // to be made; a production's end: changed, the same as it was, absent
    // (no such name), failed, or aborted (to be made again)
    pub hits: AtomicU64,
    pub made: AtomicU64,
    pub changed: AtomicU64,
    pub unchanged: AtomicU64,
    pub absent: AtomicU64,
    pub failed: AtomicU64,
    pub aborted: AtomicU64,
}

impl Events {
    pub fn add(n: &AtomicU64, by: u64) {
        n.fetch_add(by, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Both {
    // since the last take, and since it was mounted (by kind: how many, and
    // how long in all)
    now: Counts,
    all: HashMap<&'static str, (u64, Duration)>,
}

pub struct Activity {
    counts: Mutex<Both>,
    pub events: Events,
    since: Mutex<Instant>,
    // requests being handled now, and the most at once since the last take
    now: AtomicUsize,
    peak: AtomicUsize,
    // waiting for the state's lock: in all, and the longest (nanoseconds)
    wait: AtomicU64,
    wait_max: AtomicU64,
    // in the core's demand (under the lock: the lock's held at least this
    // long), nanoseconds
    core: AtomicU64,
}

pub struct Busy {
    pub secs: f64,
    pub peak: usize,
    // by kind, the most handling time first: (kind, how many, how long)
    pub ops: Vec<(&'static str, u64, Duration)>,
    pub wait: Duration,
    pub wait_max: Duration,
    pub core: Duration,
    // the inodes most requests were about, the most first
    pub at: Vec<((u64, bool), u64)>,
}

impl Busy {
    pub fn requests(&self) -> u64 {
        self.ops.iter().map(|o| o.1).sum()
    }
    pub fn handling(&self) -> Duration {
        self.ops.iter().map(|o| o.2).sum()
    }
}

impl Activity {
    pub fn new() -> Activity {
        Activity {
            counts: Mutex::default(),
            events: Events::default(),
            since: Mutex::new(Instant::now()),
            now: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            wait: AtomicU64::new(0),
            wait_max: AtomicU64::new(0),
            core: AtomicU64::new(0),
        }
    }

    // a request, as a task of its own, starts (end ends it)
    pub fn start(&self) {
        let n = self.now.fetch_add(1, Ordering::Relaxed) + 1;
        self.peak.fetch_max(n, Ordering::Relaxed);
    }

    pub fn end(&self, op: &'static str, at: Option<(u64, bool)>, took: Duration) {
        self.now.fetch_sub(1, Ordering::Relaxed);
        self.count(op, at, took);
    }

    // a request handled (start and end, or one answered on FUSE's thread)
    pub fn count(&self, op: &'static str, at: Option<(u64, bool)>, took: Duration) {
        let mut b = self.counts.lock().unwrap();
        let o = b.now.ops.entry(op).or_default();
        o.0 += 1;
        o.1 += took;
        let o = b.all.entry(op).or_default();
        o.0 += 1;
        o.1 += took;
        if let Some(a) = at {
            *b.now.at.entry(a).or_default() += 1;
        }
    }

    // what it's done since it was mounted, as .status has it: by kind of
    // request, how many and how long in all (seconds), and the events
    pub fn totals(&self) -> serde_json::Value {
        let ops: serde_json::Map<String, serde_json::Value> = self
            .counts
            .lock()
            .unwrap()
            .all
            .iter()
            .map(|(k, (n, d))| (k.to_string(), serde_json::json!([n, d.as_secs_f64()])))
            .collect();
        let e = &self.events;
        let get = |n: &AtomicU64| n.load(Ordering::Relaxed);
        serde_json::json!({
            "ops": ops,
            "read_bytes": get(&e.read_bytes), "written_bytes": get(&e.written_bytes),
            "hits": get(&e.hits), "made": get(&e.made),
            "changed": get(&e.changed), "unchanged": get(&e.unchanged), "absent": get(&e.absent),
            "failed": get(&e.failed), "aborted": get(&e.aborted),
        })
    }

    pub fn waited(&self, d: Duration) {
        let ns = d.as_nanos() as u64;
        self.wait.fetch_add(ns, Ordering::Relaxed);
        self.wait_max.fetch_max(ns, Ordering::Relaxed);
    }

    pub fn core(&self, d: Duration) {
        self.core.fetch_add(d.as_nanos() as u64, Ordering::Relaxed);
    }

    // what happened since the last take, if it was busy (and starts again)
    pub fn take(&self) -> Option<Busy> {
        let c = std::mem::take(&mut self.counts.lock().unwrap().now);
        let secs = {
            let mut s = self.since.lock().unwrap();
            let secs = s.elapsed().as_secs_f64();
            *s = Instant::now();
            secs
        };
        let peak = self
            .peak
            .swap(self.now.load(Ordering::Relaxed), Ordering::Relaxed);
        let wait = Duration::from_nanos(self.wait.swap(0, Ordering::Relaxed));
        let wait_max = Duration::from_nanos(self.wait_max.swap(0, Ordering::Relaxed));
        let core = Duration::from_nanos(self.core.swap(0, Ordering::Relaxed));
        let mut ops: Vec<_> = c.ops.into_iter().map(|(k, (n, d))| (k, n, d)).collect();
        ops.sort_by_key(|o| std::cmp::Reverse(o.2));
        let mut at: Vec<_> = c.at.into_iter().collect();
        at.sort_by_key(|a| std::cmp::Reverse(a.1));
        let b = Busy {
            secs,
            peak,
            ops,
            wait,
            wait_max,
            core,
            at,
        };
        (b.handling() >= BUSY_TIME || b.requests() >= BUSY_COUNT).then_some(b)
    }
}

// 950, 12k, 3.4M
pub fn num(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1e3),
        10_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

// 0.3ms, 45ms, 2.1s
pub fn dur(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s >= 1.0 {
        format!("{s:.1}s")
    } else if s >= 0.01 {
        format!("{:.0}ms", s * 1e3)
    } else {
        format!("{:.1}ms", s * 1e3)
    }
}
