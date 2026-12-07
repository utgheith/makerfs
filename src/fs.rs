// The shell around the core: FUSE, inodes, paths, running makers, and
// moving bytes to and from the store. Every decision (is it fresh? who
// produces it? wait? deadlock?) is the core's; this only carries them out.
//
// Paths here are relative to the mount's root, with / between names ("" is
// the root). A node is a path seen through a view: None from outside, or a
// transaction's (.tx/<id>/), whose reads are recorded in it.

use crate::activity::{self, Activity};
use crate::persist;
use crate::verified_core::{ABSENT, Core, Demand, Status, TxId, UnitId, Version};
use fuser::{
    AccessFlags, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation,
    INodeNo, LockOwner, OpenFlags, RenameFlags, ReplyAttr, ReplyCreate, ReplyData, ReplyDirectory,
    ReplyEmpty, ReplyEntry, ReplyLseek, ReplyOpen, ReplyWrite, Request, TimeOrNow, WriteFlags,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncBufReadExt;
use tokio::sync::Notify;

pub const MAKER: &str = "(maker)";
const TX_DIR: &str = ".tx";
// the clocks, at the root of the mount and of every view
const CLOCK_DIR: &str = ".clock";

// What saving the snapshot keeps between saves: each unit's line's hash,
// as last sent, so a save's batch for the writer (see filestore.rs) has
// only the units whose lines changed.
#[derive(Default)]
struct Saver {
    // the last snapshot's written (finish): no more are
    done: bool,
    // each unit's line's hash, as last sent
    lines: Vec<u64>,
    // the committer, sent what each save has; all of it, the next time, if
    // `commit_all`
    committer: Option<crate::filestore::Writer>,
    commit_all: bool,
}

fn line_hash(line: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    line.hash(&mut h);
    h.finish()
}

impl Saver {
    // as a store had it: each unit's line, as `snap` has it
    fn loaded(snap: &persist::Snapshot) -> Saver {
        Saver {
            lines: snap
                .records
                .iter()
                .map(|r| line_hash(&persist::record_line(r)))
                .collect(),
            ..Saver::default()
        }
    }

    // `snap` saved: the committer's batch of what changed, `garbage` (what
    // the products replaced were, the committer's to delete once a commit
    // no longer names them) and `swaps` (those it covers) with it
    fn write(
        &mut self,
        snap: &persist::Snapshot,
        garbage: &[String],
        swaps: &[(u64, String)],
    ) -> io::Result<()> {
        let hashes: Vec<u64> = snap
            .records
            .iter()
            .map(|r| line_hash(&persist::record_line(r)))
            .collect();
        let Some(m) = &self.committer else {
            return Err(io::Error::other("no committer"));
        };
        let all = std::mem::take(&mut self.commit_all);
        let changed = snap
            .records
            .iter()
            .enumerate()
            .filter(|&(u, _)| all || self.lines.get(u) != Some(&hashes[u]))
            .map(|(u, r)| (u, r.clone()))
            .collect();
        m.send(crate::filestore::Batch {
            changed,
            all,
            clock: snap.clock,
            seq: snap.seq,
            tree: snap.tree.clone(),
            garbage: garbage.to_vec(),
            swaps: swaps.to_vec(),
        });
        self.lines = hashes;
        Ok(())
    }
}
// a unit being loaded (see load_dirs): as the store has it, what it read, by
// key, with the versions it read, and whether it's to be loaded not made
type Loading = (persist::Record, Vec<(Key, Version)>, bool);

// the intent log of swaps (see keep_at_path)
const SWAPS: &str = "swaps";

// `a` and `b` swapped, at once (renameat2, RENAME_EXCHANGE)
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (a, b) = (c(a)?, c(b)?);
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// a unit's product's name in its directory (a list's, .list)
fn entry_of(key: &Key) -> Option<String> {
    match key {
        Key::Child(_, n) => Some(n.clone()),
        Key::List(_) | Key::Names(_) | Key::Version(_) => Some(LIST.to_string()),
        _ => None,
    }
}

const ROOT_INO: u64 = 1;
const TX_INO: u64 = 2;
// what's being made, now: a file at the mount's root, a JSON line per
// production (see Inner::status_text; tools/mtop shows it)
const STATUS: &str = ".status";
const STATUS_INO: u64 = 3;
// the kernel asks every time: what's fresh can change at any moment
const TTL: Duration = Duration::ZERO;
// Requests waiting for a production wait on its transaction's slot among
// these, and its end wakes that slot's: with one for all, every production's
// end would wake every request waiting for any (hundreds, with many makers
// running), all going for the lock at once, only to wait again.
const DONE_SLOTS: usize = 256;
// what makerfs is run with to start the makers' process (see main and
// Makers)
pub const RUN_MAKER: &str = "--run-maker";
// the makers' library (and process: see Makers), written into the store
// (PY) at every start, so it's always this makerfs's
const LIBRARY: &str = include_str!("../py/makerfs.py");
const PY: &str = "py";

type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
// where a maker's list goes, in its unit's store directory
pub(crate) const LIST: &str = ".list";
// the instances people made, in the store: `dir\tname` per line
pub(crate) const MADE: &str = "made";

// a directory's makers (makers_of) and its template (template_of)
type Shape = (Vec<String>, Option<String>);

// what a unit is
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    // a file people write, at this path
    Source(String),
    // a name in a maker directory: (the directory, the name)
    Child(String, String),
    // a maker directory's list of names
    List(String),
    // a directory's instances of its template (<NAME>/): their names
    Names(String),
    // the instances of a directory's template that people made (mkdir):
    // a source, kept in the store (MADE)
    Made(String),
    // a clock: a source that changes when it's refreshed (.clock/NAME)
    Clock(String),
    // the version of the maker in this directory (its tree path, for
    // people's; its path in the mount, for one a product has): what its
    // version() says, or, if it says none, its files' hash. What a
    // production reads of its maker (see version_of), so an edit that
    // keeps its version remakes nothing.
    Version(String),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Node {
    view: Option<TxId>,
    path: String,
}

// who writes a path
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Owner {
    People,
    // a production, as part of this unit
    Product(UnitId),
    // the file system itself (.clock/)
    System,
}

// where a path is: its bytes, who writes it, and its source unit if it's
// a file people write. Below a template's instance, `real` is in the
// template, and `vars` say which instance it is (outermost first): each
// template's variable, its value (the instance's name), and the instance's
// path.
#[derive(Clone)]
struct Loc {
    real: PathBuf,
    owner: Owner,
    source: Option<UnitId>,
    // its path in the tree, if people write it (in the template, for an
    // instance's)
    tree: Option<String>,
    vars: Vec<(String, String, String)>,
    // a template seen as itself (<NAME>/ and below): just its files, no
    // maker run and no instances
    raw: bool,
    // a listed name not made yet, seen from outside without making it
    // (see peek): what its list says it is
    pending: Option<FileType>,
}

impl Loc {
    fn new(real: PathBuf, owner: Owner, source: Option<UnitId>, tree: Option<String>) -> Loc {
        Loc {
            real,
            owner,
            source,
            tree,
            vars: Vec::new(),
            raw: false,
            pending: None,
        }
    }
}

struct Handle {
    // (shared: read reads it without the lock)
    file: Arc<fs::File>,
    source: Option<UnitId>,
    written: bool,
}

struct State {
    core: Core,
    ids: HashMap<Key, UnitId>,
    // the store's units not loaded yet (loaded when touched:
    // see load_dirs), by directory
    lazy: Option<crate::filestore::Lazy>,
    // (--retry-failed) a failure, as it's loaded, is loaded not made: made
    // again when it's next asked, and what read it then, since it has a new
    // version by then
    retry_failed: bool,
    // swaps (keep_at_path) done, by unit, till its production's committed
    // to the core; then those done, till a save hands them to the committer
    // (each swap's number and path)
    swaps: HashMap<UnitId, (u64, String)>,
    swaps_done: Vec<(u64, String)>,
    keys: Vec<Key>,
    inos: HashMap<Node, u64>,
    // by inode number (TX_INO and STATUS_INO have none), and how many times
    // the kernel's been given it (a lookup's or a create's entry), less
    // what it's forgotten: at none, it's gone (see hand and forgot). Not
    // kept for good, as each production's view (.tx/<id>/) has its own of
    // every path it reads: a run that read millions of them filled 50G.
    nodes: HashMap<u64, (Node, u64)>,
    // the next inode number: never one again, so a forgotten one isn't
    // taken for another
    next_ino: u64,
    handles: HashMap<u64, Handle>,
    next_fh: u64,
    // by unit: a source's fingerprint when its version was given
    fps: Vec<Option<persist::Fp>>,
    // by unit: its product's directory in the store (u<unit>.<seq>)
    dirs: Vec<Option<String>>,
    seq: u64,
    // product directories nothing refers to, once a snapshot's written
    garbage: Vec<String>,
    // changed since the last snapshot
    dirty: bool,
    // by directory: the instances people made of its template, sorted
    made: HashMap<String, Vec<String>>,
    // by open transaction: the units its reads recorded (see bring)
    recorded: HashMap<TxId, HashSet<UnitId>>,
    // by open transaction: the failures its reads found (each an EIO): if
    // it fails too, the first is why (its cause: see Failed)
    failed_reads: HashMap<TxId, Vec<UnitId>>,
    // what's failed since makerfs started, and isn't made since (see
    // Failed)
    failures: HashMap<UnitId, Failed>,
    // the productions aborted (see Unwell), for whoever waited for them
    aborted: HashSet<TxId>,
    // the open transactions that read through an abort: aborted too, when
    // they end, however they end, as what they made may be what it made
    // of the error
    unwell: HashSet<TxId>,
    // what's asked for, found or made (see status_text)
    tally: Tally,
}

// A failure: why, as its maker said, and the failure it read, if it read
// one (its cause). A failure is mostly another's: what reads a failed
// product gets an EIO, and fails of it in turn, and so on up, to what
// someone asked for. Followed from cause to cause, what failed first (its
// root: see State::root) is what to see to; its EIO's are only the way it
// came up.
struct Failed {
    why: String,
    cause: Option<UnitId>,
}

// how many of the failures failed first .status shows (most failures
// caused first)
const FIRST_SHOWN: usize = 10;

impl State {
    // what `u`'s failure came of, first: its cause's, and so on, to one
    // that read no failure, or one that failed before makerfs started (its
    // why not known here: kept from then)
    fn root(&self, u: UnitId) -> UnitId {
        let mut at = u;
        let mut seen = HashSet::new();
        while seen.insert(at)
            && let Some(c) = self.failures.get(&at).and_then(|f| f.cause)
        {
            at = c;
        }
        at
    }

    // the failures that failed first, each with how many failures came of
    // it (itself too): most first, then by name
    fn first_failures(&self) -> Vec<(UnitId, usize)> {
        let mut n: HashMap<UnitId, usize> = HashMap::new();
        for &u in self.failures.keys() {
            *n.entry(self.root(u)).or_default() += 1;
        }
        let mut v: Vec<(UnitId, usize)> = n.into_iter().collect();
        v.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| shown(&self.keys[a.0]).cmp(&shown(&self.keys[b.0])))
        });
        v
    }
}

pub struct Inner {
    tree: PathBuf,
    store: PathBuf,
    mount: PathBuf,
    st: Mutex<State>,
    // a production finished (by its transaction: see DONE_SLOTS)
    done: Vec<Notify>,
    // one snapshot at a time; true once the last is written (see finish)
    saving: Mutex<Saver>,
    // the intent log of the products' swaps (see keep_at_path), and the
    // last swap's number
    swap_log: Mutex<(Option<fs::File>, u64)>,
    // one change to MADE at a time, in the order they reach the state
    made_log: Mutex<()>,
    // what it's doing, for the log (see report)
    activity: Activity,
    // what runs the requests (see bg)
    rt: OnceLock<tokio::runtime::Handle>,
    // itself (for the tasks the makers' process starts)
    me: Weak<Inner>,
    // the makers' process, once started (see makers)
    makers: Mutex<Option<Arc<Makers>>>,
    // what's being made, and who waits on it (see status_text)
    status: Mutex<Watch>,
    // where paths are (see Paths), as of which stamp
    paths: RwLock<Paths>,
    stamp: AtomicU64,
    // when something was last asked for (see asked): milliseconds since
    // it started
    started: Instant,
    last_ask: AtomicU64,
    // makerfs is stopping: the makers' process ending is no maker's doing
    stopping: AtomicBool,
    // makerfs is to stop once what's being made is made (tools/mstop): no
    // new requests from outside, only the makers' own (see refused)
    draining: AtomicBool,
    // the most memory the makers' process, and all it runs, may use
    // together, in bytes, if that's capped (see makers)
    memory: OnceLock<u64>,
    // the makers' Python (main.rs's makers_python): python3, on the PATH,
    // unless it's set
    python: OnceLock<PathBuf>,
    // what tells the kernel what's changed, once mounted (see view_ended)
    notifier: OnceLock<fuser::Notifier>,
    next_job: AtomicU64,
    // by directory: what computed found (see it)
    shapes: RwLock<HashMap<PathBuf, Shape>>,
}

pub struct MakerFs(Arc<Inner>);

// What's being made, for whoever asks (.status): only for people to watch,
// none of it a decision's.
#[derive(Default)]
struct Watch {
    // by transaction: each production running
    making: HashMap<TxId, Making>,
    // requests waiting on a production: by who waits (a transaction, or
    // nobody's: outside), and on which, how many
    waits: HashMap<(Option<TxId>, TxId), usize>,
    // productions made since makerfs started whose makers said what they
    // think of what they made (req.happy, req.sad): how many each, and the
    // latest sad ones, what they made and why
    happy: usize,
    sad: usize,
    sad_latest: std::collections::VecDeque<(String, String)>,
}

// how many of the latest sad productions .status shows
const SAD_SHOWN: usize = 5;

// How much of what's asked for is there already, for whoever watches: each
// product (or list of names) counts once in a burst of work, however many
// lookups ask for it (a burst ends once nothing's asked for or being made
// for BURST_GAP). What a product found fresh read isn't asked for, so isn't
// counted.
struct Tally {
    // in this burst: found fresh, and made; and before it
    hits: usize,
    made: usize,
    before_hits: usize,
    before_made: usize,
    // counted in this burst
    seen: HashSet<UnitId>,
    producing: usize,
}

const BURST_GAP: Duration = Duration::from_secs(5);

impl Tally {
    fn new() -> Tally {
        Tally {
            hits: 0,
            made: 0,
            before_hits: 0,
            before_made: 0,
            seen: HashSet::new(),
            producing: 0,
        }
    }

    // product `u` was asked for, and is there (a failure kept is too): a
    // hit, unless it's counted already
    fn found(&mut self, u: UnitId) {
        if self.seen.insert(u) {
            self.hits += 1;
        }
    }

    fn making(&mut self, u: UnitId) {
        self.seen.insert(u);
        self.made += 1;
        self.producing += 1;
    }

    // a burst starts
    fn next(&mut self) {
        self.before_hits += std::mem::take(&mut self.hits);
        self.before_made += std::mem::take(&mut self.made);
        self.seen.clear();
    }
}

// Where paths are, from outside: what resolve found, kept, so that asking
// again is one lookup here (the kernel asks about every name on a path,
// each time, and each was found from the root, asking every directory above
// it what it is, lists and all, and the state's lock at every step).
//
// What's kept is every path found while `stamp` was what it is now: it
// moves on at whatever could change an answer, which is
// - a source changing (bump: an edit, a clock's refresh, a mkdir), the only
//   thing that makes a product found fresh stale (see Core::epoch), and so
//   the only thing that can give what's on a path another place in the
//   store: a production finishing only adds paths;
// - people changing which files there are (forget_shapes);
// - a burst of requests starting (see Tally: each asks, and counts, what's
//   on its paths anew).
// Only what's there is kept: not a failure, a name that's absent, or a
// product seen without making it (peek). And nothing a transaction asks:
// those reads are recorded.
#[derive(Default)]
struct Paths {
    stamp: u64,
    at: HashMap<String, Loc>,
}

// (a bound on what it holds: past it, it starts again)
const PATHS_MAX: usize = 50_000;

struct Making {
    what: String,
    since: Instant,
    // the last line its maker said
    said: String,
    // what it's doing, as its maker describes it (empty: it hasn't)
    about: String,
    // what its maker thinks of what it makes, if it said: happy, or sad and
    // why (the last it said)
    mood: Option<(bool, String)>,
    // its requests waiting on productions, the programs its maker runs, and
    // what its maker waits its turn for (the last two, as it says)
    waits: usize,
    programs: u64,
    turns: u64,
    // how long it's been working, not blocked: before now, and since when
    worked: Duration,
    working: Option<Instant>,
}

impl Making {
    // what it makes, as whoever watches is shown it: as its maker describes
    // it, or its path
    fn shown(&self) -> String {
        if self.about.is_empty() {
            self.what.clone()
        } else {
            self.about.clone()
        }
    }

    fn new(what: String, since: Instant) -> Making {
        Making {
            what,
            since,
            said: String::new(),
            about: String::new(),
            mood: None,
            waits: 0,
            programs: 0,
            turns: 0,
            worked: Duration::ZERO,
            working: Some(since),
        }
    }

    // blocked: waiting on a production, or for a turn (and nothing it runs
    // goes on meanwhile). Called when any of those changes
    fn changed(&mut self) {
        let blocked = self.waits > 0 || (self.turns > 0 && self.programs == 0);
        match self.working {
            Some(since) if blocked => {
                self.worked += since.elapsed();
                self.working = None;
            }
            None if !blocked => self.working = Some(Instant::now()),
            _ => {}
        }
    }

