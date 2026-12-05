// What a run leaves for the next: the units, their versions and read sets,
// where their products are, and what each source looked like when its
// version was given. See DESIGN.md, "Persistence".
//
// (The snapshot was a text file, a line a unit; now the store's units are
// files, filestore.rs's: what's here is what they and fs.rs share.)

use crate::fs::Key;
use crate::verified_core::{Status, Unit};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

// What a source looked like. For a file, `hash` is its contents' hash,
// once known: it's computed when the snapshot is written, and only if the
// file still looks as it did when its version was given.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Fp {
    Absent,
    Dir,
    Link(u64),
    File {
        size: u64,
        mtime: i64,
        ctime: i64,
        ino: u64,
        mode: u32,
        hash: Option<u64>,
    },
    // changed since its version was given, behind the file system's back
    Unknown,
}

// FNV-1a: not cryptographic, but a change it misses is one in 2^64
fn fnv(h: u64, bytes: &[u8]) -> u64 {
    let mut h = h;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
const FNV_START: u64 = 0xcbf29ce484222325;

pub fn hash_file(p: &Path) -> io::Result<u64> {
    let mut f = fs::File::open(p)?;
    let mut buf = vec![0u8; 1 << 16];
    let mut h = FNV_START;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(h);
        }
        h = fnv(h, &buf[..n]);
    }
}

// what `p` looks like, cheaply (a file's hash isn't computed)
pub fn stat_fp(p: &Path) -> Fp {
    // (DIR/(makers), no file: which makers DIR has, by name; see fs's
    // MAKERS)
    if p.file_name().is_some_and(|n| n == crate::fs::MAKERS)
        && let Some(d) = p.parent()
    {
        let mut makers: Vec<String> = fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| crate::fs::is_maker(n))
            .collect();
        makers.sort();
        return names_fp(&makers);
    }
    let Ok(m) = fs::symlink_metadata(p) else {
        return Fp::Absent;
    };
    if m.is_dir() {
        Fp::Dir
    } else if m.file_type().is_symlink() {
        // where it points, and, if that's a file, how that file looks: a
        // link to a file elsewhere (a config file, say) changes when that
        // file does, as seen at the next mount
        match fs::read_link(p) {
            Ok(t) => {
                let mut h = fnv(FNV_START, t.as_os_str().as_encoded_bytes());
                if let Some(f) = fs::metadata(p).ok().filter(|f| f.is_file()) {
                    for x in [
                        f.len() as i64,
                        f.mtime(),
                        f.mtime_nsec(),
                        f.ctime(),
                        f.ctime_nsec(),
                        f.ino() as i64,
                    ] {
                        h = fnv(h, &x.to_le_bytes());
                    }
                }
                Fp::Link(h)
            }
            Err(_) => Fp::Unknown,
        }
    } else {
        Fp::File {
            size: m.len(),
            mtime: m.mtime() * 1_000_000_000 + m.mtime_nsec(),
            ctime: m.ctime() * 1_000_000_000 + m.ctime_nsec(),
            ino: m.ino(),
            mode: m.mode() & 0o7777,
            hash: None,
        }
    }
}

// a fingerprint of instances people made (see fs's Key::Made): their names
pub fn names_fp(names: &[String]) -> Fp {
    let mut h = FNV_START;
    for n in names {
        h = fnv(fnv(h, n.as_bytes()), b"\n");
    }
    Fp::Link(h)
}

// whether two fingerprints agree on everything but a file's hash
pub fn same_stat(a: &Fp, b: &Fp) -> bool {
    match (a, b) {
        (
            Fp::File {
                size,
                mtime,
                ctime,
                ino,
                mode,
                ..
            },
            Fp::File {
                size: s,
                mtime: m,
                ctime: c,
                ino: i,
                mode: o,
                ..
            },
        ) => size == s && mtime == m && ctime == c && ino == i && mode == o,
        (Fp::Unknown, _) | (_, Fp::Unknown) => false,
        _ => a == b,
    }
}

