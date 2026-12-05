// The store as files (no git, no SCM): each directory's units, written as
// files at their paths, beside the products and lists:
//
//   (../store.json     the workspace's superblock, beside the store: its
//                      format's version, and where it's mounted: see
//                      main.rs, META)
//   units/DIR/(units)  DIR's units' lines (a line a unit, its name, escaped,
//                      first: see line_of), as the mount has DIR
//   units/(state)      the clock, seq and tree
//   products/, inner/, lists/  the products and lists
//
// written as each save hands it a batch (fs.rs's Saver): a file written
// anew, renamed over the old, then the store synced, so the state on disk
// is a save's, all of it, or the last one's. The files are the state: a
// start reads them, and there's nothing else.
//
// History isn't makerfs's: it's the file system's. On ZFS, a snapshot of
// the store's dataset is instant, costs nothing till what it has changes,
// and is the store at one instant: what a crash then would leave, which
// makerfs starts from (see held/, below). So snapshots, taken as often as
// wanted, are the store's history: browsed as files (.zfs/snapshot/NAME/),
// compared (zfs diff), archived or moved (zfs send), dropped. When, how many,
// and what's kept is a policy, outside makerfs (DESIGN.md has an example).
//
// Each piece is an old idea:
//
// - the files as the state (a file system's own: what's on disk is what
//   there is); the state's files replaced whole, renamed over the old (the
//   atomic rename an editor saves with);
// - history by snapshots (ZFS's, WAFL's: copy-on-write, a snapshot an old
//   root kept), not by commits;
// - a product replaced, the old one held till the state that names the new
//   is on disk (shadow paging: the old page freed once the new's pointer
//   is written); fs.rs's keep_at_path and repair_swaps. So the store at any
//   instant, a crash's or a snapshot's, is one makerfs starts from.

use crate::fs::Key;
use crate::persist::Record;
use crate::verified_core::Status;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;

pub const UNITS: &str = "units";
const UNITS_FILE: &str = "(units)";
const STATE_FILE: &str = "(state)";
pub const HELD: &str = "held";

// the store's state, as its files have it (see read_lazy): the writer's to
// start from
pub struct Index(Lines);

pub fn has_state(store: &Path) -> bool {
    store.join(UNITS).join(STATE_FILE).exists()
}

fn units_file(store: &Path, dir: &str) -> PathBuf {
    store.join(UNITS).join(dir).join(UNITS_FILE)
}

fn state_text(clock: u64, seq: u64, tree: &Path) -> String {
    format!(
        "clock\t{clock}\nseq\t{seq}\ntree\t{}\n",
        crate::persist::esc(&tree.to_string_lossy())
    )
}

fn units_text(units: &BTreeMap<String, String>) -> String {
    units
        .iter()
        .map(|(n, l)| format!("{}\t{l}", crate::persist::esc(n)))
        .collect()
}