    fn worked(&self) -> Duration {
        self.worked + self.working.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

impl Watch {
    // a request of `by`'s starts waiting on `on`, or stops
    fn wait(&mut self, by: Option<TxId>, on: TxId) {
        *self.waits.entry((by, on)).or_default() += 1;
        if let Some(m) = by.and_then(|b| self.making.get_mut(&b)) {
            m.waits += 1;
            m.changed();
        }
    }

    fn waited(&mut self, by: Option<TxId>, on: TxId) {
        if let Some(n) = self.waits.get_mut(&(by, on)) {
            *n -= 1;
            if *n == 0 {
                self.waits.remove(&(by, on));
            }
        }
        if let Some(m) = by.and_then(|b| self.making.get_mut(&b)) {
            m.waits = m.waits.saturating_sub(1);
            m.changed();
        }
    }
}

// what runs what follows it with at most `bytes` of memory, it and all it
// runs together (a systemd scope; see Inner::makers)
pub fn memory_scope(bytes: u64) -> Vec<String> {
    ["systemd-run", "--user", "--scope", "--quiet", "--collect"]
        .into_iter()
        .map(String::from)
        .chain(
            [
                "-p",
                &format!("MemoryMax={bytes}"),
                "-p",
                "MemorySwapMax=0",
                "-p",
                "OOMPolicy=continue",
                "--",
            ]
            .map(String::from),
        )
        .collect()
}

// how many times the makers' process may end, making something, before
// it's given up on for now (see produce)
const ASKED_MAX: usize = 3;

// a wait, counted while it lasts (see wait_for)
struct Waiting<'a> {
    status: &'a Mutex<Watch>,
    key: (Option<TxId>, TxId),
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.status.lock().unwrap().waited(self.key.0, self.key.1);
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

// Removes `p` and everything below it, even directories a maker made
// read-only (the store's to manage, whatever the maker set).
// Kills what this store's makers left running, and how many: every
// process of this user's whose environment names an output under the
// store's tmp/ (a maker's MAKERFS_OUT, which what it runs inherits; one
// that clears its environment, or that something else starts, such as a
// docker container, isn't found). At the end, what's still running; at a
// start, what a crash left.
pub fn kill_makers(store: &Path) -> usize {
    let mark = format!("MAKERFS_OUT={}/", store.join("tmp").display());
    let me = std::process::id();
    let Ok(procs) = fs::read_dir("/proc") else {
        return 0;
    };
    let mut killed = 0;
    for p in procs.flatten() {
        let Some(pid) = p
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        if pid as u32 == me {
            continue;
        }
        // (another user's isn't readable)
        let Ok(env) = fs::read(p.path().join("environ")) else {
            continue;
        };
        if env
            .split(|&b| b == 0)
            .any(|v| v.starts_with(mark.as_bytes()))
            && unsafe { libc::kill(pid, libc::SIGKILL) } == 0
        {
            killed += 1;
        }
    }
    killed
}

// The store's trash: what's to be deleted, set aside (a rename: its name's
// free at once) and deleted by a thread of its own (empty_trash) while
// makerfs serves. Deleted before it mounted, a run's old products took
// minutes, with nothing said meanwhile.
pub const TRASH: &str = "trash";

// `p`, in the store, set aside to be deleted; deleted now if it can't be
pub fn set_aside(store: &Path, p: &Path) -> io::Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    let trash = store.join(TRASH);
    fs::create_dir_all(&trash)?;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = p
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    match fs::rename(
        p,
        trash.join(format!(
            "{name}.{since}.{}",
            N.fetch_add(1, Ordering::Relaxed)
        )),
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => remove_tree(p),
    }
}

// the trash emptied, by a thread of its own (what's set aside before it's
// done waits for the next start)
//
// One at a time: called while one's deleting (as the cache sets products
// aside, each second: see Cache), it leaves what's come since to the next.
// A production's log: what its maker said (req.say), and why it failed, if
// it did. At its path, as the mount has it, under production_logs/: NAME.log
// for a product NAME, (list).log and (instances).log for a directory's
// listing and its template's instances. A directory whose name ends in .log
// (or ~) is NAME~ there, so a log never has a directory's name. Written only
// once something's said: a production that says nothing and succeeds keeps
// no log. Its first line says whose it is, and when it started; each line
// after it, when it was said (local time, to the millisecond).
pub(crate) const LOGS: &str = "production_logs";

pub(crate) fn log_of(key: &Key) -> Option<String> {
    let (d, file) = match key {
        Key::Child(d, n) => (d, format!("{n}.log")),
        Key::List(d) => (d, "(list).log".to_string()),
        Key::Names(d) => (d, "(instances).log".to_string()),
        Key::Version(d) => (d, "(version).log".to_string()),
        _ => return None,
    };
    let mut p = LOGS.to_string();
    for c in d.split('/').filter(|c| !c.is_empty()) {
        p.push('/');
        p.push_str(c);
        if c.ends_with(".log") || c.ends_with('~') {
            p.push('~');
        }
    }
    p.push('/');
    p.push_str(&file);
    Some(p)
}

// the local time now, to the millisecond: HH:MM:SS.mmm, and with `date`,
// YYYY-MM-DD before it
fn stamp(date: bool) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let t = now.as_secs() as libc::time_t;
    // SAFETY: localtime_r only writes the tm it's given
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    let time = format!(
        "{:02}:{:02}:{:02}.{:03}",
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        now.subsec_millis()
    );
    if date {
        format!(
            "{:04}-{:02}-{:02} {time}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday
        )
    } else {
        time
    }
}

// a log's line, without its time (one from before logs had them, as it is)
fn unstamped(l: &str) -> &str {
    let b = l.as_bytes();
    if b.len() >= 13 && b[2] == b':' && b[5] == b':' && b[8] == b'.' && b[12] == b' ' {
        &l[13..]
    } else {
        l
    }
}

// a maker's files' hash: each file's path below `maker` and its bytes (a
// link's, where it points: not what's there, which may be anywhere), but
// for what's ignored (a maker's version, when it says none)
fn files_hash(maker: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    // (each: its path, and its bytes' hash, or, a link's, where it points)
    let mut files: Vec<(String, u64, Option<PathBuf>)> = Vec::new();
    let mut todo = vec![(String::new(), maker.to_path_buf())];
    while let Some((rel, real)) = todo.pop() {
        let Ok(entries) = fs::read_dir(&real) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if ignored(&name) {
                continue;
            }
            let (r, p) = (join(&rel, &name), e.path());
            match e.file_type() {
                Ok(t) if t.is_symlink() => files.push((r, 0, fs::read_link(&p).ok())),
                Ok(t) if t.is_dir() => todo.push((r, p)),
                _ => files.push((r, persist::hash_file(&p).unwrap_or(0), None)),
            }
        }
    }
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    files.hash(&mut h);
    h.finish()
}

// what a production's log says, read back (empty, if there's none)
fn log_text(store: &Path, key: &Key) -> String {
    log_of(key)
        .and_then(|l| fs::read_to_string(store.join(l)).ok())
        .unwrap_or_default()
}

// a production's log, being written: made with its first line once
// something's said
pub(crate) struct Log {
    path: PathBuf,
    head: String,
    file: Option<fs::File>,
}

impl Log {
    fn new(store: &Path, key: &Key) -> Log {
        let path = store.join(log_of(key).unwrap_or_else(|| format!("{LOGS}/(other).log")));
        // (the last production's, gone: this one's is what's said now)
        let _ = fs::remove_file(&path);
        Log {
            path,
            head: format!("{} making {}", stamp(true), shown(key)),
            file: None,
        }
    }

    fn line(&mut self, l: &str) -> io::Result<()> {
        if self.file.is_none() {
            if let Some(up) = self.path.parent() {
                fs::create_dir_all(up)?;
            }
            let mut f = fs::File::create(&self.path)?;
            io::Write::write_all(&mut f, format!("{}\n", self.head).as_bytes())?;
            self.file = Some(f);
        }
        io::Write::write_all(
            self.file.as_mut().unwrap(),
            format!("{} {l}\n", stamp(false)).as_bytes(),
        )
    }
}

pub fn empty_trash(store: &Path) {
    static DELETING: AtomicBool = AtomicBool::new(false);
    if DELETING.swap(true, Ordering::SeqCst) {
        return;
    }
    let trash = store.join(TRASH);
    let all: Vec<PathBuf> = fs::read_dir(&trash)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    if all.is_empty() {
        DELETING.store(false, Ordering::SeqCst);
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("makerfs-trash".into())
        .spawn(move || {
            let start = Instant::now();
            let n = all.len();
            for p in all {
                if let Err(e) = remove_tree(&p) {
                    say!("makerfs: deleting {}: {e}", p.display());
                }
            }
            say!(
                "makerfs: deleted what was set aside: {n} old products and scratch spaces ({:.1}s)",
                start.elapsed().as_secs_f64()
            );
            DELETING.store(false, Ordering::SeqCst);
        });
    if spawned.is_err() {
        DELETING.store(false, Ordering::SeqCst);
    }
}

pub fn remove_tree(p: &Path) -> io::Result<()> {
    let m = match fs::symlink_metadata(p) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !m.is_dir() {
        return fs::remove_file(p);
    }
    if fs::remove_dir_all(p).is_ok() {
        return Ok(());
    }
    let mut todo = vec![p.to_path_buf()];
    while let Some(d) = todo.pop() {
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700))?;
        for e in fs::read_dir(&d)?.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(e.path());
            }
        }
    }
    fs::remove_dir_all(p)
}

// the variable a template's name gives its instances, if it's a template's
// name: <NAME> or <NAME:PATTERN>, NAME a lowercase identifier (so never
// PATH, HOME, ...) and PATTERN one `pattern` takes
pub fn template_var(name: &str) -> Option<&str> {
    template_parts(name).map(|(v, _)| v)
}

// a template's name, split: its variable and its pattern, if it has one
fn template_parts(name: &str) -> Option<(&str, Option<Vec<Piece>>)> {
    let inner = name.strip_prefix('<')?.strip_suffix('>')?;
    let (v, p) = match inner.split_once(':') {
        Some((v, p)) => (v, Some(pattern(p)?)),
        None => (inner, None),
    };
    let mut b = v.bytes();
    let first = b.next()?;
    (first.is_ascii_lowercase()
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'))
    .then_some((v, p))
}

// whether `name` may be an instance of template `t`: any name, if its name
// has no pattern
fn fits_template(t: &str, name: &str) -> bool {
    match template_parts(t) {
        Some((_, Some(p))) => fits(&p, &name.chars().collect::<Vec<_>>()),
        _ => true,
    }
}

// A template's pattern, as in a COBOL PIC: each character stands for one
// of a name's. 9 a decimal digit, 7 an octal one, f a lowercase hex digit,
// F an uppercase one, c a lowercase letter, C an uppercase one (all ASCII);
// \x the character x itself, and any other character itself. * after one
// repeats it 0 or more times, + 1 or more. It matches the whole name, the
// same in any language: no regex dialect to agree on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    Digit,
    Octal,
    Hex,
    HexUpper,
    Lower,
    Upper,
    Is(char),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    class: Class,
    // how many times: at least `min` (0 or 1), and any more if `more`
    min: usize,
    more: bool,
}

impl Class {
    fn has(self, c: char) -> bool {
        match self {
            Class::Digit => c.is_ascii_digit(),
            Class::Octal => ('0'..='7').contains(&c),
            Class::Hex => c.is_ascii_digit() || ('a'..='f').contains(&c),
            Class::HexUpper => c.is_ascii_digit() || ('A'..='F').contains(&c),
            Class::Lower => c.is_ascii_lowercase(),
            Class::Upper => c.is_ascii_uppercase(),
            Class::Is(x) => c == x,
        }
    }
}

// the pieces of pattern `p`, if it is one: not empty, no * or + with
// nothing before it or after another, no \ at its end
fn pattern(p: &str) -> Option<Vec<Piece>> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut repeated = true; // (nothing yet to repeat)
    let mut cs = p.chars();
    while let Some(c) = cs.next() {
        let class = match c {
            '*' | '+' => {
                if repeated {
                    return None;
                }
                let last = pieces.last_mut()?;
                last.min = usize::from(c == '+');
                last.more = true;
                repeated = true;
                continue;
            }
            '\\' => Class::Is(cs.next()?),
            '9' => Class::Digit,
            '7' => Class::Octal,
            'f' => Class::Hex,
            'F' => Class::HexUpper,
            'c' => Class::Lower,
            'C' => Class::Upper,
            x => Class::Is(x),
        };
        pieces.push(Piece {
            class,
            min: 1,
            more: false,
        });
        repeated = false;
    }
    (!pieces.is_empty()).then_some(pieces)
}

// A directory's makers: (maker), and (maker:PATTERN), each the maker of
// the names its pattern fits; (maker), of the names none fits. Two
// patterns that could fit one name are an error (makers_of): which maker
// makes a name never depends on an order.

// `name`'s pattern, if it's a maker's: (maker), None; (maker:PATTERN),
// Some
fn maker_pattern(name: &str) -> Option<Option<Vec<Piece>>> {
    if name == MAKER {
        return Some(None);
    }
    let p = name.strip_prefix("(maker:")?.strip_suffix(')')?;
    Some(Some(pattern(p)?))
}

// whether `name` is a maker's: (maker) or (maker:PATTERN)
pub fn is_maker(name: &str) -> bool {
    maker_pattern(name).is_some()
}

// the units' name for maker `m` of directory `dir` (its list's, its
// version's): `dir` itself, for (maker), as it always was; DIR/(maker:P)
pub(crate) fn maker_key(dir: &str, m: &str) -> String {
    if m == MAKER {
        dir.to_string()
    } else {
        join(dir, m)
    }
}

// maker_key, undone: the directory, and the maker
fn split_maker_key(key: &str) -> (String, String) {
    let (d, m) = key.rsplit_once('/').unwrap_or(("", key));
    if m != MAKER && is_maker(m) {
        (d.to_string(), m.to_string())
    } else {
        (key.to_string(), MAKER.to_string())
    }
}

// what a source named so is: the set of makers in its directory (see
// persist's stat_fp), read by what depends on which maker makes a name
pub(crate) const MAKERS: &str = "(makers)";

// The makers in directory `real`, the patterned ones first (by name), and
// (maker) last. Err if two patterns could fit one name, its template's
// among them (a template or a (maker) with no pattern takes what no
// pattern does: those two may share a directory, as always).
pub(crate) fn makers_of(real: &Path) -> Result<Vec<String>, Errno> {
    let Ok(entries) = fs::read_dir(real) else {
        return Ok(Vec::new());
    };
    let mut makers: Vec<String> = Vec::new();
    let mut template: Option<String> = None;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !e.path().is_dir() {
            continue;
        }
        if is_maker(&name) {
            makers.push(name);
        } else if name.starts_with("(maker:") {
            say!(
                "makerfs: {}/{name}: not a maker: its pattern isn't one (see DESIGN, The tree)",
                real.display()
            );
        } else if template_var(&name).is_some() {
            template = Some(name);
        }
    }
    makers.sort_by_key(|m| (m == MAKER, m.clone()));
    let mut patterned: Vec<(&str, Vec<Piece>)> = makers
        .iter()
        .filter_map(|m| Some((m.as_str(), maker_pattern(m)??)))
        .collect();
    if let Some(t) = &template
        && let Some((_, Some(p))) = template_parts(t)
    {
        patterned.push((t, p));
    }
    for (i, (a, pa)) in patterned.iter().enumerate() {
        for (b, pb) in &patterned[i + 1..] {
            if overlap(pa, pb) {
                say!(
                    "makerfs: {}: {a} and {b} could both take a name: one may (see DESIGN, The tree)",
                    real.display()
                );
                return Err(Errno::EIO);
            }
        }
    }
    Ok(makers)
}

// which of `makers` (as makers_of gives them) makes `name`: the one whose
// pattern fits it, or else (maker), if there's one
pub(crate) fn maker_for<'a>(makers: &'a [String], name: &str) -> Option<&'a str> {
    let chars: Vec<char> = name.chars().collect();
    makers
        .iter()
        .find(|m| match maker_pattern(m) {
            Some(Some(p)) => fits(&p, &chars),
            Some(None) => true,
            None => false,
        })
        .map(|m| m.as_str())
}

// whether some name fits both `a` and `b`: the two walked side by side,
// each piece a step (its character taken) and, if it may be left out or
// repeated, a step back to itself or past it
fn overlap(a: &[Piece], b: &[Piece]) -> bool {
    // (each as steps: X+ is X then X*)
    let steps = |p: &[Piece]| -> Vec<(Class, bool)> {
        let mut s = Vec::new();
        for x in p {
            if x.min == 1 {
                s.push((x.class, false));
            }
            if x.more {
                s.push((x.class, true));
            }
        }
        s
    };
    let (a, b) = (steps(a), steps(b));
    // (past every X* from i)
    let skip = |s: &[(Class, bool)], i: usize| -> Vec<usize> {
        let mut out = vec![i];
        let mut j = i;
        while j < s.len() && s[j].1 {
            j += 1;
            out.push(j);
        }
        out
    };
    let mut seen = HashSet::new();
    let mut todo = vec![(0usize, 0usize)];
    while let Some((i, j)) = todo.pop() {
        for i in skip(&a, i) {
            for j in skip(&b, j) {
                if !seen.insert((i, j)) {
                    continue;
                }
                if i == a.len() && j == b.len() {
                    return true;
                }
                if i < a.len() && j < b.len() && a[i].0.meets(b[j].0) {
                    let ni = if a[i].1 { i } else { i + 1 };
                    let nj = if b[j].1 { j } else { j + 1 };
                    todo.push((ni, nj));
                }
            }
        }
    }
    false
}

impl Class {
    // whether some character is in both
    fn meets(self, other: Class) -> bool {
        match (self, other) {
            (Class::Is(x), o) | (o, Class::Is(x)) => o.has(x),
            // (each class: ASCII, so its characters are few)
            _ => (0u8..128).any(|c| self.has(c as char) && other.has(c as char)),
        }
    }
}

// whether all of `name` fits all of pattern `p`
fn fits(p: &[Piece], name: &[char]) -> bool {
    let Some((first, rest)) = p.split_first() else {
        return name.is_empty();
    };
    // (as many as it takes, longest first: a name is short, a pattern too)
    let n = name.iter().take_while(|&&c| first.class.has(c)).count();
    let most = if first.more { n } else { n.min(1) };
    (first.min..=most).rev().any(|k| fits(rest, &name[k..]))
}

// the template in directory `real`, if it has one (two is an error)
pub(crate) fn template_of(real: &Path) -> Result<Option<String>, Errno> {
    let Ok(entries) = fs::read_dir(real) else {
        return Ok(None);
    };
    let mut found: Option<String> = None;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('<')
            && name.ends_with('>')
            && name.contains(':')
            && template_var(&name).is_none()
            && e.path().is_dir()
        {
            say!(
                "makerfs: {}/{name}: not a template: its pattern isn't one (see DESIGN, The tree)",
                real.display()
            );
        }
        if template_var(&name).is_some() && e.path().is_dir() {
            if let Some(other) = &found {
                say!(
                    "makerfs: {} has two templates, {other} and {name}",
                    real.display()
                );
                return Err(Errno::EIO);
            }
            found = Some(name);
        }
    }
    Ok(found)
}

// whether people make instances of template `t` in directory `real`, with
// mkdir: its maker has a file named mkdir
fn takes_mkdir(real: &Path, t: &str) -> bool {
    real.join(t).join(MAKER).join("mkdir").exists()
}

// a line of a list: the name, and what it is (NAME/ a directory, NAME@ a
// symbolic link, else a file)
fn listed_name(line: &str) -> (FileType, String) {
    if let Some(d) = line.strip_suffix('/') {
        (FileType::Directory, d.to_string())
    } else if let Some(l) = line.strip_suffix('@') {
        (FileType::Symlink, l.to_string())
    } else {
        (FileType::RegularFile, line.to_string())
    }
}

// a name a maker or a template may give: not a path, nor (maker), nor a
// template's
fn given_name(n: &str) -> bool {
    !n.is_empty()
        && n != "."
        && n != ".."
        && !n.contains('/')
        && !is_maker(n)
        && n != MAKERS
        && template_var(n).is_none()
}

// the instances people made, as saved in `path`
// The instances people made (MADE): a line per mkdir, DIR<tab>NAME, and
// per rmdir, -<tab>DIR<tab>NAME, in order (appended as they happen: see
// change_made), compacted to the instances alone when the file system
// starts.
pub(crate) fn read_made(path: &Path) -> HashMap<String, Vec<String>> {
    let mut made: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
    let text = fs::read_to_string(path).unwrap_or_default();
    // (a line a crash cut short, never synced, isn't one)
    let whole = &text[..text.rfind('\n').map_or(0, |i| i + 1)];
    for line in whole.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[..] {
            [d, n] => {
                made.entry(persist::unesc(d))
                    .or_default()
                    .insert(persist::unesc(n));
            }
            ["-", d, n] => {
                made.entry(persist::unesc(d))
                    .or_default()
                    .remove(&persist::unesc(n));
            }
            _ => {}
        }
    }
    made.into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(d, v)| (d, v.into_iter().collect()))
        .collect()
}

fn made_text(made: &HashMap<String, Vec<String>>) -> String {
    let mut text = String::new();
    let mut dirs: Vec<_> = made.iter().collect();
    dirs.sort();
    for (d, names) in dirs {
        for n in names {
            text.push_str(&format!("{}\t{}\n", persist::esc(d), persist::esc(n)));
        }
    }
    text
}

// a unit, as a path, for people to read
fn shown(key: &Key) -> String {
    match key {
        Key::Child(d, n) => join(d, n),
        Key::List(d) => format!("{}/ (its list)", d),
        Key::Names(d) => format!("{}/ (its template's instances)", d),
        Key::Source(p) | Key::Made(p) => p.clone(),
        Key::Clock(n) => format!(".clock/{n}"),
        Key::Version(d) => {
            let (d, m) = split_maker_key(d);
            format!("{} (its maker's version)", join(&d, &m))
        }
    }
}

// a clock's name, if it's one: a single name, not . or ..
fn clock_name(n: &str) -> Option<&str> {
    (!n.is_empty() && n != "." && n != ".." && !n.contains('/')).then_some(n)
}

fn errno(e: io::Error) -> Errno {
    Errno::from(e)
}

// What a read gets, inside makerfs, when what it needs was aborted (see
// Failure): kept apart from a failure's EIO on the way up, so that what
// read through it is aborted too, and an EIO, as any failure, outside
// (see outward).
const ABORTED: Errno = Errno::EAGAIN;

fn outward(e: Errno) -> Errno {
    if e == ABORTED { Errno::EIO } else { e }
}

// a maker's own files that don't count as what it depends on
fn ignored(name: &str) -> bool {
    name == ".gdb_history"
        || name == "__pycache__"
        || name == "4913"
        || name.starts_with("core")
        || name.starts_with("README")
        || name.starts_with(".#")
        || name.ends_with(".swp")
        || name.ends_with(".swo")
        || name.ends_with('~')
}