// Whether the source at `p`, fingerprinted `saved` when its version was
// given, is the same now: the new fingerprint to keep if so.
pub fn unchanged(p: &Path, saved: &Fp) -> Option<Fp> {
    let now = stat_fp(p);
    if same_stat(&now, saved) {
        return Some(saved.clone());
    }
    match (&now, saved) {
        // (touched, checked out again, copied back: the same bytes)
        (
            Fp::File { size, mode, .. },
            Fp::File {
                size: s,
                mode: o,
                hash: Some(h),
                ..
            },
        ) if size == s && mode == o => {
            let h2 = hash_file(p).ok()?;
            if h2 != *h {
                return None;
            }
            match now {
                Fp::File {
                    size,
                    mtime,
                    ctime,
                    ino,
                    mode,
                    ..
                } => Some(Fp::File {
                    size,
                    mtime,
                    ctime,
                    ino,
                    mode,
                    hash: Some(h2),
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

// a saved unit
#[derive(Clone)]
pub struct Record {
    pub key: Key,
    pub unit: Unit,
    // its product's directory in the store
    pub dir: Option<String>,
    // a source's fingerprint
    pub fp: Option<Fp>,
}

pub struct Snapshot {
    pub tree: PathBuf,
    pub clock: u64,
    pub seq: u64,
    pub records: Vec<Record>,
}

pub fn esc(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\t', "%09")
        .replace('\n', "%0A")
}

pub fn unesc(s: &str) -> String {
    s.replace("%0A", "\n")
        .replace("%09", "\t")
        .replace("%25", "%")
}

pub fn fp_text(fp: &Option<Fp>) -> String {
    match fp {
        None => "-".into(),
        Some(Fp::Absent) => "a".into(),
        Some(Fp::Dir) => "d".into(),
        Some(Fp::Unknown) => "?".into(),
        Some(Fp::Link(h)) => format!("l{h:x}"),
        Some(Fp::File {
            size,
            mtime,
            ctime,
            ino,
            mode,
            hash,
        }) => {
            let h = hash.map(|h| format!("{h:x}")).unwrap_or_else(|| "?".into());
            format!("f{size},{mtime},{ctime},{ino},{mode:o},{h}")
        }
    }
}

pub fn parse_fp(s: &str) -> Option<Option<Fp>> {
    Some(Some(match s {
        "-" => return Some(None),
        "a" => Fp::Absent,
        "d" => Fp::Dir,
        "?" => Fp::Unknown,
        _ if s.starts_with('l') => Fp::Link(u64::from_str_radix(&s[1..], 16).ok()?),
        _ if s.starts_with('f') => {
            let v: Vec<&str> = s[1..].split(',').collect();
            if v.len() != 6 {
                return None;
            }
            Fp::File {
                size: v[0].parse().ok()?,
                mtime: v[1].parse().ok()?,
                ctime: v[2].parse().ok()?,
                ino: v[3].parse().ok()?,
                mode: u32::from_str_radix(v[4], 8).ok()?,
                hash: if v[5] == "?" {
                    None
                } else {
                    Some(u64::from_str_radix(v[5], 16).ok()?)
                },
            }
        }
        _ => return None,
    }))
}

// a unit's line, in a form of its own (to tell, by its hash, whether it's
// changed since it was last saved)
pub fn record_line(r: &Record) -> String {
    record_text(r)
}

fn record_text(r: &Record) -> String {
    let (tag, a, b) = match &r.key {
        Key::Source(p) => ("s", p.as_str(), ""),
        Key::Child(d, n) => ("c", d.as_str(), n.as_str()),
        Key::List(d) => ("l", d.as_str(), ""),
        Key::Names(d) => ("n", d.as_str(), ""),
        Key::Made(d) => ("m", d.as_str(), ""),
        Key::Clock(n) => ("k", n.as_str(), ""),
        Key::Version(d) => ("v", d.as_str(), ""),
    };
    let status = match r.unit.status {
        Status::Done => "D",
        Status::Failed => "F",
        // (a production in progress is redone next run)
        Status::Missing | Status::Producing(_) => "M",
    };
    let deps: Vec<String> = r
        .unit
        .deps
        .iter()
        .map(|d| format!("{}:{}", d.unit, d.version))
        .collect();
    format!(
        "u\t{tag}\t{}\t{}\t{}\t{status}\t{}\t{}\t{}\n",
        esc(a),
        esc(b),
        r.unit.version,
        r.dir.as_deref().unwrap_or("-"),
        fp_text(&r.fp),
        deps.join(",")
    )
}

// writes `bytes` to `path`, atomically and durably: after a crash, even of
// the machine, `path` holds either them or what it held before
pub fn write_durably(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("new");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

// flushes everything written to the file system `dir` is on to disk
pub fn sync_fs(dir: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let d = fs::File::open(dir)?;
    if unsafe { libc::syncfs(d.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