// written anew beside it, then renamed over it (not synced: the store is,
// once a batch's are all written)
fn replace(path: &Path, text: &str) -> io::Result<()> {
    if let Some(up) = path.parent() {
        std::fs::create_dir_all(up)?;
    }
    let tmp = path.with_extension("new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

// The store's state, from its files: each directory's units' lines (the
// files under units/), and the clock, seq and tree
fn read(store: &Path) -> Result<(Lines, (u64, u64, PathBuf)), String> {
    let text = std::fs::read_to_string(store.join(UNITS).join(STATE_FILE))
        .map_err(|e| format!("its state: {e}"))?;
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}\t")))
            .map(crate::persist::unesc)
    };
    let num = |name: &str| field(name).and_then(|v| v.parse::<u64>().ok());
    let (Some(clock), Some(seq), Some(tree)) = (num("clock"), num("seq"), field("tree")) else {
        return Err("its state is missing the clock, seq or tree".into());
    };
    let mut dirs = Lines::new();
    let root = store.join(UNITS);
    let mut todo = vec![String::new()];
    while let Some(d) = todo.pop() {
        let at = root.join(&d);
        let entries = std::fs::read_dir(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        for e in entries {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name().to_string_lossy().into_owned();
            if e.file_type().map_err(|e| e.to_string())?.is_dir() {
                todo.push(join(&d, &name));
            } else if name == UNITS_FILE {
                let text = std::fs::read_to_string(e.path()).map_err(|e| e.to_string())?;
                let units: BTreeMap<String, String> = text
                    .lines()
                    .filter_map(|l| l.split_once('\t'))
                    .map(|(n, rest)| (crate::persist::unesc(n), format!("{rest}\n")))
                    .collect();
                if !units.is_empty() {
                    dirs.insert(d.clone(), units);
                }
            }
        }
    }
    Ok((dirs, (clock, seq, PathBuf::from(tree))))
}

// The store's state, to be loaded when touched
pub fn read_lazy(store: &Path) -> Result<(Lazy, Index), String> {
    let started = Instant::now();
    let (dirs, (clock, seq, tree)) = read(store)?;
    say!(
        "makerfs: the store's state, from its files, to be loaded when touched: {} directories, {} units ({:.1}s)",
        dirs.len(),
        dirs.values().map(BTreeMap::len).sum::<usize>(),
        started.elapsed().as_secs_f64()
    );
    Ok((
        Lazy {
            dirs: dirs.clone(),
            clock,
            seq,
            tree,
        },
        Index(dirs),
    ))
}

// The store's state, all of it (to be pruned)
pub fn read_state(store: &Path) -> Result<(crate::persist::Snapshot, Index), String> {
    use crate::verified_core::Dep;
    let (dirs, (clock, seq, tree)) = read(store)?;
    let mut paths: Vec<&String> = dirs.keys().collect();
    paths.sort();
    let mut units = Vec::new();
    let mut number: HashMap<String, usize> = HashMap::new();
    for path in paths {
        for (name, line) in &dirs[path] {
            let (r, reads) = parse_line(path, name, line)?;
            number.insert(join(path, name), units.len());
            units.push((r, reads));
        }
    }
    let mut records = Vec::with_capacity(units.len());
    for (mut r, reads) in units {
        for (label, version) in reads {
            let unit = *number
                .get(&label)
                .ok_or_else(|| format!("a read of {label}, which isn't there"))?;
            r.unit.deps.push(Dep { unit, version });
        }
        records.push(r);
    }
    Ok((
        crate::persist::Snapshot {
            tree,
            clock,
            seq,
            records,
        },
        Index(dirs),
    ))
}

pub struct Writer {
    tx: mpsc::Sender<Batch>,
    thread: std::thread::JoinHandle<()>,
}

struct State {
    store: PathBuf,
    dirs: Lines,
    // each unit's path, by number (what a read names it by)
    labels: Vec<String>,
    state: String,
    batches: u64,
}

impl Writer {
    // the writer of `store`'s state, from `index` (the state as read), or
    // none (a new store): a thread of its own, writing each save's batch
    pub fn start(store: &Path, index: Option<Index>) -> Result<Writer, String> {
        let mut w = State {
            store: store.to_path_buf(),
            dirs: index.map(|Index(d)| d).unwrap_or_default(),
            labels: Vec::new(),
            state: String::new(),
            batches: 0,
        };
        let (tx, rx) = mpsc::channel::<Batch>();
        let thread = std::thread::Builder::new()
            .name("makerfs-state".into())
            .spawn(move || {
                for b in rx {
                    if let Err(e) = w.batch(b) {
                        say!("makerfs: writing the store's state: {e}");
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Writer { tx, thread })
    }

    pub fn send(&self, b: Batch) {
        let _ = self.tx.send(b);
    }

    // what's been sent, written
    pub fn finish(self) {
        drop(self.tx);
        let _ = self.thread.join();
    }
}

impl State {
    fn batch(&mut self, b: Batch) -> io::Result<()> {
        self.batches += 1;
        for (u, r) in &b.changed {
            if self.labels.len() <= *u {
                self.labels.resize(u + 1, String::new());
            }
            let (d, n) = place(&r.key);
            self.labels[*u] = join(&d, &n);
        }
        let mut dirty: HashSet<String> = HashSet::new();
        let mut current: HashMap<String, HashSet<String>> = HashMap::new();
        for (_, r) in &b.changed {
            let (d, n) = place(&r.key);
            let line = line_of(r, &self.labels);
            if b.all {
                current.entry(d.clone()).or_default().insert(n.clone());
            }
            let units = self.dirs.entry(d.clone()).or_default();
            if units.get(&n) != Some(&line) {
                units.insert(n, line);
                dirty.insert(d);
            }
        }
        // (all of them: what's here that isn't among them is gone)
        if b.all {
            for (d, units) in self.dirs.iter_mut() {
                let now = current.get(d);
                let before = units.len();
                units.retain(|n, _| now.is_some_and(|c| c.contains(n)));
                if units.len() != before {
                    dirty.insert(d.clone());
                }
            }
        }
        let state = state_text(b.clock, b.seq, &b.tree);
        let state_changed = state != self.state;
        for d in &dirty {
            let f = units_file(&self.store, d);
            match self.dirs.get(d) {
                Some(units) if !units.is_empty() => replace(&f, &units_text(units))?,
                _ => {
                    let _ = std::fs::remove_file(&f);
                    self.dirs.remove(d);
                }
            }
        }
        if state_changed {
            replace(&self.store.join(UNITS).join(STATE_FILE), &state)?;
            self.state = state;
        }
        // (the state on disk, all of it, before what it no longer needs
        // goes: the old products held, the directories replaced)
        crate::persist::sync_fs(&self.store)?;
        if !b.swaps.is_empty() {
            let text: String = b.swaps.iter().map(|(n, _)| format!("c\t{n}\n")).collect();
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.store.join("swaps"))
                .and_then(|mut f| f.write_all(text.as_bytes()));
            for (n, _) in &b.swaps {
                let _ = crate::fs::remove_tree(&self.store.join(HELD).join(n.to_string()));
            }
        }
        for d in &b.garbage {
            let _ = crate::fs::remove_tree(&self.store.join(d));
        }
        Ok(())
    }
}

// The state's lines, and where products are.

// what changed in a save: the units it wrote, by number; or, `all`, every
// unit there is (the first, at a start: the files have what it had, and
// what's the same is left as it is)
pub struct Batch {
    pub changed: Vec<(usize, Record)>,
    pub all: bool,
    // the store's clock and seq, and its tree: the state's own (the root's
    // `(maker)/makerfs/state`)
    pub clock: u64,
    pub seq: u64,
    pub tree: PathBuf,
    // product directories replaced: deleted once the state on disk no
    // longer names them (till then, it does)
    pub garbage: Vec<String>,
    // the swaps of products at their paths (fs.rs's keep_at_path) this
    // batch's state has: covered, in the intent log, once it's on disk
    pub swaps: Vec<(u64, String)>,
}

// Where products are, in the store, at their paths (see DESIGN.md's
// "Products at their paths"): a product at products/DIR/NAME,
// or, if DIR's in a product (a maker in a product), inner/DIR/NAME, so no
// product's files are another's; a list at lists/DIR/(list)/.list, and a
// template's instances at lists/DIR/(instances)/.list. A line says which
// root (all the rest is its path); a store's before, a u<unit>.<seq>
// directory each.
pub const ROOTS: [&str; 3] = ["products", "inner", "lists"];

// the directory of `key`'s product, under `root` (see ROOTS)
pub fn natural(key: &Key, root: &str) -> Option<String> {
    match key {
        Key::Child(d, _) => Some(join(root, d)),
        Key::List(d) => Some(join(&join("lists", d), "(list)")),
        Key::Names(d) => Some(join(&join("lists", d), "(instances)")),
        Key::Version(d) => Some(join(&join("lists", d), "(version)")),
        _ => None,
    }
}

// a product's directory, as its line has it: its root, if it's at its
// path; else the directory itself
fn marker(dir: Option<&str>) -> &str {
    match dir {
        None => "-",
        Some(d) => ROOTS
            .iter()
            .find(|r| d == **r || d.starts_with(&format!("{r}/")))
            .copied()
            .unwrap_or(d),
    }
}

// a name in a read set, as a line has it: escaped as the state escapes
// (persist.rs's esc), and its , and @ too, which separate reads and their
// versions
fn label_text(l: &str) -> String {
    crate::persist::esc(l)
        .replace(',', "%2C")
        .replace('@', "%40")
}

fn label_of(t: &str) -> String {
    crate::persist::unesc(&t.replace("%2C", ",").replace("%40", "@"))
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn parent(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

// where a unit goes: its directory, and its name there (a product's, its
// own; a directory's lists, in parentheses, which no product's name is)
pub fn place(key: &Key) -> (String, String) {
    match key {
        Key::Child(d, n) => (d.clone(), n.clone()),
        Key::List(d) => (d.clone(), "(list)".into()),
        Key::Names(d) => (d.clone(), "(instances)".into()),
        Key::Made(d) => (d.clone(), "(mkdir)".into()),
        // (a source's, too: one a lookup recorded, as the tree had it, may
        // have a product's name)
        Key::Source(p) => {
            let (d, n) = parent(p);
            (d.to_string(), format!("{n} (source)"))
        }
        Key::Clock(n) => (String::new(), format!("(clock {n})")),
        Key::Version(d) => (d.clone(), "(version)".into()),
    }
}

// a unit's line in its directory's units file, its reads named by
// `labels`, each unit's path by its number
pub fn line_of(r: &Record, labels: &[String]) -> String {
    {
        let kind = match r.key {
            Key::Source(_) => "source",
            Key::Child(..) => "product",
            Key::List(_) => "list",
            Key::Names(_) => "instances",
            Key::Made(_) => "mkdir",
            Key::Clock(_) => "clock",
            Key::Version(_) => "version",
        };
        let status = match r.unit.status {
            Status::Done => "done",
            Status::Failed => "failed",
            _ => "not made",
        };
        let reads: Vec<String> = r
            .unit
            .deps
            .iter()
            .map(|d| {
                format!(
                    "{}@{}",
                    label_text(labels.get(d.unit).map_or("?", |l| l.as_str())),
                    d.version
                )
            })
            .collect();
        // (and a source's fingerprint: how a start tells it was edited)
        format!(
            "{kind}\t{}\t{status}\t{}\t{}\t{}\n",
            r.unit.version,
            marker(r.dir.as_deref()),
            crate::persist::fp_text(&r.fp),
            reads.join(",")
        )
    }
}

// A unit's line, in its directory `dir`, as `name` there (see line_of):
// the unit (what it read left out), and what it read, by name, with the
// versions it read.
pub fn parse_line(
    dir: &str,
    name: &str,
    line: &str,
) -> Result<(crate::persist::Record, Vec<(String, u64)>), String> {
    use crate::verified_core::{Kind as UnitKind, Unit};
    let garbled = || format!("{dir}: {name}: a line that's garbled");
    let f: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
    let [kind, version, status, pd, fp, reads] = f[..] else {
        return Err(garbled());
    };
    let key = key_of(dir, name)
        .filter(|k| kind_of(k) == kind)
        .ok_or_else(garbled)?;
    let unit_kind = match kind {
        "source" | "mkdir" | "clock" => UnitKind::Source,
        _ => UnitKind::Product,
    };
    let status = match status {
        "done" => Status::Done,
        "failed" => Status::Failed,
        _ => Status::Missing,
    };
    let mut read = Vec::new();
    for r in reads.split(',').filter(|x| !x.is_empty()) {
        let (label, version) = r.rsplit_once('@').ok_or_else(garbled)?;
        read.push((label_of(label), version.parse().map_err(|_| garbled())?));
    }
    Ok((
        crate::persist::Record {
            key,
            unit: Unit {
                kind: unit_kind,
                version: version.parse().map_err(|_| garbled())?,
                status,
                deps: Vec::new(),
                verified_at: 0,
            },
            dir: match pd {
                "-" => None,
                p if ROOTS.contains(&p) => natural(&key_of(dir, name).ok_or_else(garbled)?, p),
                p => Some(p.to_string()),
            },
            fp: crate::persist::parse_fp(fp).ok_or_else(garbled)?,
        },
        read,
    ))
}

// a unit's kind, as its line has it
fn kind_of(key: &Key) -> &'static str {
    match key {
        Key::Source(_) => "source",
        Key::Child(..) => "product",
        Key::List(_) => "list",
        Key::Names(_) => "instances",
        Key::Made(_) => "mkdir",
        Key::Clock(_) => "clock",
        Key::Version(_) => "version",
    }
}

// The unit named `name` in directory `dir` (as place names them: a
// directory's lists in parentheses, a source's name with " (source)", a
// clock's "(clock NAME)"; a product's, its own).
pub fn key_of(dir: &str, name: &str) -> Option<Key> {
    let d = dir.to_string();
    Some(match name {
        "(list)" => Key::List(d),
        "(instances)" => Key::Names(d),
        "(mkdir)" => Key::Made(d),
        "(version)" => Key::Version(d),
        _ => {
            if let Some(n) = name
                .strip_prefix("(clock ")
                .and_then(|n| n.strip_suffix(')'))
            {
                Key::Clock(n.to_string())
            } else if let Some(n) = name.strip_suffix(" (source)") {
                Key::Source(join(dir, n))
            } else {
                Key::Child(d, name.to_string())
            }
        }
    })
}

// the unit a read names (its directory and its name there)
pub fn key_of_label(label: &str) -> Option<Key> {
    let (d, n) = parent(label);
    key_of(d, n)
}

// the directory a unit's line is in
pub fn dir_of(key: &Key) -> String {
    place(key).0
}

// The store's units, not loaded yet (loaded when touched: see fs.rs's
// load_dirs): each directory's lines, by name, as its units file has them,
// and the clock and seq.
pub struct Lazy {
    pub dirs: HashMap<String, BTreeMap<String, String>>,
    pub clock: u64,
    pub seq: u64,
    pub tree: PathBuf,
}

impl Lazy {
    pub fn product_dirs(&self) -> Vec<String> {
        self.dirs
            .values()
            .flat_map(|units| units.values())
            .filter_map(|l| {
                l.split('\t')
                    .nth(3)
                    .filter(|d| *d != "-")
                    .map(str::to_string)
            })
            .collect()
    }
}

// each directory's units' lines, by directory, then name
pub type Lines = HashMap<String, BTreeMap<String, String>>;