// whether two trees (files, directories, links) are the same, an absent
// one included
// Whether files `a` and `b`, both `len` long, have the same bytes: a
// piece at a time (read whole, a test's 5G sparse file, in the run of each
// that read it, and the run before's, filled the machine), skipping the
// holes both have, where they're both zeros (that file is all hole).
fn same_file(a: &Path, b: &Path, len: u64) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let (fa, fb) = (fs::File::open(a)?, fs::File::open(b)?);
    // (where data next is in `f`, at or after `at`: the end, if none; or
    // `at`, if it can't be told, as data)
    let seek = |f: &fs::File, at: u64, whence: libc::c_int| -> u64 {
        let r = unsafe { libc::lseek(f.as_raw_fd(), at as libc::off_t, whence) };
        if r < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::ENXIO) {
                len
            } else {
                at
            }
        } else {
            (r as u64).min(len)
        }
    };
    const PIECE: usize = 1 << 20;
    let (mut xa, mut xb) = (vec![0u8; PIECE], vec![0u8; PIECE]);
    let mut at = 0u64;
    while at < len {
        // (a hole in both, from `at`: the same)
        let (da, db) = (
            seek(&fa, at, libc::SEEK_DATA),
            seek(&fb, at, libc::SEEK_DATA),
        );
        at = da.min(db);
        if at >= len {
            break;
        }
        // (then up to where both have a hole again: compared)
        let end = seek(&fa, at, libc::SEEK_HOLE)
            .max(seek(&fb, at, libc::SEEK_HOLE))
            .max(at + 1)
            .min(len);
        while at < end {
            let n = PIECE.min((end - at) as usize);
            fa.read_exact_at(&mut xa[..n], at)?;
            fb.read_exact_at(&mut xb[..n], at)?;
            if xa[..n] != xb[..n] {
                return Ok(false);
            }
            at += n as u64;
        }
    }
    Ok(true)
}

fn same_tree(a: &Path, b: &Path) -> bool {
    let (ma, mb) = match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Err(_), Err(_)) => return true,
        (Ok(x), Ok(y)) => (x, y),
        _ => return false,
    };
    if ma.file_type() != mb.file_type() {
        return false;
    }
    if ma.is_symlink() {
        return fs::read_link(a).ok() == fs::read_link(b).ok();
    }
    if ma.is_file() {
        return (ma.mode() & 0o111) == (mb.mode() & 0o111)
            && ma.len() == mb.len()
            && same_file(a, b, ma.len()).unwrap_or(false);
    }
    let names = |d: &Path| -> Option<Vec<std::ffi::OsString>> {
        let mut v: Vec<_> = fs::read_dir(d)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        v.sort();
        Some(v)
    };
    match (names(a), names(b)) {
        (Some(x), Some(y)) if x == y => x.iter().all(|n| same_tree(&a.join(n), &b.join(n))),
        _ => false,
    }
}

// The makers' process: every maker, in Python (py/makerfs.py), one process
// answering every request, many at once (each a task on its event loop).
// JSON lines both ways: makerfs asks it to list or produce (a job), and it
// says what a job says as it goes (a log line) and how it ended; it asks
// makerfs where a name is, or what's in a directory (a call), as read by
// the job's transaction, and makerfs answers when it's made.
struct Makers {
    lines: tokio::sync::mpsc::UnboundedSender<String>,
    jobs: Mutex<HashMap<u64, Job>>,
    dead: AtomicBool,
}

// a job: whose transaction, where what it says goes, and who waits for its
// end (the names, for a list)
struct Job {
    t: TxId,
    err: Arc<Mutex<Log>>,
    done: tokio::sync::oneshot::Sender<Result<Vec<String>, Failure>>,
}

// Why a production failed, and whether it's the machine's doing (the
// store's disk is full, too many files are open, ...) rather than the
// maker's, or of what it read: then it's aborted, not failed, so it's
// tried again at the next read (see Core::abort), rather than kept as a
// failure until something it read changes.
#[derive(Debug)]
struct Failure {
    why: String,
    unwell: bool,
}

impl Failure {
    fn maker(why: impl Into<String>) -> Failure {
        Failure {
            why: why.into(),
            unwell: false,
        }
    }

    fn machine(why: impl ToString) -> Failure {
        Failure {
            why: why.to_string(),
            unwell: true,
        }
    }
}

impl Makers {
    fn send(&self, v: Value) -> bool {
        self.lines.send(v.to_string()).is_ok()
    }

    // it's gone, and won't answer the jobs it had: each one's `done` is
    // dropped, which says so (see ask)
    fn die(&self) {
        self.dead.store(true, Ordering::SeqCst);
        self.jobs.lock().unwrap().clear();
    }

    // a line from it
    fn heard(&self, inner: &Arc<Inner>, me: &Arc<Makers>, line: &str) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            say!("makerfs: the makers' process said: {line}");
            return;
        };
        if v.get("call").is_some() {
            let (inner, me) = (inner.clone(), me.clone());
            tokio::spawn(async move {
                let r = inner.answer(&v).await;
                me.send(r);
            });
            return;
        }
        let Some(id) = v.get("id").and_then(Value::as_u64) else {
            return;
        };
        if let Some(l) = v.get("log").and_then(Value::as_str) {
            let jobs = self.jobs.lock().unwrap();
            if let Some(j) = jobs.get(&id) {
                let _ = j.err.lock().unwrap().line(l);
                say!("makerfs: [{}]   {l}", j.t);
                if let Some(m) = inner.status.lock().unwrap().making.get_mut(&j.t) {
                    m.said = l.to_string();
                }
            }
            return;
        }
        if let Some(mood) = v.get("mood").and_then(Value::as_str) {
            let happy = mood == "happy";
            let why = v
                .get("why")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let jobs = self.jobs.lock().unwrap();
            if let Some(j) = jobs.get(&id) {
                let l = if happy {
                    "happy".to_string()
                } else if why.is_empty() {
                    "sad".to_string()
                } else {
                    format!("sad: {why}")
                };
                let _ = j.err.lock().unwrap().line(&l);
                say!("makerfs: [{}]   {l}", j.t);
                if let Some(m) = inner.status.lock().unwrap().making.get_mut(&j.t) {
                    m.mood = Some((happy, why));
                }
            }
            return;
        }
        if let Some(about) = v.get("about").and_then(Value::as_str) {
            let t = self.jobs.lock().unwrap().get(&id).map(|j| j.t);
            let mut watch = inner.status.lock().unwrap();
            if let Some(m) = t.and_then(|t| watch.making.get_mut(&t)) {
                m.about = about.to_string();
            }
            return;
        }
        if let Some(programs) = v.get("programs").and_then(Value::as_u64) {
            let t = self.jobs.lock().unwrap().get(&id).map(|j| j.t);
            let mut watch = inner.status.lock().unwrap();
            if let Some(m) = t.and_then(|t| watch.making.get_mut(&t)) {
                m.programs = programs;
                m.turns = v.get("turns").and_then(Value::as_u64).unwrap_or(0);
                m.changed();
            }
            return;
        }
        let Some(j) = self.jobs.lock().unwrap().remove(&id) else {
            return;
        };
        let r = match v.get("error").and_then(Value::as_str) {
            Some(why) => Err(Failure {
                why: why.to_string(),
                unwell: v.get("unwell").and_then(Value::as_bool).unwrap_or(false),
            }),
            None => Ok(v
                .get("listed")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()),
        };
        // (what its maker thought of it counts once it's made: a failure is
        // neither)
        if r.is_ok() {
            let mut watch = inner.status.lock().unwrap();
            let said = watch
                .making
                .get_mut(&j.t)
                .and_then(|m| m.mood.take().map(|mood| (mood, m.shown())));
            match said {
                Some(((true, _), _)) => watch.happy += 1,
                Some(((false, why), what)) => {
                    watch.sad += 1;
                    watch.sad_latest.push_back((what, why));
                    if watch.sad_latest.len() > SAD_SHOWN {
                        watch.sad_latest.pop_front();
                    }
                }
                None => {}
            }
        }
        let _ = j.done.send(r);
    }
}

impl MakerFs {
    // a file system that knows nothing yet, over an empty store
    pub fn new(tree: PathBuf, store: PathBuf, mount: PathBuf) -> MakerFs {
        Self::with(tree, store, mount, Core::new())
    }

    fn with(tree: PathBuf, store: PathBuf, mount: PathBuf, core: Core) -> MakerFs {
        let mut st = State {
            core,
            ids: HashMap::new(),
            lazy: None,
            retry_failed: false,
            swaps: HashMap::new(),
            swaps_done: Vec::new(),
            keys: Vec::new(),
            inos: HashMap::new(),
            nodes: HashMap::new(),
            next_ino: STATUS_INO + 1,
            handles: HashMap::new(),
            next_fh: 1,
            fps: Vec::new(),
            dirs: Vec::new(),
            seq: 0,
            garbage: Vec::new(),
            dirty: true,
            made: read_made(&store.join(MADE)),
            recorded: HashMap::new(),
            failed_reads: HashMap::new(),
            failures: HashMap::new(),
            aborted: HashSet::new(),
            unwell: HashSet::new(),
            tally: Tally::new(),
        };
        // (compacted: the instances alone, as change_made only appends)
        if store.join(MADE).exists()
            && let Err(e) =
                persist::write_durably(&store.join(MADE), made_text(&st.made).as_bytes())
        {
            say!("makerfs: compacting {}: {e}", store.join(MADE).display());
        }
        let root = Node {
            view: None,
            path: String::new(),
        };
        st.inos.insert(root.clone(), ROOT_INO);
        // (the root's never forgotten)
        st.nodes.insert(ROOT_INO, (root, 1));
        let _ = fs::create_dir_all(store.join(CLOCK_DIR));
        if let Err(e) = fs::create_dir_all(store.join(PY))
            .and_then(|()| fs::write(store.join(PY).join("makerfs.py"), LIBRARY))
        {
            say!("makerfs: writing the makers' library: {e}");
        }
        MakerFs(Arc::new_cyclic(|me| Inner {
            tree,
            store,
            mount,
            st: Mutex::new(st),
            done: (0..DONE_SLOTS).map(|_| Notify::new()).collect(),
            swap_log: Mutex::new((None, 0)),
            // (load sets what a store had)
            saving: Mutex::new(Saver::default()),
            made_log: Mutex::new(()),
            activity: Activity::new(),
            rt: OnceLock::new(),
            shapes: RwLock::default(),
            me: me.clone(),
            makers: Mutex::new(None),
            next_job: AtomicU64::new(1),
            status: Mutex::default(),
            paths: RwLock::default(),
            stamp: AtomicU64::new(1),
            started: Instant::now(),
            last_ask: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
            draining: AtomicBool::new(false),
            memory: OnceLock::new(),
            python: OnceLock::new(),
            notifier: OnceLock::new(),
        }))
    }

    // `snap` pruned (see prune.rs): the next save (all of them, at a
    // start) is the pruned state. A dropped unit's production log (see
    // log_of) is gone, and its product at its path set aside.
    fn prune(tree: &Path, store: &Path, snap: &mut persist::Snapshot) {
        let before = snap.records.len();
        let (pruned, new, kept) = crate::prune::prune(tree, store, snap);
        let why = format!(
            "kept: {} reached, {} where what's there can't be told, {} read by those",
            kept.reached, kept.untold, kept.read
        );
        let dropped = before - pruned.records.len();
        if dropped == 0 {
            say!("makerfs: pruning: nothing to drop ({why})");
            return;
        }
        for (u, k) in new.iter().enumerate() {
            if k.is_none() {
                let r = &snap.records[u];
                if let Some(l) = log_of(&r.key) {
                    let _ = fs::remove_file(store.join(l));
                }
                // (at its path, it's no u<unit>.<seq> directory, for the
                // garbage: gone here)
                if let (Some(d), Some(e)) = (&r.dir, entry_of(&r.key))
                    && crate::filestore::ROOTS
                        .iter()
                        .any(|root| d == root || d.starts_with(&format!("{root}/")))
                {
                    let _ = set_aside(store, &store.join(d).join(e));
                }
            }
        }
        say!(
            "makerfs: pruned {dropped} of {before} units: no listing reaches them, and nothing kept read them ({why})"
        );
        *snap = pruned;
    }

    // The file system a store's state has, to be loaded when touched (see
    // load_dirs): nothing loaded yet, the clock where the last save left
    // it. Err if it's of another tree.
    pub fn load_lazy(
        tree: PathBuf,
        store: PathBuf,
        mount: PathBuf,
        lazy: crate::filestore::Lazy,
        retry_failed: bool,
    ) -> Result<MakerFs, String> {
        if lazy.tree != tree {
            return Err(format!("it's of another tree ({})", lazy.tree.display()));
        }
        let me = Self::with(tree, store, mount, Core::restore(Vec::new(), lazy.clock));
        {
            let mut st = me.0.lock();
            st.seq = lazy.seq;
            st.lazy = Some(lazy);
            st.retry_failed = retry_failed;
        }
        let old = me.0.collect_garbage();
        let aside = if old > 0 {
            format!("; {old} old products set aside, to be deleted meanwhile")
        } else {
            String::new()
        };
        say!("makerfs: reusing the store (its units loaded when touched{aside})");
        if retry_failed {
            say!("makerfs: --retry-failed: every failure kept is made again when it's next asked");
        }
        Ok(me)
    }

    // The file system an earlier run left in `store`, brought up to date
    // with the tree: each source that changed while nothing was mounted
    // gets a new version, so what read it is stale. Err if the snapshot
    // can't be used.
    pub fn load(
        tree: PathBuf,
        store: PathBuf,
        mount: PathBuf,
        prune: bool,
        mut snap: persist::Snapshot,
        retry_failed: bool,
    ) -> Result<MakerFs, String> {
        if snap.tree != tree {
            return Err(format!("it's of another tree ({})", snap.tree.display()));
        }
        if prune {
            Self::prune(&tree, &store, &mut snap);
        }
        // (a failure that's only that the makers' process ended, as runs
        // before this one recorded, however many times it ended: not made,
        // then, rather than failed)
        let interrupted = |key: &Key| {
            log_text(&store, key)
                .lines()
                .last()
                .map(unstamped)
                .is_some_and(|l| {
                    l == "the makers' process ended"
                        || l.strip_prefix("the makers' process ended ")
                            .and_then(|r| r.strip_suffix(" times, making this"))
                            .is_some_and(|n| n.parse::<usize>().is_ok())
                })
        };
        let (mut again, mut retried) = (0, 0);
        let units = snap
            .records
            .iter()
            .map(|r| {
                let mut unit = r.unit.clone();
                if unit.status == Status::Failed && interrupted(&r.key) {
                    unit.status = Status::Missing;
                    again += 1;
                } else if unit.status == Status::Failed && retry_failed {
                    unit.status = Status::Missing;
                    retried += 1;
                }
                unit
            })
            .collect();
        if again > 0 {
            say!("makerfs: {again} products failed as the makers' process ended: not made");
        }
        if retry_failed {
            say!(
                "makerfs: --retry-failed: {retried} failures not made, to be made again when asked"
            );
        }
        // (what's on disk, each unit's line: a save writes those that differ)
        let saver = Saver::loaded(&snap);
        let me = Self::with(tree, store, mount, Core::restore(units, snap.clock));
        *me.0.saving.lock().unwrap() = saver;
        let mut changed = 0;
        {
            let mut st = me.0.lock();
            st.seq = snap.seq;
            for (u, r) in snap.records.into_iter().enumerate() {
                st.ids.insert(r.key.clone(), u);
                st.keys.push(r.key);
                st.fps.push(r.fp);
                st.dirs.push(r.dir);
            }
            for u in 0..st.keys.len() {
                if let Key::Made(d) = &st.keys[u] {
                    let now =
                        persist::names_fp(st.made.get(d).map(|v| v.as_slice()).unwrap_or(&[]));
                    if st.fps[u].as_ref() != Some(&now) {
                        me.0.bump(&mut st, u, true);
                        changed += 1;
                    }
                    continue;
                }
                let Key::Source(rel) = &st.keys[u] else {
                    continue;
                };
                let real = me.0.tree.join(rel);
                let still = st.fps[u]
                    .as_ref()
                    .and_then(|fp| persist::unchanged(&real, fp));
                match still {
                    Some(fp) => st.fps[u] = Some(fp),
                    None => {
                        let present = fs::symlink_metadata(&real).is_ok();
                        me.0.bump(&mut st, u, present);
                        changed += 1;
                    }
                }
            }
        }
        let old = me.0.collect_garbage();
        let aside = if old > 0 {
            format!("; {old} old products set aside, to be deleted meanwhile")
        } else {
            String::new()
        };
        say!("makerfs: reusing the store ({changed} sources changed since{aside})");
        Ok(me)
    }

    // Refreshes these clocks (all of them, with `all`): what read them is
    // stale.
    pub fn refresh(&self, names: &[String], all: bool) {
        let i = &self.0;
        let mut st = i.lock();
        // (the clocks are the root's units: loaded, to be found)
        i.load_dirs(&mut st, "");
        let mut us: Vec<UnitId> = Vec::new();
        for n in names {
            match clock_name(n) {
                Some(n) => us.push(i.unit(&mut st, Key::Clock(n.to_string()))),
                None => say!("makerfs: {n:?} isn't a clock's name"),
            }
        }
        if all {
            us.extend(
                st.ids
                    .iter()
                    .filter(|(k, _)| matches!(k, Key::Clock(_)))
                    .map(|(_, &u)| u),
            );
        }
        for u in us {
            i.bump(&mut st, u, true);
            if let Key::Clock(n) = &st.keys[u] {
                i.write_clock(n);
                say!("makerfs: refreshed clock {n}");
            }
        }
    }

    // Writes a snapshot, if anything changed since the last.
    pub fn save(&self) {
        self.0.save(false)
    }

    // keeps the store's writer (filestore.rs): all of it at the next save,
    // then what each save writes
    pub fn write_state(&self, index: Option<crate::filestore::Index>) -> Result<(), String> {
        let m = crate::filestore::Writer::start(&self.0.store, index)?;
        {
            let mut saver = self.0.saving.lock().unwrap();
            saver.committer = Some(m);
            // (a first batch of all of them, to find what's gone: not when
            // they're loaded when touched, as most aren't)
            saver.commit_all = self.0.lock().lazy.is_none();
        }
        self.0.lock().dirty = true;
        // (what a crash left of swaps, undone, before anything's served)
        let repaired = self.0.repair_swaps();
        if repaired > 0 {
            say!(
                "makerfs: {repaired} products a crash left newer than the state on disk: as it has them"
            );
        }
        Ok(())
    }

    // Writes the last snapshot: none is written after it. What happens
    // after it isn't kept, so the makers still running can be killed
    // (kill_makers) without their failures being recorded.
    pub fn finish(&self) {
        self.0.save(true)
    }

    // makerfs is stopping: a production whose makers' process goes now
    // didn't fail, and isn't started again
    pub fn stopping(&self) {
        self.0.stopping.store(true, Ordering::SeqCst);
    }

    // makerfs is to stop once what's being made is made: from now on,
    // requests from outside are refused (see refused)
    pub fn drain(&self) {
        self.0.draining.store(true, Ordering::SeqCst);
    }

    // the makers' process, and all it runs, are to use at most `bytes` of
    // memory together (see makers)
    pub fn notify_with(&self, n: fuser::Notifier) {
        let _ = self.0.notifier.set(n);
    }

    pub fn cap_memory(&self, bytes: u64) {
        let _ = self.0.memory.set(bytes);
    }

    // the makers are to run with `python` (before any's run)
    pub fn makers_python(&self, python: PathBuf) {
        let _ = self.0.python.set(python);
    }

    // how many productions are running
    pub fn producing(&self) -> usize {
        self.0.lock().tally.producing
    }

    // Whether, draining, a request on `ino` (for `name` in it, if it's a
    // lookup or the like) is refused: one from outside, that is, not a
    // maker's, whose requests are all in its transaction's view (.tx/<id>/:
    // reached from the root by .tx, so the root lets that by, and .status,
    // for mtop). Requests on what's already open aren't asked about, nor
    // is a stat, which makes nothing.
    fn refused(&self, ino: INodeNo, name: Option<&OsStr>) -> bool {
        if !self.0.draining.load(Ordering::SeqCst) {
            return false;
        }
        match ino.0 {
            ROOT_INO => name.is_some_and(|n| n != TX_DIR && n != STATUS),
            TX_INO | STATUS_INO => false,
            _ => self.0.node(ino).is_none_or(|n| n.view.is_none()),
        }
    }

    // another handle on the same file system
    pub fn handle(&self) -> MakerFs {
        MakerFs(self.0.clone())
    }

    // Requests are answered by `rt` (from now on: see bg), a few threads,
    // one per core.
    pub fn start(&self, rt: tokio::runtime::Handle) {
        let _ = self.0.rt.set(rt);
    }

    // Runs `f` as a task of its own: it may wait on a production, which
    // needs this file system to answer the maker's own requests meanwhile.
    // A task waiting (awaiting) holds no thread: the threads go on with
    // other requests, the maker's among them, however many wait. (A thread
    // a request, as before, was thousands of threads at once, and a fixed
    // few, a deadlock: all of them waiting for makers whose requests none
    // were left to answer.)
    // (`op` and `at`, the request's kind and inode, for the activity: see
    // Activity::count)
    fn bg<F>(
        &self,
        op: &'static str,
        at: Option<(u64, bool)>,
        f: impl FnOnce(Arc<Inner>) -> F + Send + 'static,
    ) where
        F: Future<Output = ()> + Send + 'static,
    {
        let inner = self.0.clone();
        inner.activity.start();
        let rt = inner.rt.get().expect("started").clone();
        rt.spawn(async move {
            let t = Instant::now();
            f(inner.clone()).await;
            inner.activity.end(op, at, t.elapsed());
        });
    }

    // A line in the log, if it's been busy since the last (it's called each
    // second): how many requests of each kind, and how long they took in
    // all (more than a second a second: several at once), the most handled
    // at once, how long they waited for the state's lock, and the
    // directories most of them were in.
    pub fn report(&self) {
        let Some(b) = self.0.activity.take() else {
            return;
        };
        let ops: Vec<String> = b
            .ops
            .iter()
            .take(5)
            .map(|(k, n, d)| format!("{k} {} {}", activity::num(*n), activity::dur(*d)))
            .collect();
        say!(
            "makerfs: busy: {} requests in {:.1}s ({}), up to {} at once; waiting for the lock {} (longest {}); in the core {}",
            activity::num(b.requests()),
            b.secs,
            ops.join(", "),
            b.peak,
            activity::dur(b.wait),
            activity::dur(b.wait_max),
            activity::dur(b.core)
        );
        // (by directory: an inode's, or the directory's own)
        let mut dirs: Vec<(String, u64)> = Vec::new();
        {
            let st = self.0.lock();
            for ((ino, is_dir), n) in &b.at {
                let Some((node, _)) = st.nodes.get(ino) else {
                    continue;
                };
                let mut d = if *is_dir {
                    node.path.clone()
                } else {
                    node.path
                        .rsplit_once('/')
                        .map(|(d, _)| d.to_string())
                        .unwrap_or_default()
                };
                if let Some(t) = node.view {
                    d = format!("{TX_DIR}/{t}/{d}")
                }
                match dirs.iter_mut().find(|(e, _)| *e == d) {
                    Some(e) => e.1 += n,
                    None => dirs.push((d, *n)),
                }
            }
        }
        dirs.sort_by_key(|d| std::cmp::Reverse(d.1));
        for (d, n) in dirs.iter().take(3) {
            say!("makerfs: busy:   {} in /{d}", activity::num(*n));
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        let t = Instant::now();
        let g = self.st.lock().unwrap();
        self.activity.waited(t.elapsed());
        g
    }

    // where unit `u`'s product is (a path that doesn't exist, if nowhere)
    fn unit_dir(&self, u: UnitId) -> PathBuf {
        match self.lock().dirs.get(u).cloned().flatten() {
            Some(d) => self.store.join(d),
            None => self.store.join(format!("u{u}.none")),
        }
    }

    // Directory `dir`'s units, loaded (loaded when touched):
    // they, and, transitively, what they read that isn't loaded (a check
    // needs their versions), each through the core's load, what's read
    // before what reads it. As a mount does to every unit, loaded all at
    // once: a source's fingerprint held up against what's there, and a
    // failure that was only the makers' process ending not made. One that
    // can't be (it reads what the store hasn't, or what reads it, as only a
    // garbled store has; or its version's past the clock) is loaded not
    // made, reading nothing: made again, never fresh wrongly.
    fn load_dirs(&self, st: &mut State, dir: &str) {
        if !st.lazy.as_ref().is_some_and(|l| l.dirs.contains_key(dir)) {
            return;
        }
        let started = Instant::now();
        // (each new unit, what it read, and whether it's to be loaded not
        // made)
        let mut new: Vec<Loading> = Vec::new();
        let mut at: HashMap<Key, usize> = HashMap::new();
        let mut todo = vec![dir.to_string()];
        let mut dirs = 0;
        while let Some(d) = todo.pop() {
            let Some(lines) = st.lazy.as_mut().and_then(|l| l.dirs.remove(&d)) else {
                continue;
            };
            dirs += 1;
            for (name, line) in lines {
                let (r, reads) = match crate::filestore::parse_line(&d, &name, &line) {
                    Ok(got) => got,
                    Err(e) => {
                        say!("makerfs: the store: {e}: not loaded");
                        continue;
                    }
                };
                let mut deps = Vec::new();
                let mut broken = false;
                for (label, version) in reads {
                    let Some(k) = crate::filestore::key_of_label(&label) else {
                        broken = true;
                        continue;
                    };
                    if !st.ids.contains_key(&k) && !at.contains_key(&k) {
                        let kd = crate::filestore::dir_of(&k);
                        if st.lazy.as_ref().is_some_and(|l| l.dirs.contains_key(&kd)) {
                            todo.push(kd);
                        }
                    }
                    deps.push((k, version));
                }
                at.insert(r.key.clone(), new.len());
                new.push((r, deps, broken));
            }
        }
        // (in order: what's read first; a cycle, a unit on it not made)
        let mut order = Vec::with_capacity(new.len());
        let mut mark = vec![0u8; new.len()];
        for i in 0..new.len() {
            let mut stack = vec![(i, 0usize)];
            while let Some((j, k)) = stack.pop() {
                if k == 0 {
                    if mark[j] != 0 {
                        continue;
                    }
                    mark[j] = 1;
                }
                if let Some((dk, _)) = new[j].1.get(k) {
                    stack.push((j, k + 1));
                    if let Some(&x) = at.get(dk) {
                        match mark[x] {
                            0 => stack.push((x, 0)),
                            1 => new[j].2 = true,
                            _ => {}
                        }
                    }
                } else {
                    mark[j] = 2;
                    order.push(j);
                }
            }
        }
        let clock = st.core.clock;
        let mut ids: HashMap<Key, UnitId> = HashMap::new();
        let mut sources = Vec::new();
        let loaded = new.len();
        let mut new: Vec<Option<Loading>> = new.into_iter().map(Some).collect();
        for i in order {
            let Some((r, reads, mut broken)) = new[i].take() else {
                continue;
            };
            let mut unit = r.unit;
            for (k, version) in reads {
                match st.ids.get(&k).or(ids.get(&k)) {
                    Some(&u) => unit
                        .deps
                        .push(crate::verified_core::Dep { unit: u, version }),
                    None => broken = true,
                }
            }
            let interrupted = unit.status == Status::Failed
                && log_text(&self.store, &r.key)
                    .lines()
                    .last()
                    .map(unstamped)
                    .is_some_and(|l| l.starts_with("the makers' process ended"));
            let past = unit.version > clock || unit.deps.iter().any(|d| d.version > clock);
            let retried = unit.status == Status::Failed && st.retry_failed;
            if broken || past || interrupted || retried {
                unit.status = Status::Missing;
                if broken || past {
                    unit.deps.clear();
                    unit.version = ABSENT;
                }
            }
            let u = st.core.load(unit);
            ids.insert(r.key.clone(), u);
            st.ids.insert(r.key.clone(), u);
            if matches!(r.key, Key::Source(_) | Key::Made(_)) {
                sources.push(u);
            }
            st.keys.push(r.key);
            st.fps.push(r.fp);
            st.dirs.push(r.dir);
        }
        // (the sources, as a mount checks them all: changed since, a new
        // version, and what read them stale)
        let mut changed = 0;
        for u in sources {
            match &st.keys[u] {
                Key::Made(d) => {
                    let now =
                        persist::names_fp(st.made.get(d).map(|v| v.as_slice()).unwrap_or(&[]));
                    if st.fps[u].as_ref() != Some(&now) {
                        self.bump(st, u, true);
                        changed += 1;
                    }
                }
                Key::Source(rel) => {
                    let real = self.tree.join(rel);
                    match st.fps[u]
                        .as_ref()
                        .and_then(|fp| persist::unchanged(&real, fp))
                    {
                        Some(fp) => st.fps[u] = Some(fp),
                        None => {
                            let present = fs::symlink_metadata(&real).is_ok();
                            self.bump(st, u, present);
                            changed += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        let took = started.elapsed();
        if took.as_millis() >= 100 || loaded >= 1000 {
            say!(
                "makerfs: loaded {loaded} units of {dirs} directories ({changed} sources changed since) ({:.2}s)",
                took.as_secs_f64()
            );
        }
    }

    fn unit(&self, st: &mut State, key: Key) -> UnitId {
        if let Some(&u) = st.ids.get(&key) {
            return u;
        }
        // (one the store has, not loaded yet: loaded, with its directory)
        if st.lazy.is_some() {
            self.load_dirs(st, &crate::filestore::dir_of(&key));
            if let Some(&u) = st.ids.get(&key) {
                return u;
            }
        }
        let (u, fp) = match &key {
            Key::Source(rel) => {
                let fp = persist::stat_fp(&self.tree.join(rel));
                (st.core.add_source(fp != persist::Fp::Absent), Some(fp))
            }
            Key::Clock(n) => {
                if !self.store.join(CLOCK_DIR).join(n).exists() {
                    self.write_clock(n);
                }
                (st.core.add_source(true), None)
            }
            Key::Made(d) => {
                let fp = persist::names_fp(st.made.get(d).map(|v| v.as_slice()).unwrap_or(&[]));
                (st.core.add_source(true), Some(fp))
            }
            _ => (st.core.add_product(), None),
        };
        st.ids.insert(key.clone(), u);
        st.keys.push(key);
        st.fps.push(fp);
        st.dirs.push(None);
        st.dirty = true;
        u
    }

    // A source changed (or a clock was refreshed): it gets a new version,
    // and what it looks like now is what that version is.
    fn bump(&self, st: &mut State, u: UnitId, present: bool) {
        st.core.source_changed(u, present);
        match &st.keys[u] {
            Key::Source(rel) => st.fps[u] = Some(persist::stat_fp(&self.tree.join(rel))),
            Key::Made(d) => {
                st.fps[u] = Some(persist::names_fp(
                    st.made.get(d).map(|v| v.as_slice()).unwrap_or(&[]),
                ))
            }
            _ => {}
        }
        st.dirty = true;
        self.forget_paths();
    }

    // Something changed that a path's place may depend on (it's done: what
    // finds a path from now on sees it). See Paths.
    fn forget_paths(&self) {
        self.stamp.fetch_add(1, Ordering::SeqCst);
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    // a product's asked for: the first in a while starts a burst (see Tally)
    fn asked(&self, st: &mut State) {
        let now = self.now_ms();
        let last = self.last_ask.swap(now, Ordering::Relaxed);
        if st.tally.producing == 0 && now.saturating_sub(last) >= BURST_GAP.as_millis() as u64 {
            st.tally.next();
            self.forget_paths();
        }
    }

    // where `rel` is, if that's kept (see Paths)
    fn kept(&self, rel: &str) -> Option<Loc> {
        // (nothing asked for in a while: a burst is about to start)
        let (now, last) = (self.now_ms(), self.last_ask.load(Ordering::Relaxed));
        if now.saturating_sub(last) >= BURST_GAP.as_millis() as u64 {
            return None;
        }
        let loc = {
            let p = self.paths.read().unwrap();
            if p.stamp != self.stamp.load(Ordering::SeqCst) {
                return None;
            }
            p.at.get(rel)?.clone()
        };
        if now != last {
            self.last_ask.store(now, Ordering::Relaxed);
        }
        Some(loc)
    }

    // `rel` was found to be at `loc`, starting when the stamp was `stamp`
    fn keep_path(&self, stamp: u64, rel: &str, loc: &Loc) {
        let mut p = self.paths.write().unwrap();
        if self.stamp.load(Ordering::SeqCst) != stamp {
            return;
        }
        if p.stamp != stamp || p.at.len() >= PATHS_MAX {
            p.at.clear();
            p.stamp = stamp;
        }
        p.at.insert(rel.to_string(), loc.clone());
    }

    // a clock's file: when it was last refreshed, for people to read
    fn write_clock(&self, name: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = fs::write(self.store.join(CLOCK_DIR).join(name), format!("{now}\n"));
    }

    fn source_changed(&self, rel: &str, present: bool) {
        self.forget_shapes();
        let mut st = self.lock();
        let u = self.unit(&mut st, Key::Source(rel.to_string()));
        self.bump(&mut st, u, present);
    }

    // Writes a snapshot, if anything changed, then removes the product
    // directories that neither it nor the file system refers to. A source
    // file's hash is computed here, outside the lock, and only if the file
    // still looks as it did when its version was given (if it doesn't,
    // it changed behind our back, and the next run produces again what
    // read it).
    fn save(&self, last: bool) {
        let mut saver = self.saving.lock().unwrap();
        if saver.done {
            return;
        }
        self.save_now(&mut saver);
        saver.done = last;
        // (the committer's last batches committed, before makerfs exits)
        if last && let Some(m) = saver.committer.take() {
            m.finish();
        }
    }

    fn save_now(&self, saver: &mut Saver) {
        // A few thousand units at a time, letting go of the lock between
        // (copying them all at once held every request up for tens of
        // milliseconds, every second, and longer as runs pile up). So
        // units are copied at different moments, each whole, and:
        // - a product's reads may name a version other than the one saved
        //   for what it read: then it's stale when restored, and made
        //   again, never fresh wrongly;
        // - the clock and seq are taken last, so they're past every
        //   version and directory saved;
        // - the garbage is taken first: a directory replaced while copying
        //   is removed only after the next snapshot, so this one never
        //   names a directory that's gone.
        let garbage = {
            let mut st = self.lock();
            if !st.dirty {
                return;
            }
            st.dirty = false;
            // (the swaps done, their units in the core: this save's, as
            // they're copied after)
            (
                std::mem::take(&mut st.garbage),
                std::mem::take(&mut st.swaps_done),
            )
        };
        let (garbage, swaps) = garbage;
        const CHUNK: usize = 4096;
        let mut records = Vec::new();
        let (clock, seq) = loop {
            let st = self.lock();
            let from = records.len();
            let to = (from + CHUNK).min(st.keys.len());
            records.extend((from..to).map(|u| persist::Record {
                key: st.keys[u].clone(),
                unit: st.core.units[u].clone(),
                dir: st.dirs[u].clone(),
                fp: st.fps[u].clone(),
            }));
            if to == st.keys.len() {
                break (st.core.clock, st.seq);
            }
        };
        let mut snap = persist::Snapshot {
            tree: self.tree.clone(),
            clock,
            seq,
            records,
        };
        let mut hashed = Vec::new();
        for (u, r) in snap.records.iter_mut().enumerate() {
            let (Key::Source(rel), Some(fp @ persist::Fp::File { hash: None, .. })) =
                (&r.key, &r.fp)
            else {
                continue;
            };
            let real = self.tree.join(rel);
            let before = fp.clone();
            let h = if persist::same_stat(&persist::stat_fp(&real), &before) {
                persist::hash_file(&real).ok()
            } else {
                None
            };
            // (and it didn't change while being read)
            let h = h.filter(|_| persist::same_stat(&persist::stat_fp(&real), &before));
            r.fp = Some(match (h, before.clone()) {
                (
                    Some(h),
                    persist::Fp::File {
                        size,
                        mtime,
                        ctime,
                        ino,
                        mode,
                        ..
                    },
                ) => persist::Fp::File {
                    size,
                    mtime,
                    ctime,
                    ino,
                    mode,
                    hash: Some(h),
                },
                _ => persist::Fp::Unknown,
            });
            if h.is_some() {
                hashed.push((u, before, r.fp.clone()));
            }
        }
        // (the products the snapshot names reach the disk before it does:
        // the committer syncs before its ref, as LFS's data before the
        // inode map that names it)
        if let Err(e) = saver.write(&snap, &garbage, &swaps) {
            say!("makerfs: saving the snapshot: {e}");
            let mut st = self.lock();
            st.dirty = true;
            st.garbage.extend(garbage);
            st.swaps_done.extend(swaps);
            return;
        }
        {
            let mut st = self.lock();
            for (u, before, after) in hashed {
                if st.fps[u].as_ref() == Some(&before) {
                    st.fps[u] = after;
                }
            }
        }
    }

    // removes the product directories in the store that no unit has
    // (left by a run that stopped between producing and saving)
    // the store's directories no unit has, set aside to be deleted: how many
    fn collect_garbage(&self) -> usize {
        let st = self.lock();
        let Ok(entries) = fs::read_dir(&self.store) else {
            return 0;
        };
        // (as a set: a list, looked through for each entry, took minutes
        // over a store of 160k)
        let not_loaded = st
            .lazy
            .as_ref()
            .map(|l| l.product_dirs())
            .unwrap_or_default();
        let in_use: HashSet<&str> = st
            .dirs
            .iter()
            .flatten()
            .chain(&not_loaded)
            .map(String::as_str)
            .collect();
        let mut n = 0;
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.strip_prefix('u').is_some_and(|r| {
                r.split('.')
                    .all(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
            });
            if ours && e.path().is_dir() && !in_use.contains(name.as_str()) {
                let _ = set_aside(&self.store, &e.path());
                n += 1;
            }
        }
        n
    }

    // `node`'s inode number, for an entry the kernel's to be given (it
    // keeps it until it forgets it: see forgot), made if need be. (If the
    // entry isn't given after all: unhand.)
    fn hand(&self, st: &mut State, node: Node) -> u64 {
        if let Some(&i) = st.inos.get(&node) {
            if let Some(n) = st.nodes.get_mut(&i) {
                n.1 += 1;
            }
            return i;
        }
        let i = st.next_ino;
        st.next_ino += 1;
        st.nodes.insert(i, (node.clone(), 1));
        st.inos.insert(node, i);
        i
    }

    // an entry of `ino` that hand counted, not given after all
    fn unhand(&self, st: &mut State, ino: u64) {
        self.forget_ino(st, ino, 1);
    }

    // The kernel's forgotten `ino` `n` times (FUSE forget): gone once it's
    // forgotten every time it was given it.
    fn forget_ino(&self, st: &mut State, ino: u64, n: u64) {
        if ino == ROOT_INO {
            return;
        }
        let Some(e) = st.nodes.get_mut(&ino) else {
            return;
        };
        e.1 = e.1.saturating_sub(n);
        if e.1 == 0
            && let Some((node, _)) = st.nodes.remove(&ino)
        {
            st.inos.remove(&node);
        }
    }

    pub(crate) fn forgot(&self, forgotten: &[(u64, u64)]) {
        let mut st = self.lock();
        for &(ino, n) in forgotten {
            self.forget_ino(&mut st, ino, n);
        }
    }

    // `node`'s inode number in a directory's list: its own, if the kernel
    // has it, else one that's never anyone's (a list's numbers aren't kept
    // by the kernel, so nothing would ever say a new one could go)
    fn listed_ino(&self, st: &State, node: &Node) -> u64 {
        if let Some(&i) = st.inos.get(node) {
            return i;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        node.hash(&mut h);
        h.finish() | 1 << 63
    }

    // The production of transaction `t` ended: the kernel's told its view
    // (.tx/<t>/) is gone, so it lets go of what it has of it, and forgets
    // it (as it would, at last, if it ran short of memory), all at once.
    fn view_ended(&self, t: TxId) {
        let Some(n) = self.notifier.get().cloned() else {
            return;
        };
        // (not on a request's thread: the kernel may wait, telling it, for
        // requests in .tx to end)
        std::thread::spawn(move || {
            let _ = n.inval_entry(INodeNo(TX_INO), OsStr::new(&t.to_string()));
        });
    }

    fn node(&self, ino: INodeNo) -> Option<Node> {
        self.lock().nodes.get(&ino.0).map(|(n, _)| n.clone())
    }

    // A read of `u` by `by`: once it's fresh (produced first if need be,
    // waiting for whoever's producing it), its version.
    async fn demand(&self, by: Option<TxId>, u: UnitId) -> Result<Version, Errno> {
        self.bring(by, u, true).await
    }

    // `bring`, for what a lookup reads without recording it (a directory's
    // list, its instances), except that a failure is recorded: what fails
    // with EIO for it then has it among its reads, and is tried again once
    // it's made again. (Not recorded, the reader's failure would read
    // nothing that could change, and be kept for good: a list that failed
    // for want of the dropbox, say, and every read of a name in it.)
    async fn bring_as(&self, by: Option<TxId>, u: UnitId, record: bool) -> Result<Version, Errno> {
        match self.bring(by, u, record).await {
            Err(Errno::EIO) if !record && by.is_some() => self.bring(by, u, true).await,
            r => r,
        }
    }

    // `record`: a read by `by`; otherwise, bringing up to date something a
    // product read, on behalf of `by`
    //
    // (boxed: it's where requests wait, and every chain of them that comes
    // back around, through a production's own resolve, or a refresh, comes
    // through here)
    fn bring(
        &self,
        by: Option<TxId>,
        u: UnitId,
        record: bool,
    ) -> Boxed<'_, Result<Version, Errno>> {
        Box::pin(async move {
            loop {
                // (the lock never held across a wait: in a block of its own)
                let (d, key) = {
                    let mut st = self.lock();
                    // (a unit `by` read already isn't recorded again: the
                    // core would only find it among the transaction's
                    // reads, one by one, and a maker's reads run to
                    // thousands, each looking up every name on its path)
                    let again = match by {
                        Some(b) if record => st.recorded.get(&b).is_some_and(|r| r.contains(&u)),
                        _ => false,
                    };
                    let start = Instant::now();
                    let d = if record && !again {
                        st.core.demand(u, by)
                    } else {
                        st.core.refresh(u, by)
                    };
                    self.activity.core(start.elapsed());
                    if let (Demand::Ready(_), Some(b), true, false) = (&d, by, record, again) {
                        st.recorded.entry(b).or_default().insert(u);
                    }
                    // (a failure read: what `by` fails of, if it fails)
                    if let (Demand::Failed, Some(b)) = (&d, by) {
                        let r = st.failed_reads.entry(b).or_default();
                        if !r.contains(&u) {
                            r.push(u);
                        }
                    }
                    // (a maker's version, made: a production running, as
                    // stopping counts them, but no hit, nor one made, as
                    // mtop counts them)
                    if matches!(st.keys[u], Key::Version(_)) && matches!(d, Demand::Produce(_)) {
                        st.tally.producing += 1;
                    }
                    if matches!(st.keys[u], Key::Child(..) | Key::List(_) | Key::Names(_)) {
                        match d {
                            Demand::Ready(_) | Demand::Failed => {
                                self.asked(&mut st);
                                crate::activity::Events::add(&self.activity.events.hits, 1);
                                st.tally.found(u)
                            }
                            Demand::Produce(_) => {
                                self.asked(&mut st);
                                crate::activity::Events::add(&self.activity.events.made, 1);
                                st.tally.making(u)
                            }
                            _ => {}
                        }
                    }
                    let key = matches!(d, Demand::Produce(_)).then(|| st.keys[u].clone());
                    (d, key)
                };
                match d {
                    Demand::Ready(v) => return Ok(v),
                    Demand::Refresh(r) => {
                        // (a failure is a new version like any other: ask
                        // again; an abort isn't, and is what this gets too)
                        if let Err(e @ (Errno::EDEADLK | ABORTED)) = self.bring(by, r, false).await
                        {
                            return Err(e);
                        }
                    }
                    Demand::Failed => return Err(Errno::EIO),
                    Demand::Deadlock => return Err(Errno::EDEADLK),
                    Demand::Wait(t) => {
                        self.wait_for(by, u, t).await;
                        // (aborted: this read too, rather than trying again
                        // at once, each of those waiting, on a machine
                        // that's out of room, say)
                        let mut st = self.lock();
                        if st.aborted.contains(&t) {
                            if let Some(b) = by {
                                st.unwell.insert(b);
                            }
                            return Err(ABORTED);
                        }
                    }
                    Demand::Produce(t) => {
                        let key = key.expect("its key");
                        // (where it runs: what's making what, and for how long)
                        say!("makerfs: [{t}] making {}", shown(&key));
                        let start = Instant::now();
                        self.status
                            .lock()
                            .unwrap()
                            .making
                            .insert(t, Making::new(shown(&key), start));
                        let r = {
                            // (the request that starts it waits for it too)
                            self.status.lock().unwrap().wait(by, t);
                            let _counted = Waiting {
                                status: &self.status,
                                key: (by, t),
                            };
                            self.produce(t, u, &key).await
                        };
                        self.status.lock().unwrap().making.remove(&t);
                        let took = start.elapsed().as_secs_f64();
                        let aborted = {
                            let mut st = self.lock();
                            st.dirty = true;
                            st.tally.producing -= 1;
                            self.last_ask.store(self.now_ms(), Ordering::Relaxed);
                            // (it read through an abort: aborted too, made
                            // or not)
                            let unwell = st.unwell.remove(&t);
                            let aborted = match r {
                                Ok((_, _, dir)) if unwell => {
                                    // (at its path, it's there already, as
                                    // its state, not made, says it may be)
                                    if let Some(d) = dir {
                                        st.dirs[u] = Some(d);
                                    }
                                    if let Some(n) = st.swaps.remove(&u) {
                                        st.swaps_done.push(n);
                                    }
                                    say!(
                                        "makerfs: tx {t} produced {key:?} from what was aborted: aborted too ({took:.2}s)"
                                    );
                                    crate::activity::Events::add(&self.activity.events.aborted, 1);
                                    st.core.abort(t);
                                    true
                                }
                                Err(f) if f.unwell || unwell => {
                                    say!(
                                        "makerfs: tx {t} couldn't produce {key:?} for now, and will try again: {} ({took:.2}s)",
                                        f.why
                                    );
                                    crate::activity::Events::add(&self.activity.events.aborted, 1);
                                    st.core.abort(t);
                                    true
                                }
                                Ok((changed, present, dir)) => {
                                    if let Some(d) = dir
                                        && let Some(old) = st.dirs[u].replace(d.clone())
                                        && old != d
                                    {
                                        st.garbage.push(old);
                                    }
                                    // (its swap, in the state now: what the
                                    // next save's commit covers)
                                    if let Some(n) = st.swaps.remove(&u) {
                                        st.swaps_done.push(n);
                                    }
                                    say!(
                                        "makerfs: tx {t} produced {key:?}: {} ({took:.2}s)",
                                        if !present {
                                            "absent"
                                        } else if changed {
                                            "changed"
                                        } else {
                                            "unchanged"
                                        }
                                    );
                                    let e = &self.activity.events;
                                    crate::activity::Events::add(
                                        if !present {
                                            &e.absent
                                        } else if changed {
                                            &e.changed
                                        } else {
                                            &e.unchanged
                                        },
                                        1,
                                    );
                                    st.core.commit(t, changed, present);
                                    st.failures.remove(&u);
                                    false
                                }
                                Err(f) => {
                                    let cause = st
                                        .failed_reads
                                        .get(&t)
                                        .and_then(|r| r.iter().copied().find(|&c| c != u));
                                    st.failures.insert(
                                        u,
                                        Failed {
                                            why: f.why.clone(),
                                            cause,
                                        },
                                    );
                                    let first = st.root(u);
                                    let because = if first == u {
                                        String::new()
                                    } else {
                                        format!(", as {} failed", shown(&st.keys[first]))
                                    };
                                    say!(
                                        "makerfs: tx {t} failed to produce {key:?}{because}: {} ({took:.2}s)",
                                        f.why
                                    );
                                    crate::activity::Events::add(&self.activity.events.failed, 1);
                                    st.core.fail(t);
                                    false
                                }
                            };
                            if aborted {
                                st.aborted.insert(t);
                                if let Some(b) = by {
                                    st.unwell.insert(b);
                                }
                            }
                            st.recorded.remove(&t);
                            st.failed_reads.remove(&t);
                            st.core.done_waiting(by, t);
                            aborted
                        };
                        self.view_ended(t);
                        self.done[t % DONE_SLOTS].notify_waiters();
                        // (not again, at once: the next read tries again)
                        if aborted {
                            return Err(ABORTED);
                        }
                    }
                }
            }
        })
    }

    // Until `t` is done producing `u` (`by` waiting for it, as the core
    // has it).
    async fn wait_for(&self, by: Option<TxId>, u: UnitId, t: TxId) {
        let slot = &self.done[t % DONE_SLOTS];
        self.status.lock().unwrap().wait(by, t);
        let _counted = Waiting {
            status: &self.status,
            key: (by, t),
        };
        loop {
            // (listening before looking: an end between the two still wakes
            // it)
            let woken = slot.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            {
                let mut st = self.lock();
                if !st.core.is_producing(u, t) {
                    st.core.done_waiting(by, t);
                    return;
                }
            }
            woken.await;
        }
    }

    // Where `rel` is, seen by `view`: each name below a maker directory is
    // produced first, if it isn't fresh, and every name is recorded as read.
    async fn resolve(&self, view: Option<TxId>, rel: &str) -> Result<Loc, Errno> {
        if rel == CLOCK_DIR || rel.starts_with(".clock/") {
            return self.clock(view, &rel[CLOCK_DIR.len()..]).await;
        }
        let mut loc = Loc::new(self.tree.clone(), Owner::People, None, Some(String::new()));
        let mut dir = "";
        if rel.is_empty() {
            return Ok(loc);
        }
        // (from outside: from what's kept of it, the longest way down)
        let stamp = self.stamp.load(Ordering::SeqCst);
        if view.is_none() {
            let mut at = rel;
            loop {
                if let Some(l) = self.kept(at) {
                    (loc, dir) = (l, at);
                    break;
                }
                match at.rsplit_once('/') {
                    Some((d, _)) => at = d,
                    None => break,
                }
            }
        }
        while dir.len() < rel.len() {
            // (the next name, after its slash)
            let from = if dir.is_empty() { 0 } else { dir.len() + 1 };
            let end = rel[from..].find('/').map_or(rel.len(), |i| from + i);
            loc = self.child(view, &loc, dir, &rel[from..end]).await?;
            dir = &rel[..end];
            if view.is_none() {
                self.keep_path(stamp, dir, &loc);
            }
        }
        Ok(loc)
    }

    // Where `rel` is, as stat sees it: its directory as resolve has it, but
    // a product named last isn't made. From outside, that is: a stat
    // (ls --color, tab completion) never runs a maker. A listed name is
    // what it was last made as, or, if it's never been made, what its list
    // says it is (a name ending in / is a directory), empty; a name its
    // list hasn't, or last made absent, isn't there. Opening it, or going
    // through it, makes it. A view's (a maker's) stat makes it as ever: what
    // it sees is recorded.
    async fn peek(&self, view: Option<TxId>, rel: &str) -> Result<Loc, Errno> {
        if view.is_some() || rel == CLOCK_DIR || rel.starts_with(".clock/") || rel.is_empty() {
            return self.resolve(view, rel).await;
        }
        if let Some(l) = self.kept(rel) {
            return Ok(l);
        }
        let (dir, name) = match rel.rsplit_once('/') {
            Some((d, n)) => (d, n),
            None => ("", rel),
        };
        let loc = self.resolve(view, dir).await?;
        self.child_as(view, &loc, dir, name, false).await
    }

    // directory `dir`'s makers' names, from their lists, with what each
    // is (empty if they list none)
    async fn listed(
        &self,
        view: Option<TxId>,
        dir: &str,
        makers: &[String],
    ) -> Result<Vec<(FileType, String)>, Errno> {
        let mut all = Vec::new();
        for m in makers {
            all.extend(self.listed_as(view, &maker_key(dir, m), true).await?);
        }
        Ok(all)
    }

    // one maker's (`key`, as maker_key gives it), read by `view` if
    // `record`, else brought up to date on its behalf (waiting as it
    // would: a cycle is still found)
    async fn listed_as(
        &self,
        view: Option<TxId>,
        dir: &str,
        record: bool,
    ) -> Result<Vec<(FileType, String)>, Errno> {
        let u = {
            let mut st = self.lock();
            self.unit(&mut st, Key::List(dir.to_string()))
        };
        if self.bring_as(view, u, record).await? == ABSENT {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(self.unit_dir(u).join(LIST)).map_err(errno)?;
        Ok(text
            .lines()
            .filter(|l| !l.is_empty())
            .map(listed_name)
            .collect())
    }

    // .clock (rest "") or a clock in it (rest "/NAME"): naming a clock
    // makes it, and a view's read of it is recorded like a source's
    async fn clock(&self, view: Option<TxId>, rest: &str) -> Result<Loc, Errno> {
        let dir = self.store.join(CLOCK_DIR);
        if rest.is_empty() {
            return Ok(Loc::new(dir, Owner::System, None, None));
        }
        let name = clock_name(&rest[1..]).ok_or(Errno::ENOENT)?;
        let u = {
            let mut st = self.lock();
            self.unit(&mut st, Key::Clock(name.to_string()))
        };
        self.demand(view, u).await?;
        Ok(Loc::new(dir.join(name), Owner::People, Some(u), None))
    }

    // Whether directory `loc` is computed, and its template if it has one:
    // a directory with a maker or a template, unless it's in a template
    // seen as itself.
    //
    // Kept, as every request asks it of every directory on its path, from
    // the top, and finding the template means reading the directory (with
    // many requests at once, opening and closing directories is most of
    // what they cost: the kernel's table of a process's open files is
    // shared by its threads). A directory's shape changes only with what
    // people do (source_changed and tree_changed forget them all), and a
    // product's directory never changes once it's there; one that isn't
    // there (a product not made yet) isn't kept.
    fn computed(&self, loc: &Loc) -> Result<(bool, Option<String>), Errno> {
        let s = self.shape(loc)?;
        Ok((!s.0.is_empty(), s.1))
    }

    fn shape(&self, loc: &Loc) -> Result<Shape, Errno> {
        if loc.raw {
            return Ok((Vec::new(), None));
        }
        if let Some(s) = self.shapes.read().unwrap().get(&loc.real) {
            return Ok(s.clone());
        }
        let s = (makers_of(&loc.real)?, template_of(&loc.real)?);
        if loc.real.is_dir() {
            self.shapes
                .write()
                .unwrap()
                .insert(loc.real.clone(), s.clone());
        }
        Ok(s)
    }

    // (people changed the tree: see computed)
    fn forget_shapes(&self) {
        self.shapes.write().unwrap().clear();
        self.forget_paths();
    }

    // the instances of directory `dir`'s template, seen by `view`
    async fn names(&self, view: Option<TxId>, dir: &str) -> Result<Vec<String>, Errno> {
        self.names_as(view, dir, true).await
    }

    // ... read by `view` if `record`, else brought up to date on its behalf
    async fn names_as(
        &self,
        view: Option<TxId>,
        dir: &str,
        record: bool,
    ) -> Result<Vec<String>, Errno> {
        let u = {
            let mut st = self.lock();
            self.unit(&mut st, Key::Names(dir.to_string()))
        };
        self.bring_as(view, u, record).await?;
        let text = fs::read_to_string(self.unit_dir(u).join(LIST)).map_err(errno)?;
        Ok(text
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| l.trim_end_matches('/').to_string())
            .collect())
    }

    // the instances of directory `dir`'s template that people made, seen by
    // `view`
    async fn made(&self, view: Option<TxId>, dir: &str) -> Result<Vec<String>, Errno> {
        self.made_as(view, dir, true).await
    }

    // ... read by `view` if `record`, else brought up to date on its behalf
    async fn made_as(
        &self,
        view: Option<TxId>,
        dir: &str,
        record: bool,
    ) -> Result<Vec<String>, Errno> {
        let u = {
            let mut st = self.lock();
            self.unit(&mut st, Key::Made(dir.to_string()))
        };
        self.bring_as(view, u, record).await?;
        Ok(self.lock().made.get(dir).cloned().unwrap_or_default())
    }

    // mkdir `name` in directory `parent`, if it has a template: makes an
    // instance of it, and saves that (None if it has none)
    async fn make_instance(&self, parent: INodeNo, name: &str) -> Option<Result<FileAttr, Errno>> {
        let p = self.node(parent)?;
        let loc = self.resolve(p.view, &p.path).await.ok()?;
        let (_, template) = self.computed(&loc).ok()?;
        let template = template?;
        if !takes_mkdir(&loc.real, &template) {
            return None;
        }
        if p.view.is_some() {
            return Some(Err(Errno::EROFS));
        }
        if !given_name(name) || !fits_template(&template, name) {
            return Some(Err(Errno::EINVAL));
        }
        if self.child(None, &loc, &p.path, name).await.is_ok() {
            return Some(Err(Errno::EEXIST));
        }
        if let Err(e) = self.change_made(&p.path, name, true) {
            return Some(Err(e));
        }
        Some(self.lookup(parent, name).await)
    }

    // rmdir `name` in directory `parent`, if people made it: it's no longer
    // an instance (None if it's not one people made)
    fn unmake_instance(&self, parent: INodeNo, name: &str) -> Option<Result<(), Errno>> {
        let p = self.node(parent)?;
        if !self
            .lock()
            .made
            .get(&p.path)
            .is_some_and(|v| v.iter().any(|n| n == name))
        {
            return None;
        }
        if p.view.is_some() {
            return Some(Err(Errno::EROFS));
        }
        Some(self.change_made(&p.path, name, false))
    }

    // adds `name` to, or removes it from, the instances people made in
    // `dir`, and saves them all
    //
    // The change is on disk before anything sees it: a line appended to
    // MADE, and synced, outside the state's lock (rewriting it all, a
    // megabyte with every run kept, and syncing, under the lock, held every
    // request up at every mkdir: a runner's are thousands).
    fn change_made(&self, dir: &str, name: &str, add: bool) -> Result<(), Errno> {
        let _one = self.made_log.lock().unwrap();
        let line = format!(
            "{}{}\t{}\n",
            if add { "" } else { "-\t" },
            persist::esc(dir),
            persist::esc(name)
        );
        let mut f = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.store.join(MADE))
            .map_err(errno)?;
        io::Write::write_all(&mut f, line.as_bytes())
            .and_then(|()| f.sync_data())
            .map_err(errno)?;
        let mut st = self.lock();
        let v = st.made.entry(dir.to_string()).or_default();
        if add {
            if let Err(i) = v.binary_search_by(|n| n.as_str().cmp(name)) {
                v.insert(i, name.to_string());
            }
        } else {
            v.retain(|n| n != name);
        }
        let u = self.unit(&mut st, Key::Made(dir.to_string()));
        self.bump(&mut st, u, true);
        Ok(())
    }

    // Name `name` in directory `loc` (at `dir`). In a computed directory,
    // its own files come first (and are recorded as read, absent or not,
    // so one made later is seen), then its template's instances, then its
    // maker's names.
    async fn child(
        &self,
        view: Option<TxId>,
        loc: &Loc,
        dir: &str,
        name: &str,
    ) -> Result<Loc, Errno> {
        self.child_as(view, loc, dir, name, true).await
    }

    // ... and, unless `make`, a product as peek sees it, not made
    async fn child_as(
        &self,
        view: Option<TxId>,
        loc: &Loc,
        dir: &str,
        name: &str,
        make: bool,
    ) -> Result<Loc, Errno> {
        if !loc.real.is_dir() {
            return Err(Errno::ENOTDIR);
        }
        let (makers, template) = self.shape(loc)?;
        let templated = template.is_some();
        if let Some(l) = self.own(view, loc, name).await? {
            return Ok(l);
        }
        if !given_name(name) {
            return Err(Errno::ENOENT);
        }
        // (whether it's an instance isn't recorded as read: what reads
        // something in an instance depends on that, not on which other
        // instances there are, so making another, or removing one, leaves
        // it as it is. A listing records them.)
        if let Some(t) = template
            && (self
                .names_as(view, dir, false)
                .await?
                .iter()
                .any(|n| n == name)
                || self
                    .made_as(view, dir, false)
                    .await?
                    .iter()
                    .any(|n| n == name))
        {
            let mut vars = loc.vars.clone();
            vars.push((
                template_var(&t).unwrap_or_default().to_string(),
                name.to_string(),
                join(dir, name),
            ));
            return Ok(Loc {
                real: loc.real.join(&t),
                owner: loc.owner,
                source: None,
                tree: loc.tree.as_ref().map(|r| join(r, &t)),
                vars,
                raw: false,
                pending: None,
            });
        }
        // (the one maker that makes it, if any: only its list says)
        if let Some(m) = maker_for(&makers, name) {
            let mkey = maker_key(dir, m);
            let u = {
                let mut st = self.lock();
                self.unit(&mut st, Key::Child(dir.to_string(), name.to_string()))
            };
            if !make {
                let Some(kind) = self
                    .listed_as(view, &mkey, true)
                    .await?
                    .into_iter()
                    .find(|(_, n)| n == name)
                    .map(|(k, _)| k)
                else {
                    return Err(Errno::ENOENT);
                };
                let last = {
                    let st = self.lock();
                    (st.core.units[u].status, st.core.units[u].version)
                };
                if last == (Status::Done, ABSENT) {
                    return Err(Errno::ENOENT);
                }
                let mut l = Loc::new(self.unit_dir(u).join(name), Owner::Product(u), None, None);
                l.vars = loc.vars.clone();
                if fs::symlink_metadata(&l.real).is_err() {
                    l.pending = Some(kind);
                }
                return Ok(l);
            }
            // (only a listed name is made: one that isn't, such as what a
            // shell or mkdir -p looks up first, isn't there, and its maker
            // isn't asked. A listed name's read of the list isn't
            // recorded: what reads the name depends on it, not on the rest
            // of the list, and a name the list drops is one its maker no
            // longer makes, which its production says. But what's told
            // it isn't there depends on the list: see absent.)
            if !self
                .listed_as(view, &mkey, false)
                .await?
                .iter()
                .any(|(_, n)| n == name)
            {
                self.absent(view, dir, templated, Some(&mkey)).await?;
                return Err(Errno::ENOENT);
            }
            if self.demand(view, u).await? == ABSENT {
                return Err(Errno::ENOENT);
            }
            let mut l = Loc::new(self.unit_dir(u).join(name), Owner::Product(u), None, None);
            l.vars = loc.vars.clone();
            return Ok(l);
        }
        self.absent(view, dir, templated, None).await?;
        Err(Errno::ENOENT)
    }

    // A name that isn't in directory `dir` (a computed one: its template's
    // instances, if it has one, and its maker's list, if it has a maker)
    // is absent as those say, so a view's lookup of it records them as
    // read: when the name is there after all (a new name listed, an
    // instance made), what was told it wasn't is made again. (Not
    // recorded, a production that failed for want of it would read
    // nothing that changes, and be kept failed for good: as runs did,
    // when a project listed a new product, docker_file, they read.)
    async fn absent(
        &self,
        view: Option<TxId>,
        dir: &str,
        template: bool,
        maker: Option<&str>,
    ) -> Result<(), Errno> {
        if view.is_none() {
            return Ok(());
        }
        if template {
            self.names_as(view, dir, true).await?;
            self.made_as(view, dir, true).await?;
        }
        // (the list of the maker that would make it: see maker_key)
        if let Some(k) = maker {
            self.listed_as(view, k, true).await?;
        }
        Ok(())
    }

    // `name` among directory `loc`'s own files (people's, or the product's
    // it's in), if it's there
    async fn own(&self, view: Option<TxId>, loc: &Loc, name: &str) -> Result<Option<Loc>, Errno> {
        let real = loc.real.join(name);
        let (owner, source, tree) = match loc.owner {
            Owner::System => return Err(Errno::ENOENT),
            Owner::Product(u) => (Owner::Product(u), None, None),
            Owner::People => {
                let Some(t) = &loc.tree else {
                    return Err(Errno::ENOENT);
                };
                let tree = join(t, name);
                let u = {
                    let mut st = self.lock();
                    self.unit(&mut st, Key::Source(tree.clone()))
                };
                // (records it, absent or not)
                self.demand(view, u).await?;
                (Owner::People, Some(u), Some(tree))
            }
        };
        if fs::symlink_metadata(&real).is_err() {
            return Ok(None);
        }
        // (a maker's own files are just files: a template among them is
        // one it copies somewhere)
        let raw = loc.raw || template_var(name).is_some() || is_maker(name);
        Ok(Some(Loc {
            real,
            owner,
            source,
            tree,
            vars: loc.vars.clone(),
            raw,
            pending: None,
        }))
    }

    // The makers' process, started if it isn't running. It's started as
    // makers were: by makerfs itself, run again (RUN_MAKER: see main), not
    // forked (a fork's copy would hold makerfs's end of the mount until it
    // ran the program, and the kernel with it, if it waited on the mount:
    // see run_maker), and dies with makerfs. Its directory is an empty one
    // outside the mount, and what it runs is found, at the end, by its
    // MAKERFS_OUT, in the store's tmp/ (see kill_makers).
    fn makers(&self) -> Result<Arc<Makers>, String> {
        let mut m = self.makers.lock().unwrap();
        if let Some(w) = m.as_ref().filter(|w| !w.dead.load(Ordering::SeqCst)) {
            return Ok(w.clone());
        }
        let dir = self.store.join("tmp").join("makers");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut cmd = tokio::process::Command::new("/proc/self/exe");
        cmd.arg(RUN_MAKER)
            .arg(std::process::id().to_string())
            .arg(&dir);
        // (capped: in a scope of its own, whose memory the kernel keeps to
        // the cap, killing the biggest of what's in it if it must (a
        // program a maker ran, as a rule), not whatever it picks of all
        // that's running. And only that: not the scope (OOMPolicy), the
        // makers' process with it)
        if let Some(bytes) = self.memory.get() {
            cmd.args(memory_scope(*bytes));
        }
        let python = self.python.get().map_or(Path::new("python3"), PathBuf::as_path);
        cmd.arg(python)
            .args(["-P", "-c", "import makerfs; makerfs.serve()"])
            // (which store's, for whoever looks: ps)
            .arg(&self.store)
            .env("PYTHONPATH", self.store.join(PY))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("MAKERFS_OUT", dir.join("out"))
            .env("MAKERFS_MOUNT", &self.mount)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("can't start the makers' process: {e}"))?;
        let (lines, mut to_send) = tokio::sync::mpsc::unbounded_channel::<String>();
        let w = Arc::new(Makers {
            lines,
            jobs: Mutex::new(HashMap::new()),
            dead: AtomicBool::new(false),
        });
        let inner = self.me.upgrade().ok_or("going away")?;
        let (mut stdin, stdout, stderr) = (
            child.stdin.take().unwrap(),
            child.stdout.take().unwrap(),
            child.stderr.take().unwrap(),
        );
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Some(mut l) = to_send.recv().await {
                l.push('\n');
                if stdin.write_all(l.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let me = w.clone();
        let store = self.store.clone();
        tokio::spawn(async move {
            let mut r = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(line)) = r.next_line().await {
                me.heard(&inner, &me, &line);
            }
            // (what it was running would go on, where what's asked again
            // runs: killed first. A new process isn't started before die.)
            kill_makers(&store);
            me.die();
            let status = child.wait().await;
            say!(
                "makerfs: the makers' process ended ({})",
                status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|e| e.to_string())
            );
        });
        // (what it says outside any job: a maker that failed to load, say)
        tokio::spawn(async move {
            let mut r = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = r.next_line().await {
                say!("makerfs: makers: {line}");
            }
        });
        say!("makerfs: started the makers' process");
        *m = Some(w.clone());
        Ok(w)
    }

    // The makers' process's call `v`: where a name is, or what's in a
    // directory, read by its transaction (or by none: from outside), made
    // first if need be. The answer, for it.
    async fn answer(&self, v: &Value) -> Value {
        let call = v.get("call").cloned().unwrap_or(Value::Null);
        let view = v.get("tx").and_then(Value::as_u64).map(|t| t as TxId);
        let path = v.get("path").and_then(Value::as_str).unwrap_or("");
        // (a job's own transaction, while it's open: one that ended isn't
        // reading anything)
        if let Some(t) = view
            && !self.lock().core.tx_open(t)
        {
            return json!({"reply": call, "errno": libc::EBADF});
        }
        match v.get("op").and_then(Value::as_str) {
            Some("path") => match self.resolve(view, path).await {
                Ok(loc) => {
                    json!({"reply": call, "real": loc.real, "product": matches!(loc.owner, Owner::Product(_))})
                }
                Err(e) => json!({"reply": call, "errno": outward(e).code()}),
            },
            Some("list") => match self.entries(view, path).await {
                Ok(names) => {
                    json!({"reply": call, "names": names.into_iter().map(|(_, n)| n).collect::<Vec<_>>()})
                }
                Err(e) => json!({"reply": call, "errno": outward(e).code()}),
            },
            _ => json!({"reply": call, "errno": libc::EINVAL}),
        }
    }

    // Runs the maker for `u`, in transaction `t`: whether its output
    // changed, whether it has one, and its new directory if it changed;
    // Err if the maker failed.
    async fn produce(
        &self,
        t: TxId,
        u: UnitId,
        key: &Key,
    ) -> Result<(bool, bool, Option<String>), Failure> {
        // (which maker: a list's and a version's say; a product's is the
        // one its name goes to, found below)
        let (dir, name, verb, which) = match key {
            Key::Child(d, n) => (d.clone(), Some(n.clone()), "produce", None),
            Key::List(k) => {
                let (d, m) = split_maker_key(k);
                (d, None, "list", Some(m))
            }
            Key::Names(d) => (d.clone(), None, "names", Some(MAKER.to_string())),
            Key::Version(k) => {
                let (d, m) = split_maker_key(k);
                (d, None, "version", Some(m))
            }
            Key::Source(_) | Key::Clock(_) | Key::Made(_) => {
                return Err(Failure::maker("a source isn't produced"));
            }
        };
        // (from outside: what's above what's produced is fresh already)
        let at = self.resolve(None, &dir).await.map_err(|e| Failure {
            why: format!("its directory: {e:?}"),
            unwell: e == ABORTED,
        })?;
        // (a template's names are its own maker's to give)
        let mut maker_dir = (at.real.clone(), at.tree.clone().unwrap_or_default());
        // (the maker's directory, as its version's key names it: its tree
        // path, people's; its path in the mount, a product's)
        let mut version_dir = if at.tree.is_some() {
            maker_dir.1.clone()
        } else {
            dir.clone()
        };
        if verb == "names" {
            let tp = template_of(&at.real)
                .map_err(|_| Failure::maker("two templates"))?
                .ok_or_else(|| Failure::maker("no template"))?;
            maker_dir = (at.real.join(&tp), join(&maker_dir.1, &tp));
            version_dir = if at.tree.is_some() {
                maker_dir.1.clone()
            } else {
                join(&dir, &tp)
            };
        }
        // (the directory's makers, as people have them: which takes a
        // name. A template's names are asked of its (maker) alone.)
        let makers = if verb == "names" {
            Vec::new()
        } else {
            self.shape(&at)
                .map_err(|_| Failure::maker("two of its makers' patterns overlap"))?
                .0
        };
        let which = match which {
            Some(m) => m,
            None => {
                let n = name.as_deref().unwrap_or_default();
                maker_for(&makers, n)
                    .ok_or_else(|| Failure::maker("no maker's pattern takes it"))?
                    .to_string()
            }
        };
        let maker = maker_dir.0.join(&which);
        if verb == "version" {
            // (its version reads the maker's files: all of (maker)/)
            self.read_maker(t, &at, &join(&maker_dir.1, &which), &maker);
        } else {
            // (what a production reads of its maker: its version, so an edit
            // that keeps it remakes nothing; see Key::Version)
            self.read_version(t, maker_key(&version_dir, &which))
                .await?;
        }
        // (and, where (maker) makes what no pattern takes, which makers
        // there are: a (maker:PATTERN) added takes its names from it, and
        // what it made of them is made again, by the new one. Its list
        // too, which may no longer have them.)
        if verb != "names"
            && verb != "version"
            && which == MAKER
            && at.owner == Owner::People
            && let Some(tree) = &at.tree
        {
            let mut st = self.lock();
            let s = self.unit(&mut st, Key::Source(join(tree, MAKERS)));
            st.core.read_by(t, s);
        }

        let tmp = self.store.join("tmp").join(t.to_string());
        let out = tmp.join("out");
        let log = Log::new(&self.store, &self.lock().keys[u].clone());
        let err_path = log.path.clone();
        let err = Arc::new(Mutex::new(log));
        let entry = name.clone().unwrap_or_else(|| LIST.to_string());
        // (asked of the makers' process; what it says goes to the
        // production's log, and, a line at a time as it comes, to this process's
        // stderr too: progress, where makerfs runs)
        let vars: serde_json::Map<String, Value> = at
            .vars
            .iter()
            .map(|(k, v, _)| (k.clone(), Value::from(v.as_str())))
            .collect();
        let dirs: serde_json::Map<String, Value> = at
            .vars
            .iter()
            .map(|(k, _, d)| (k.clone(), Value::from(d.as_str())))
            .collect();
        let job = json!({
            "verb": verb, "name": name, "maker": maker, "dir": dir, "tx": t,
            "out": out, "mount": self.mount, "vars": vars, "dirs": dirs,
        });
        // The makers' process ending fails nothing: whatever ended it (the
        // kernel, out of memory, as often as not), it was answering every
        // other request too. They're asked again, of a new one (what each
        // read so far stays recorded, at worst a read too many), but not
        // forever, as one of them may be what ends it: then it's aborted,
        // not failed (recorded as not made, for the next read to try
        // again), as which of them it was can't be told. And not if makerfs
        // is stopping: then it's made by the next run (it never returns, so
        // nothing's recorded).
        let mut asked = 0;
        let r = loop {
            let _ = remove_tree(&tmp);
            fs::create_dir_all(&out).map_err(Failure::machine)?;
            asked += 1;
            if let Some(r) = self.ask(t, &err, &job).await? {
                break r;
            }
            // (a moment: what ended it may be ending makerfs too)
            tokio::time::sleep(Duration::from_millis(300)).await;
            if self.stopping.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            if asked == ASKED_MAX {
                break Err(Failure {
                    why: format!("the makers' process ended {asked} times, making this"),
                    unwell: true,
                });
            }
            say!("makerfs: [{t}] asking again");
        };
        let listed = match r {
            Ok(l) => l,
            Err(f) => {
                let _ = err.lock().unwrap().line(&f.why);
                let _ = remove_tree(&tmp);
                return Err(Failure {
                    why: format!("{} (in {})", f.why, err_path.display()),
                    ..f
                });
            }
        };
        if verb == "version" {
            // (what version() said; none: the files' hash, which any edit
            // changes)
            let text = match listed.first() {
                Some(v) => format!("{v}\n"),
                None => format!("files {:016x}\n", files_hash(&maker)),
            };
            fs::write(out.join(LIST), text).map_err(Failure::machine)?;
        } else if name.is_none() {
            // (a maker lists only what it makes: a name another maker's
            // pattern takes, or its own doesn't, fails its list)
            if verb == "list"
                && let Some(n) = listed
                    .iter()
                    .map(|l| listed_name(l.trim()).1)
                    .find(|n| given_name(n) && maker_for(&makers, n) != Some(which.as_str()))
            {
                let why = match maker_for(&makers, &n) {
                    Some(other) => format!("it lists {n:?}, which {other} makes"),
                    None => format!("it lists {n:?}, which its pattern doesn't take"),
                };
                let _ = err.lock().unwrap().line(&why);
                let _ = remove_tree(&tmp);
                return Err(Failure::maker(format!("{why} (in {})", err_path.display())));
            }
            let mut names: Vec<String> = Vec::new();
            for line in listed {
                let n = line.trim();
                if given_name(&listed_name(n).1) && !names.iter().any(|x| x == n) {
                    names.push(n.to_string());
                }
            }
            // (no names: an empty file, not an empty name)
            let text: String = names.iter().map(|n| format!("{n}\n")).collect();
            fs::write(out.join(LIST), text).map_err(Failure::machine)?;
        }
        // (comparing and moving trees, and removing them: a while, maybe, on
        // this thread, so the others take its tasks meanwhile)
        tokio::task::block_in_place(|| {
            let r = self.keep(u, &out.join(&entry), &entry);
            let _ = remove_tree(&tmp);
            r.map_err(Failure::machine)
        })
    }

    // `t` reads the version of the maker in `dir` (see Key::Version): made
    // first, if need be; its failure is `t`'s too
    async fn read_version(&self, t: TxId, dir: String) -> Result<(), Failure> {
        let u = {
            let mut st = self.lock();
            self.unit(&mut st, Key::Version(dir.clone()))
        };
        match self.demand(Some(t), u).await {
            Ok(_) => Ok(()),
            Err(e) if e == ABORTED => Err(Failure {
                why: "its maker's version was aborted".into(),
                unwell: true,
            }),
            Err(Errno::EDEADLK) => Err(Failure::maker("its maker's version would wait on itself")),
            Err(_) => Err(Failure::maker(format!(
                "its maker's version() failed (see {})",
                log_of(&Key::Version(dir)).unwrap_or_default()
            ))),
        }
    }

    // Asks the makers' process for `job`, of transaction `t`: its answer, or
    // None if the process ended first. Err if it can't be started.
    async fn ask(
        &self,
        t: TxId,
        err: &Arc<Mutex<Log>>,
        job: &Value,
    ) -> Result<Option<Result<Vec<String>, Failure>>, Failure> {
        let w = self.makers().map_err(Failure::machine)?;
        let id = self.next_job.fetch_add(1, Ordering::Relaxed);
        let (done, ended) = tokio::sync::oneshot::channel();
        w.jobs.lock().unwrap().insert(
            id,
            Job {
                t,
                err: err.clone(),
                done,
            },
        );
        if let Some(m) = self.status.lock().unwrap().making.get_mut(&t) {
            (m.programs, m.turns) = (0, 0);
            m.changed();
        }
        let mut job = job.clone();
        job["id"] = json!(id);
        // (it may have ended since, before the job was there for die to drop)
        if !w.send(job) || w.dead.load(Ordering::SeqCst) {
            w.jobs.lock().unwrap().remove(&id);
        }
        Ok(ended.await.ok())
    }

    // Records the maker's own files as read by `t`: all of (maker)/ but
    // what's ignored, or, if a production made the maker, that production.
    fn read_maker(&self, t: TxId, at: &Loc, rel: &str, real: &Path) {
        match at.owner {
            Owner::System => {}
            Owner::Product(p) => self.lock().core.read_by(t, p),
            Owner::People => {
                let mut todo = vec![(rel.to_string(), real.to_path_buf())];
                while let Some((rel, real)) = todo.pop() {
                    let Ok(entries) = fs::read_dir(&real) else {
                        continue;
                    };
                    for e in entries.flatten() {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if ignored(&name) {
                            continue;
                        }
                        let (r, p) = (join(&rel, &name), e.path());
                        if p.is_dir() {
                            todo.push((r, p));
                        } else {
                            let mut st = self.lock();
                            let u = self.unit(&mut st, Key::Source(r));
                            st.core.read_by(t, u);
                        }
                    }
                }
            }
        }
    }

    // Keeps what a production made (`new`, maybe absent) as unit `u`'s
    // `entry`, unless it's the same as what's there: whether it changed,
    // whether it's present, and, if it changed, the directory it's in (its
    // root's, at its path: see keep_at_path).
    fn keep(&self, u: UnitId, new: &Path, entry: &str) -> io::Result<(bool, bool, Option<String>)> {
        let present = fs::symlink_metadata(new).is_ok();
        if same_tree(new, &self.unit_dir(u).join(entry)) {
            return Ok((false, present, None));
        }
        self.keep_at_path(u, new, entry, present)
    }

    // keep's: the product at its path (see DESIGN.md's Persistence,
    // "Products"). The swap's in the intent log first, then done at once
    // (the new where the old was, RENAME_EXCHANGE), the old held till a
    // save covers it; a crash before then is undone at the next start
    // (repair_swaps).
    fn keep_at_path(
        &self,
        u: UnitId,
        new: &Path,
        entry: &str,
        present: bool,
    ) -> io::Result<(bool, bool, Option<String>)> {
        let dir = {
            let st = self.lock();
            let key = st.keys[u].clone();
            self.natural_dir(&st, &key)
        };
        let Some(dir) = dir else {
            return Err(io::Error::other("a product with no place"));
        };
        let place = join(&dir, entry);
        let target = self.store.join(&place);
        let n = self.swap_intent(&place)?;
        fs::create_dir_all(self.store.join(&dir))?;
        // (a directory moved to another parent needs write permission on
        // it: as keep, the new; the old, too)
        let writable = |p: &Path| -> io::Result<Option<u32>> {
            let m = fs::symlink_metadata(p)?;
            let mode = m.mode() & 0o7777;
            if m.is_dir() && mode & 0o200 == 0 {
                fs::set_permissions(p, fs::Permissions::from_mode(mode | 0o200))?;
                return Ok(Some(mode));
            }
            Ok(None)
        };
        let there = fs::symlink_metadata(&target).is_ok();
        // (the old, held till a save that names the new is on disk: so a
        // crash before it can put it back, the state's, repair_swaps)
        let held = self.store.join(crate::filestore::HELD);
        fs::create_dir_all(&held)?;
        let hold = held.join(n.to_string());
        if present {
            let was = writable(new)?;
            if there {
                writable(&target)?;
                exchange(new, &target)?;
                // (the old, where the new was)
                fs::rename(new, &hold)?;
            } else {
                fs::rename(new, &target)?;
            }
            if let Some(mode) = was {
                fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
            }
        } else if there {
            writable(&target)?;
            fs::rename(&target, &hold)?;
        }
        self.lock().swaps.insert(u, (n, place.clone()));
        Ok((true, present, Some(dir)))
    }

    // where `key`'s product is: see filestore::ROOTS
    fn natural_dir(&self, st: &State, key: &Key) -> Option<String> {
        let root = match key {
            Key::Child(d, _) => {
                // (in a product: a maker in a product's, inner/)
                let mut p = d.as_str();
                let mut inner = false;
                while !p.is_empty() {
                    let (up, name) = p.rsplit_once('/').unwrap_or(("", p));
                    if st
                        .ids
                        .get(&Key::Child(up.to_string(), name.to_string()))
                        .is_some_and(|&v| st.dirs[v].is_some())
                    {
                        inner = true;
                        break;
                    }
                    p = up;
                }
                if inner { "inner" } else { "products" }
            }
            _ => "lists",
        };
        crate::filestore::natural(key, root)
    }

    // a swap's in the intent log, synced, before it's done: its number
    fn swap_intent(&self, place: &str) -> io::Result<u64> {
        let mut log = self.swap_log.lock().unwrap();
        if log.0.is_none() {
            log.0 = Some(
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.store.join(SWAPS))?,
            );
        }
        log.1 += 1;
        let n = log.1;
        let f = log.0.as_mut().expect("open");
        io::Write::write_all(f, format!("s\t{n}\t{}\n", persist::esc(place)).as_bytes())?;
        f.sync_data()?;
        Ok(n)
    }

    // What a crash left: each swap the intent log has that no save covered,
    // undone, the latest first (what's there set aside, and what it
    // replaced, held, put back; nothing, if nothing was), so each product is
    // as the state on disk has it. Then the log's empty, and what's held
    // gone. How many.
    fn repair_swaps(&self) -> usize {
        let Ok(text) = fs::read_to_string(self.store.join(SWAPS)) else {
            return 0;
        };
        let mut swapped: Vec<(u64, String)> = Vec::new();
        let mut covered: HashSet<u64> = HashSet::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f[..] {
                ["s", n, place] => {
                    if let Ok(n) = n.parse() {
                        swapped.push((n, persist::unesc(place)));
                    }
                }
                ["c", n] => {
                    if let Ok(n) = n.parse() {
                        covered.insert(n);
                    }
                }
                _ => {}
            }
        }
        let held = self.store.join(crate::filestore::HELD);
        let mut n = 0;
        for (k, place) in swapped.into_iter().rev() {
            if covered.contains(&k) {
                continue;
            }
            let at = self.store.join(&place);
            let _ = set_aside(&self.store, &at);
            let old = held.join(k.to_string());
            if fs::symlink_metadata(&old).is_ok() {
                if let Some(up) = at.parent() {
                    let _ = fs::create_dir_all(up);
                }
                if let Err(e) = fs::rename(&old, &at) {
                    say!("makerfs: repairing {place}: {e}");
                }
            }
            n += 1;
        }
        let _ = fs::write(self.store.join(SWAPS), "");
        let _ = remove_tree(&held);
        n
    }

    fn attr(&self, ino: u64, loc: &Loc) -> Result<FileAttr, Errno> {
        if let Some(kind) = loc.pending {
            // (not made: empty, read-only, and of 1970, which says so in an
            // ls -l; its owner the tree's)
            let root = fs::metadata(&self.tree).map_err(errno)?;
            let dir = kind == FileType::Directory;
            return Ok(FileAttr {
                ino: INodeNo(ino),
                size: 0,
                blocks: 0,
                atime: UNIX_EPOCH,
                mtime: UNIX_EPOCH,
                ctime: UNIX_EPOCH,
                crtime: UNIX_EPOCH,
                kind,
                perm: match kind {
                    FileType::Directory => 0o555,
                    FileType::Symlink => 0o777,
                    _ => 0o444,
                },
                nlink: if dir { 2 } else { 1 },
                uid: root.uid(),
                gid: root.gid(),
                rdev: 0,
                blksize: 4096,
                flags: 0,
            });
        }
        // (a product's link is shown as one: where it points is the
        // maker's business, relative to it; a source's is followed)
        let m = match loc.owner {
            Owner::Product(_) => fs::symlink_metadata(&loc.real),
            _ => fs::metadata(&loc.real),
        }
        .map_err(errno)?;
        let kind = if m.is_dir() {
            FileType::Directory
        } else if m.file_type().is_symlink() {
            FileType::Symlink
        } else {
            FileType::RegularFile
        };
        let mut perm = (m.mode() & 0o7777) as u16;
        // (a directory people make runs in with mkdir is theirs to write)
        let mkdir = m.is_dir()
            && !loc.raw
            && self
                .computed(loc)
                .ok()
                .and_then(|c| c.1)
                .is_some_and(|t| takes_mkdir(&loc.real, &t));
        if mkdir {
            perm |= 0o200;
        } else if loc.owner != Owner::People || !loc.vars.is_empty() {
            perm &= !0o222;
        }
        let time = |s: i64, ns: i64| UNIX_EPOCH + Duration::new(s.max(0) as u64, ns as u32);
        Ok(FileAttr {
            ino: INodeNo(ino),
            size: m.len(),
            blocks: m.blocks(),
            atime: time(m.atime(), m.atime_nsec()),
            mtime: time(m.mtime(), m.mtime_nsec()),
            ctime: time(m.ctime(), m.ctime_nsec()),
            crtime: SystemTime::UNIX_EPOCH,
            kind,
            perm,
            nlink: m.nlink() as u32,
            uid: m.uid(),
            gid: m.gid(),
            rdev: 0,
            blksize: 4096,
            flags: 0,
        })
    }

    // What's being made now, a JSON line per production: its transaction,
    // what it makes, for how long (seconds), what its maker last said and
    // how it describes what it's doing (empty: it hasn't), the
    // transactions it waits on (its maker reading what they're making), and
    // how many requests wait on it.
    fn status_text(&self) -> String {
        // (the moods first, on their own: the status lock isn't held while
        // the state's is taken)
        let moods = {
            let w = self.status.lock().unwrap();
            let latest: Vec<Value> = w
                .sad_latest
                .iter()
                .map(|(what, why)| json!({"what": what, "why": why}))
                .collect();
            (w.happy, w.sad, latest)
        };
        // (and what it's done since mounted, for tools/mstat: not under the
        // state's lock either)
        let counts = self.activity.totals();
        let totals = {
            let st = self.lock();
            let t = &st.tally;
            // (what failed first, of all that's failed: what to see to)
            let first: Vec<Value> = st
                .first_failures()
                .into_iter()
                .take(FIRST_SHOWN)
                .map(|(r, n)| {
                    let key = &st.keys[r];
                    json!({"what": shown(key),
                           "why": st.failures.get(&r).map_or("(failed before makerfs started)", |f| f.why.as_str()),
                           "log": log_of(key).map(|l| self.store.join(l)),
                           "failures": n})
                })
                .collect();
            json!({"hits": t.hits, "made": t.made, "all_hits": t.before_hits + t.hits, "all_made": t.before_made + t.made,
                   "pid": std::process::id(), "store": self.store, "tree": self.tree,
                   "draining": self.draining.load(Ordering::SeqCst),
                   "happy": moods.0, "sad": moods.1, "sad_latest": moods.2,
                   "failed_first": first,
                   "counts": counts, "secs": self.started.elapsed().as_secs_f64(),
                   // (what the kernel has of the mount: see State::nodes)
                   "inodes": st.nodes.len()})
        };
        let s = self.status.lock().unwrap();
        let mut ts: Vec<&TxId> = s.making.keys().collect();
        ts.sort();
        let mut out = format!("{totals}\n");
        for t in ts {
            let m = &s.making[t];
            let mut on: Vec<TxId> = s
                .waits
                .keys()
                .filter(|(by, _)| *by == Some(*t))
                .map(|(_, on)| *on)
                .collect();
            on.sort();
            let waiters: usize = s
                .waits
                .iter()
                .filter(|((_, on), _)| on == t)
                .map(|(_, n)| n)
                .sum();
            let line = json!({"tx": t, "what": m.what, "secs": m.since.elapsed().as_secs_f64(), "said": m.said, "about": m.about,
                              "working": m.working.is_some(), "worked": m.worked().as_secs_f64(),
                              "waits_on": on, "waiters": waiters});
            out.push_str(&line.to_string());
            out.push('\n');
        }
        out
    }

    fn status_attr(&self) -> FileAttr {
        let mut a = self.tx_dir_attr(STATUS_INO);
        a.kind = FileType::RegularFile;
        a.perm = 0o444;
        // (no size of its own: it's made when it's opened, and read
        // directly, so a read past its end ends it. But a splice, as cat's,
        // stops at the size the kernel has: so it says one that's always
        // enough)
        a.size = 1 << 30;
        a.blocks = 0;
        a.nlink = 1;
        a
    }

    // .status, opened: a snapshot of status_text, in a file of its own
    // (unlinked: the handle holds it), read as any other
    fn open_status(&self, flags: i32) -> Result<u64, Errno> {
        if flags & libc::O_ACCMODE != libc::O_RDONLY {
            return Err(Errno::EROFS);
        }
        let p = self.store.join("tmp").join(format!(
            "status.{}",
            self.next_job.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&p, self.status_text()).map_err(errno)?;
        let file = fs::File::open(&p).map_err(errno);
        let _ = fs::remove_file(&p);
        Ok(self.new_handle(file?, None, false))
    }

    fn tx_dir_attr(&self, ino: u64) -> FileAttr {
        let loc = Loc::new(self.tree.clone(), Owner::Product(0), None, None);
        let mut a = self.attr(ino, &loc).expect("the tree's root");
        a.perm = 0o555;
        a
    }

    // a node's location and attributes (the root of a view is the tree's)
    async fn stat(&self, ino: u64, node: &Node) -> Result<(Loc, FileAttr), Errno> {
        let loc = self.peek(node.view, &node.path).await?;
        let attr = self.attr(ino, &loc)?;
        Ok((loc, attr))
    }

    async fn lookup(&self, parent: INodeNo, name: &str) -> Result<FileAttr, Errno> {
        if parent.0 == TX_INO {
            let t: TxId = name.parse().map_err(|_| Errno::ENOENT)?;
            if t >= self.lock().core.txs.len() {
                return Err(Errno::ENOENT);
            }
            let node = Node {
                view: Some(t),
                path: String::new(),
            };
            let ino = {
                let mut st = self.lock();
                self.hand(&mut st, node.clone())
            };
            let r = self.stat(ino, &node).await.map(|x| x.1);
            if r.is_err() {
                self.unhand(&mut self.lock(), ino);
            }
            return r;
        }
        let p = self.node(parent).ok_or(Errno::ENOENT)?;
        if p.view.is_none() && p.path.is_empty() && name == TX_DIR {
            return Ok(self.tx_dir_attr(TX_INO));
        }
        if p.view.is_none() && p.path.is_empty() && name == STATUS {
            return Ok(self.status_attr());
        }
        let node = Node {
            view: p.view,
            path: join(&p.path, name),
        };
        let loc = self.peek(node.view, &node.path).await?;
        let ino = {
            let mut st = self.lock();
            self.hand(&mut st, node)
        };
        let r = self.attr(ino, &loc);
        if r.is_err() {
            self.unhand(&mut self.lock(), ino);
        }
        r
    }

    async fn readdir(&self, ino: INodeNo) -> Result<Vec<(u64, FileType, String)>, Errno> {
        let mut out = vec![
            (ino.0, FileType::Directory, ".".to_string()),
            (ino.0, FileType::Directory, "..".to_string()),
        ];
        if ino.0 == TX_INO {
            let st = self.lock();
            for t in 0..st.core.txs.len() {
                if st.core.tx_open(t) {
                    let i = self.listed_ino(
                        &st,
                        &Node {
                            view: Some(t),
                            path: String::new(),
                        },
                    );
                    out.push((i, FileType::Directory, t.to_string()));
                }
            }
            return Ok(out);
        }
        let node = self.node(ino).ok_or(Errno::ENOENT)?;
        let names = self.entries(node.view, &node.path).await?;
        let st = self.lock();
        for (kind, name) in names {
            let i = self.listed_ino(
                &st,
                &Node {
                    view: node.view,
                    path: join(&node.path, &name),
                },
            );
            out.push((i, kind, name));
        }
        Ok(out)
    }

    // What's in directory `path`, seen by `view`: its own files, then its
    // template's instances, then its maker's names (a name already there
    // hides a later one).
    async fn entries(
        &self,
        view: Option<TxId>,
        path: &str,
    ) -> Result<Vec<(FileType, String)>, Errno> {
        let loc = self.resolve(view, path).await?;
        if !loc.real.is_dir() {
            return Err(Errno::ENOTDIR);
        }
        let mut names: Vec<(FileType, String)> = Vec::new();
        for e in fs::read_dir(&loc.real).map_err(errno)?.flatten() {
            let kind = match e.file_type() {
                Ok(t) if t.is_dir() => FileType::Directory,
                Ok(t) if t.is_symlink() => FileType::Symlink,
                _ => FileType::RegularFile,
            };
            names.push((kind, e.file_name().to_string_lossy().into_owned()));
        }
        let (makers, template) = self.shape(&loc)?;
        if template.is_some() {
            for n in self
                .names(view, path)
                .await?
                .into_iter()
                .chain(self.made(view, path).await?)
            {
                names.push((FileType::Directory, n));
            }
        }
        names.extend(self.listed(view, path, &makers).await?);
        let mut seen = std::collections::HashSet::new();
        names.retain(|(_, n)| seen.insert(n.clone()));
        Ok(names)
    }

    // the directory, from outside, where people may make or remove `name`
    async fn writable_dir(&self, parent: INodeNo, name: &str) -> Result<(String, PathBuf), Errno> {
        let p = self.node(parent).ok_or(Errno::ENOENT)?;
        if p.view.is_some() {
            return Err(Errno::EROFS);
        }
        let loc = self.resolve(None, &p.path).await?;
        // (an instance's files are its template's, for every instance: they
        // change at the template's own path)
        if loc.owner != Owner::People || !loc.vars.is_empty() {
            return Err(Errno::EACCES);
        }
        let real = loc.real.join(name);
        // (in a computed directory, a new name would be people's, not its
        // maker's: only a maker or a template may be made there)
        let (maker, template) = self.computed(&loc)?;
        let ours =
            is_maker(name) || template_var(name).is_some() || fs::symlink_metadata(&real).is_ok();
        if (maker || template.is_some()) && !ours {
            return Err(Errno::EROFS);
        }
        let tree = loc.tree.as_deref().ok_or(Errno::EROFS)?;
        Ok((join(tree, name), real))
    }

    fn new_handle(&self, file: fs::File, source: Option<UnitId>, written: bool) -> u64 {
        let mut st = self.lock();
        let fh = st.next_fh;
        st.next_fh += 1;
        st.handles.insert(
            fh,
            Handle {
                file: Arc::new(file),
                source,
                written,
            },
        );
        fh
    }

    async fn open(&self, ino: INodeNo, flags: i32) -> Result<u64, Errno> {
        let node = self.node(ino).ok_or(Errno::ENOENT)?;
        let loc = self.resolve(node.view, &node.path).await?;
        let acc = flags & libc::O_ACCMODE;
        let write = acc != libc::O_RDONLY;
        if write {
            writable(&node, &loc)?;
        }
        let file = fs::OpenOptions::new()
            .read(acc != libc::O_WRONLY)
            .write(write)
            .append(write && flags & libc::O_APPEND != 0)
            .truncate(write && flags & libc::O_TRUNC != 0)
            .open(&loc.real)
            .map_err(errno)?;
        let truncated = write && flags & libc::O_TRUNC != 0;
        Ok(self.new_handle(file, if write { loc.source } else { None }, truncated))
    }

    async fn create(
        &self,
        parent: INodeNo,
        name: &str,
        mode: u32,
        flags: i32,
    ) -> Result<(FileAttr, u64), Errno> {
        let (rel, real) = self.writable_dir(parent, name).await?;
        let acc = flags & libc::O_ACCMODE;
        let mut o = fs::OpenOptions::new();
        o.read(acc != libc::O_WRONLY).write(true).mode(mode);
        if flags & libc::O_EXCL != 0 {
            o.create_new(true);
        } else {
            o.create(true);
        }
        if flags & libc::O_TRUNC != 0 {
            o.truncate(true);
        }
        let file = o.open(&real).map_err(errno)?;
        self.source_changed(&rel, true);
        let p = self.node(parent).ok_or(Errno::ENOENT)?;
        let node = Node {
            view: p.view,
            path: join(&p.path, name),
        };
        let (ino, u) = {
            let mut st = self.lock();
            let u = self.unit(&mut st, Key::Source(rel.clone()));
            (self.hand(&mut st, node), u)
        };
        let attr = match self.attr(ino, &Loc::new(real, Owner::People, Some(u), Some(rel))) {
            Ok(a) => a,
            Err(e) => {
                self.unhand(&mut self.lock(), ino);
                return Err(e);
            }
        };
        Ok((attr, self.new_handle(file, Some(u), true)))
    }

    // every source at or below `rel` changed (it's gone, or it's new)
    fn tree_changed(&self, rel: &str, present: bool) {
        self.forget_shapes();
        let mut st = self.lock();
        let prefix = format!("{rel}/");
        let mut changed = Vec::new();
        for (k, &u) in st.ids.iter() {
            if let Key::Source(p) = k
                && (p == rel || p.starts_with(&prefix))
            {
                changed.push((
                    u,
                    present && fs::symlink_metadata(self.tree.join(p)).is_ok(),
                ));
            }
        }
        for (u, here) in changed {
            self.bump(&mut st, u, here);
        }
        drop(st);
        if present {
            // the new name, if nothing had asked for it before
            let mut st = self.lock();
            let u = self.unit(&mut st, Key::Source(rel.to_string()));
            self.bump(&mut st, u, true);
        }
        // (a maker made, removed or renamed: its directory's makers too)
        let (d, n) = rel.rsplit_once('/').unwrap_or(("", rel));
        if is_maker(n) {
            let mut st = self.lock();
            let k = Key::Source(join(d, MAKERS));
            if let Some(&u) = st.ids.get(&k) {
                self.bump(&mut st, u, true);
            }
        }
    }
}

// Whether people may write what's at `loc`: not in a view, and not what
// makers make or an instance's files (read-only, as they're shown).
fn writable(node: &Node, loc: &Loc) -> Result<(), Errno> {
    if loc.owner != Owner::People || !loc.vars.is_empty() {
        Err(Errno::EACCES)
    } else if node.view.is_some() {
        Err(Errno::EROFS)
    } else {
        Ok(())
    }
}

macro_rules! reply_or {
    ($reply:expr, $r:expr, $ok:expr) => {
        match $r {
            Ok(v) => $ok(v),
            Err(e) => $reply.error(outward(e)),
        }
    };
}

impl Filesystem for MakerFs {
    // Without parallel dirops the kernel holds a directory's lock for a
    // whole lookup or readdir. A maker that runs while one is pending (its
    // chdir into the mount looks names up in that directory) would then
    // wait on that lock, and the pending request would wait on the maker.
    fn init(&mut self, _req: &Request, config: &mut fuser::KernelConfig) -> io::Result<()> {
        config
            .add_capabilities(fuser::InitFlags::FUSE_PARALLEL_DIROPS)
            .map_err(|_| io::Error::other("the kernel lacks parallel dirops"))?;
        Ok(())
    }

    fn forget(&self, _req: &Request, ino: INodeNo, nlookup: u64) {
        self.0.forgot(&[(ino.0, nlookup)]);
    }

    // (batch_forget's fuser's own: forget, for each; its argument's type
    // isn't public, to take them all at once)

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        if self.refused(parent, Some(name)) {
            return reply.error(Errno::ENOTCONN);
        }
        let name = name.to_string_lossy().into_owned();
        self.bg("lookup", Some((parent.0, true)), move |i| async move {
            reply_or!(reply, i.lookup(parent, &name).await, |a: FileAttr| reply
                .entry(&TTL, &a, Generation(0)))
        });
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        // (never refused: a stat makes nothing, and the kernel asks one of
        // a file opened before, for its size, before reading it)
        self.bg("getattr", Some((ino.0, false)), move |i| async move {
            if ino.0 == TX_INO {
                return reply.attr(&TTL, &i.tx_dir_attr(TX_INO));
            }
            if ino.0 == STATUS_INO {
                return reply.attr(&TTL, &i.status_attr());
            }
            let r = match i.node(ino) {
                Some(n) => i.stat(ino.0, &n).await,
                None => Err(Errno::ENOENT),
            };
            reply_or!(reply, r, |(_, a): (Loc, FileAttr)| reply.attr(&TTL, &a))
        });
    }

    // (what access(2) says, and chdir: by the permissions shown. The rest,
    // such as whose the file is, the open itself finds out)
    fn access(&self, _req: &Request, ino: INodeNo, mask: AccessFlags, reply: ReplyEmpty) {
        if self.refused(ino, None) {
            return reply.error(Errno::ENOTCONN);
        }
        self.bg("access", Some((ino.0, false)), move |i| async move {
            let r = match i.node(ino) {
                _ if ino.0 == TX_INO => Ok(0o555),
                _ if ino.0 == STATUS_INO => Ok(0o444),
                Some(n) => i.stat(ino.0, &n).await.map(|(_, a)| a.perm as i32),
                None => Err(Errno::ENOENT),
            };
            let r = r.and_then(|p| {
                if mask.bits() & 7 & !(p | p >> 3 | p >> 6) == 0 {
                    Ok(())
                } else {
                    Err(Errno::EACCES)
                }
            });
            reply_or!(reply, r, |()| reply.ok())
        });
    }

    fn readlink(&self, _req: &Request, ino: INodeNo, reply: ReplyData) {
        if self.refused(ino, None) {
            return reply.error(Errno::ENOTCONN);
        }
        self.bg("readlink", Some((ino.0, false)), move |i| async move {
            let r = match i.node(ino) {
                Some(n) => i.resolve(n.view, &n.path).await,
                None => Err(Errno::ENOENT),
            };
            let r = r.and_then(|l| fs::read_link(&l.real).map_err(errno));
            reply_or!(reply, r, |p: PathBuf| reply
                .data(p.as_os_str().as_encoded_bytes()))
        });
    }

    fn opendir(&self, _req: &Request, _ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        reply.opened(FileHandle(0), FopenFlags::empty());
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        if self.refused(ino, None) {
            return reply.error(Errno::ENOTCONN);
        }
        self.bg("readdir", Some((ino.0, true)), move |i| async move {
            match i.readdir(ino).await {
                Ok(entries) => {
                    for (k, (e, kind, name)) in entries.iter().enumerate().skip(offset as usize) {
                        if reply.add(INodeNo(*e), (k + 1) as u64, *kind, name) {
                            break;
                        }
                    }
                    reply.ok()
                }
                Err(e) => reply.error(outward(e)),
            }
        });
    }

    fn open(&self, _req: &Request, ino: INodeNo, flags: OpenFlags, reply: ReplyOpen) {
        if self.refused(ino, None) {
            return reply.error(Errno::ENOTCONN);
        }
        if ino.0 == STATUS_INO {
            // (read directly, its size an upper bound: see status_attr; and
            // not seekable, so what seeks to its end, as tail, reads it
            // through instead)
            return reply_or!(reply, self.0.open_status(flags.0), |fh: u64| {
                reply.opened(
                    FileHandle(fh),
                    FopenFlags::FOPEN_DIRECT_IO | FopenFlags::FOPEN_NONSEEKABLE,
                )
            });
        }
        self.bg("open", Some((ino.0, false)), move |i| async move {
            reply_or!(reply, i.open(ino, flags.0).await, |fh: u64| reply
                .opened(FileHandle(fh), FopenFlags::empty()))
        });
    }

    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: u32,
        umask: u32,
        flags: i32,
        reply: ReplyCreate,
    ) {
        if self.refused(parent, Some(name)) {
            return reply.error(Errno::ENOTCONN);
        }
        let name = name.to_string_lossy().into_owned();
        self.bg("create", Some((parent.0, true)), move |i| async move {
            reply_or!(
                reply,
                i.create(parent, &name, mode & !umask, flags).await,
                |(a, fh): (FileAttr, u64)| {
                    reply.created(&TTL, &a, Generation(0), FileHandle(fh), FopenFlags::empty())
                }
            )
        });
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock: Option<LockOwner>,
        reply: ReplyData,
    ) {
        // (answered here, on FUSE's thread, not one of its own)
        let t = Instant::now();
        (|| {
            // (the lock only to find it: a read can take a while, and this is
            // the thread that takes every request)
            let Some(file) = self.0.lock().handles.get(&fh.0).map(|h| h.file.clone()) else {
                return reply.error(Errno::EBADF);
            };
            let mut buf = vec![0u8; size as usize];
            let mut n = 0;
            while n < buf.len() {
                match file.read_at(&mut buf[n..], offset + n as u64) {
                    Ok(0) => break,
                    Ok(k) => n += k,
                    Err(e) => return reply.error(errno(e)),
                }
            }
            crate::activity::Events::add(&self.0.activity.events.read_bytes, n as u64);
            reply.data(&buf[..n]);
        })();
        self.0
            .activity
            .count("read", Some((ino.0, false)), t.elapsed());
    }

    // Where data or a hole is next (SEEK_DATA, SEEK_HOLE: the kernel does
    // the others itself), as the file in the store has them: so what reads
    // in the mount sees a sparse file's holes, and copies it sparse (cp, tar
    // --sparse), not as gigabytes of zeros.
    fn lseek(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: i64,
        whence: i32,
        reply: ReplyLseek,
    ) {
        use std::os::fd::AsRawFd;
        let t = Instant::now();
        (|| {
            if whence != libc::SEEK_DATA && whence != libc::SEEK_HOLE {
                return reply.error(Errno::EINVAL);
            }
            let Some(file) = self.0.lock().handles.get(&fh.0).map(|h| h.file.clone()) else {
                return reply.error(Errno::EBADF);
            };
            // (the store's file's own offset: nothing goes by it, reads and
            // writes giving theirs)
            let r = unsafe { libc::lseek(file.as_raw_fd(), offset as libc::off_t, whence) };
            if r < 0 {
                return reply.error(errno(io::Error::last_os_error()));
            }
            reply.offset(r as i64);
        })();
        self.0
            .activity
            .count("lseek", Some((ino.0, false)), t.elapsed());
    }

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        _wf: WriteFlags,
        _flags: OpenFlags,
        _lock: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        // (answered here, on FUSE's thread, not one of its own)
        let t = Instant::now();
        (|| {
            let mut st = self.0.lock();
            let Some(h) = st.handles.get_mut(&fh.0) else {
                return reply.error(Errno::EBADF);
            };
            match h.file.write_all_at(data, offset) {
                Ok(()) => {
                    crate::activity::Events::add(
                        &self.0.activity.events.written_bytes,
                        data.len() as u64,
                    );
                    h.written = true;
                    reply.written(data.len() as u32)
                }
                Err(e) => reply.error(errno(e)),
            }
        })();
        self.0
            .activity
            .count("write", Some((ino.0, false)), t.elapsed());
    }

    fn flush(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _lock: LockOwner,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn fsync(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn release(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        // (answered here, on FUSE's thread, not one of its own)
        let t = Instant::now();
        {
            let mut st = self.0.lock();
            if let Some(h) = st.handles.remove(&fh.0)
                && let (true, Some(u)) = (h.written, h.source)
            {
                self.0.bump(&mut st, u, true);
            }
            reply.ok();
        };
        self.0
            .activity
            .count("release", Some((ino.0, false)), t.elapsed());
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        mode: Option<u32>,
        _uid: Option<u32>,
        _gid: Option<u32>,
        size: Option<u64>,
        _atime: Option<TimeOrNow>,
        _mtime: Option<TimeOrNow>,
        _ctime: Option<SystemTime>,
        _fh: Option<FileHandle>,
        _crtime: Option<SystemTime>,
        _chgtime: Option<SystemTime>,
        _bkuptime: Option<SystemTime>,
        _flags: Option<fuser::BsdFileFlags>,
        reply: ReplyAttr,
    ) {
        if self.refused(ino, None) {
            return reply.error(Errno::ENOTCONN);
        }
        self.bg("setattr", Some((ino.0, false)), move |i| async move {
            let r: Result<FileAttr, Errno> = async {
                let node = i.node(ino).ok_or(Errno::ENOENT)?;
                let loc = i.resolve(node.view, &node.path).await?;
                writable(&node, &loc)?;
                if let Some(m) = mode {
                    fs::set_permissions(&loc.real, fs::Permissions::from_mode(m & 0o7777))
                        .map_err(errno)?;
                }
                if let Some(s) = size {
                    fs::OpenOptions::new()
                        .write(true)
                        .open(&loc.real)
                        .and_then(|f| f.set_len(s))
                        .map_err(errno)?;
                }
                // (any change counts, `touch` included)
                match loc.source {
                    Some(u) => {
                        let mut st = i.lock();
                        i.bump(&mut st, u, true)
                    }
                    None => i.source_changed(&node.path, true),
                }
                i.attr(ino.0, &loc)
            }
            .await;
            reply_or!(reply, r, |a: FileAttr| reply.attr(&TTL, &a))
        });
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: u32,
        umask: u32,
        reply: ReplyEntry,
    ) {
        if self.refused(parent, Some(name)) {
            return reply.error(Errno::ENOTCONN);
        }
        let name = name.to_string_lossy().into_owned();
        self.bg("mkdir", Some((parent.0, true)), move |i| async move {
            if let Some(r) = i.make_instance(parent, &name).await {
                return reply_or!(reply, r, |a: FileAttr| reply.entry(&TTL, &a, Generation(0)));
            }
            let r: Result<FileAttr, Errno> = async {
                let (rel, real) = i.writable_dir(parent, &name).await?;
                fs::create_dir(&real).map_err(errno)?;
                fs::set_permissions(&real, fs::Permissions::from_mode(mode & !umask & 0o7777))
                    .map_err(errno)?;
                i.tree_changed(&rel, true);
                i.lookup(parent, &name).await
            }
            .await;
            reply_or!(reply, r, |a: FileAttr| reply.entry(&TTL, &a, Generation(0)))
        });
    }

    fn unlink(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        if self.refused(parent, Some(name)) {
            return reply.error(Errno::ENOTCONN);
        }
        let name = name.to_string_lossy().into_owned();
        self.bg("unlink", Some((parent.0, true)), move |i| async move {
            let r = i.writable_dir(parent, &name).await.and_then(|(rel, real)| {
                fs::remove_file(&real).map_err(errno)?;
                i.source_changed(&rel, false);
                Ok(())
            });
            reply_or!(reply, r, |()| reply.ok())
        });
    }

    fn rmdir(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        if self.refused(parent, Some(name)) {
            return reply.error(Errno::ENOTCONN);
        }
        let name = name.to_string_lossy().into_owned();
        self.bg("rmdir", Some((parent.0, true)), move |i| async move {
            if let Some(r) = i.unmake_instance(parent, &name) {
                return reply_or!(reply, r, |()| reply.ok());
            }
            let r = i.writable_dir(parent, &name).await.and_then(|(rel, real)| {
                fs::remove_dir(&real).map_err(errno)?;
                i.tree_changed(&rel, false);
                Ok(())
            });
            reply_or!(reply, r, |()| reply.ok())
        });
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        _flags: RenameFlags,
        reply: ReplyEmpty,
    ) {
        if self.refused(parent, Some(name)) || self.refused(newparent, Some(newname)) {
            return reply.error(Errno::ENOTCONN);
        }
        let (name, newname) = (
            name.to_string_lossy().into_owned(),
            newname.to_string_lossy().into_owned(),
        );
        self.bg("rename", Some((parent.0, true)), move |i| async move {
            let r: Result<(), Errno> = async {
                let (from, from_real) = i.writable_dir(parent, &name).await?;
                let (to, to_real) = i.writable_dir(newparent, &newname).await?;
                fs::rename(&from_real, &to_real).map_err(errno)?;
                i.tree_changed(&from, false);
                i.tree_changed(&to, true);
                Ok(())
            }
            .await;
            reply_or!(reply, r, |()| reply.ok())
        });
    }
}

#[cfg(test)]
mod same_file_tests {
    use super::same_file;
    use std::os::unix::fs::FileExt;

    // a file `len` long, all hole but for `data` at each offset
    fn sparse(p: &std::path::Path, len: u64, data: &[(u64, &[u8])]) {
        let f = std::fs::File::create(p).unwrap();
        f.set_len(len).unwrap();
        for (at, d) in data {
            f.write_all_at(d, *at).unwrap();
        }
    }

    #[test]
    fn sparse_files_are_compared_without_reading_their_holes() {
        let d = std::env::temp_dir().join(format!("makerfs-same-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a"), d.join("b"));
        let len = 5u64 << 30;
        let start = std::time::Instant::now();
        sparse(&a, len, &[(4096 * 3, b"one"), (len - 10, b"end")]);
        sparse(&b, len, &[(4096 * 3, b"one"), (len - 10, b"end")]);
        assert!(same_file(&a, &b, len).unwrap());
        sparse(&b, len, &[(4096 * 3, b"one"), (len - 10, b"enD")]);
        assert!(!same_file(&a, &b, len).unwrap());
        // (the same bytes, but zeros written where the other has a hole)
        sparse(
            &b,
            len,
            &[
                (4096 * 3, b"one"),
                (len - 10, b"end"),
                (1 << 30, &[0u8; 8192]),
            ],
        );
        assert!(same_file(&a, &b, len).unwrap());
        assert!(
            start.elapsed().as_secs() < 5,
            "read the holes: {:?}",
            start.elapsed()
        );
        std::fs::write(&a, b"small").unwrap();
        std::fs::write(&b, b"small").unwrap();
        assert!(same_file(&a, &b, 5).unwrap());
        std::fs::write(&b, b"smalL").unwrap();
        assert!(!same_file(&a, &b, 5).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

#[cfg(test)]
mod pattern_tests {
    use super::{fits_template, template_var};

    #[test]
    fn a_template_name_gives_its_variable() {
        assert_eq!(template_var("<run>"), Some("run"));
        assert_eq!(template_var("<run:999>"), Some("run"));
        assert_eq!(template_var("<team:c+>"), Some("team"));
        assert_eq!(template_var("<Run:999>"), None);
        assert_eq!(template_var("run"), None);
    }

    #[test]
    fn a_bad_pattern_is_no_template() {
        for t in ["<run:>", "<run:*9>", "<run:9**>", "<run:9+*>", "<run:9\\>"] {
            assert_eq!(template_var(t), None, "{t}");
        }
    }

    #[test]
    fn a_name_fits_its_template_whole() {
        let yes = |t: &str, n: &str| assert!(fits_template(t, n), "{n} fits {t}");
        let no = |t: &str, n: &str| assert!(!fits_template(t, n), "{n} doesn't fit {t}");
        yes("<team>", ".git");
        yes("<run:999>", "042");
        no("<run:999>", "42");
        no("<run:999>", "0420");
        yes("<run:9+>", "7");
        yes("<run:9+>", "0420");
        no("<run:9+>", "");
        no("<run:9+>", "abc");
        yes("<x:7>", "7");
        no("<x:7>", "8");
        yes("<x:f+>", "3fa9c0");
        no("<x:f+>", "3FA9C0");
        yes("<x:F+>", "3FA9C0");
        yes("<team:c+>", "red");
        no("<team:c+>", "Red");
        no("<team:c+>", ".git");
        yes("<x:Cc*>", "Red");
        yes("<hw:hw9+>", "hw12");
        no("<hw:hw9+>", "hw");
        no("<hw:hw9+>", "HW1");
        // (literals: escaped, or not a symbol)
        yes("<lab:\\case9>", "case3");
        no("<lab:\\case9>", "cxse3");
        yes("<x:a-9>", "a-3");
        yes("<x:\\9\\+>", "9+");
        yes("<x:\\**>", "***");
        yes("<x:\\**>", "");
        // (longest first, but backtracking: c* leaves the last c's letter)
        yes("<x:c*c9>", "abc1");
        yes("<x:9*9>", "1");
        yes("<x:é+>", "éé");
    }
}

#[cfg(test)]
mod maker_pattern_tests {
    use super::{maker_for, maker_key, overlap, pattern, split_maker_key};

    fn ov(a: &str, b: &str) -> bool {
        overlap(&pattern(a).unwrap(), &pattern(b).unwrap())
    }

    #[test]
    fn overlapping_patterns_are_found() {
        assert!(ov("ccc", "c+"));
        assert!(ov("c+", "ccc"));
        assert!(ov("9*", "99"));
        assert!(ov("f", "9"));
        assert!(ov("F+", "f+"));
        assert!(ov("a9*", "c9"));
        assert!(ov("x*", "x*y*"));
        assert!(ov("7", "9"));
        assert!(!ov("ccc", "99"));
        assert!(!ov("ccc", "cc"));
        assert!(!ov("c+", "C+"));
        assert!(!ov("hw9+", "lab9+"));
        assert!(!ov("9+", "9+c"));
        assert!(ov("a*b", "a*c"));
        assert!(!ov("a*9", "a*C"));
        assert!(!ov("7", "8"));
        assert!(!ov("f+", "g"));
    }

    #[test]
    fn a_name_goes_to_the_maker_whose_pattern_takes_it() {
        let makers: Vec<String> = ["(maker:99)", "(maker:ccc)", "(maker)"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(maker_for(&makers, "abc"), Some("(maker:ccc)"));
        assert_eq!(maker_for(&makers, "42"), Some("(maker:99)"));
        assert_eq!(maker_for(&makers, "ab"), Some("(maker)"));
        assert_eq!(maker_for(&makers, "readme.txt"), Some("(maker)"));
        assert_eq!(maker_for(&makers[..2], "ab"), None);
    }

    #[test]
    fn a_makers_key_names_it() {
        assert_eq!(maker_key("a/b", "(maker)"), "a/b");
        assert_eq!(maker_key("a/b", "(maker:99)"), "a/b/(maker:99)");
        assert_eq!(maker_key("", "(maker:99)"), "(maker:99)");
        for (d, m) in [
            ("a/b", "(maker)"),
            ("a/b", "(maker:99)"),
            ("", "(maker:c+)"),
            ("", "(maker)"),
        ] {
            assert_eq!(
                split_maker_key(&maker_key(d, m)),
                (d.to_string(), m.to_string())
            );
        }
    }
}
