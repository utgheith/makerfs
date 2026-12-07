// makerfs [OPTIONS] [WORKSPACE]:
// serves WORKSPACE/tree (the tree, or a link to it) at WORKSPACE/mount,
// with what's produced kept in WORKSPACE/store, and reused by the next
// run; the log (stderr) goes to WORKSPACE/log. WORKSPACE is ./workspace
// unless it's given (see META, below, for all that's in it). OPTIONS are
// --clean, --prune (the store's units no listing reaches dropped, at the
// start: see prune.rs), --refresh CLOCK (any number of them),
// --refresh-all, --retry-failed (every failure kept made again when it's
// next asked, and what read it: for what makerfs can't see was fixed) and
// --memory SIZE: the most memory the makers, and all they run, may use
// together (SIZE in bytes, or with K, M, G or T; none for no cap),
// three quarters of the machine's unless it's given; and --python PYTHON:
// the makers' Python (python3, on the PATH, unless it's given; a venv's
// bin/python, say). See DESIGN.md.

// eprintln!, but a line that can't be written (stderr's disk is full,
// say) is dropped: eprintln! panics then, and a request that panics
// leaves what it was producing unfinished, and whatever waits for it
// waiting forever. (A whole line in one write, too: eprintln! writes it a
// piece at a time.)
macro_rules! say {
    ($($t:tt)*) => {{
        let line = format!("{}\n", format_args!($($t)*));
        let _ = std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes());
    }};
}

mod activity;
mod fs;
// (the store's state, as files)
mod filestore;
// (the formats makerfs shares, store.json's: generated from schema/formats.scala)
mod formats;
mod persist;
mod prune;
// (verified_core.rs is in the subset of Rust Verus checks: `i = i + 1`, `len() > 0`
// and an `if` in an `if`, not `+=`, `is_empty` or let chains)
#[allow(clippy::assign_op_pattern, clippy::len_zero, clippy::collapsible_if)]
mod verified_core;

use std::path::{Path, PathBuf};

// What makerfs is given: a workspace, WORKSPACE, a directory of
//
//   store.json  its superblock (as a file system's), {"mount_path": PATH,
//               "version": [MAJOR, MINOR]}: see below, and
//               schema/formats.scala (Store), its format
//   tree        the tree it mounts: a directory, or a link to one
//               (ln -s ~/src/grader/template WORKSPACE/tree), the one thing in it
//               that's put there by hand
//   mount       where it's mounted (a link to it, elsewhere, for it there)
//   store       the store: the products, their units and logs (see
//               filestore.rs)
//   log         makerfs's log
//   lock        held while a makerfs uses it (see lock_workspace)
//
// all but tree made by makerfs, so all a program's given (makerfs, the
// tools) is WORKSPACE. In store.json, version is that of the workspace's
// format (its layout, and the store's files); mount_path, where it's
// mounted, absolute, while it is, else null: set once it's mounted, null
// again once it's unmounted (as a clean shut down's mark, a file system's
// dirty bit: a path at the start is a run that didn't end so, a crash,
// say). It's what says a directory is a workspace (so clearing its store,
// with --clean, is safe). A makerfs uses a workspace of its own major
// version, whatever its minor (a minor's change is one an older makerfs of
// the major can read: say, what it doesn't use); one of another major, or
// none, it refuses: --clean starts it over. Bump the major when the format
// changes so an older makerfs couldn't read it, the minor when it changes
// so it could.
const META: &str = "store.json";
// (2.0: the workspace's layout, store.json in it, not the store; 1.1:
// mount_path). tools/mzfs writes a new workspace's too: it changes with this.
const VERSION: (i64, i64) = (2, 0);
const W_TREE: &str = "tree";
const W_MOUNT: &str = "mount";
const W_STORE: &str = "store";
const W_LOG: &str = "log";
const W_LOCK: &str = "lock";
// (an older makerfs's workspace: its store in s/, with its store.json, or,
// before that, its .makerfs-store, which this one can't read)
const OLD_STORE: &str = "s";
const OLD_MARK: &str = ".makerfs-store";

// from here on, what makerfs says (its makers' too, as it says it) goes to
// the end of `log`, after what earlier runs said (one that crashed, say)
fn log_to(log: &Path) {
    use std::os::fd::AsRawFd;
    let f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(log)
        .unwrap_or_else(|e| {
            say!("makerfs: {}: {e}", log.display());
            std::process::exit(2)
        });
    say!("makerfs: logging to {}", log.display());
    if unsafe { libc::dup2(f.as_raw_fd(), 2) } < 0 {
        say!(
            "makerfs: logging to {}: {}",
            log.display(),
            std::io::Error::last_os_error()
        );
        std::process::exit(2)
    }
}

// Why a mount may have failed, as far as can be told: what to see to.
// Not root, makerfs mounts by fusermount3, the first on the PATH, which
// can mount only setuid root (Homebrew's libfuse's isn't, and comes first
// with Homebrew's PATH). And where AppArmor is, its fusermount3 profile
// mounts only below some directories ($HOME, /tmp, /mnt, /media, ...): it
// refuses the rest with "Permission denied", saying so in the kernel's log.
fn mount_hint(e: &std::io::Error) -> String {
    use std::os::unix::fs::MetadataExt;
    if unsafe { libc::geteuid() } == 0 {
        return String::new();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|d| d.join("fusermount3"))
        .find(|f| f.is_file());
    match found.as_ref().map(|f| (f, std::fs::metadata(f))) {
        None => {
            return " (no fusermount3 on the PATH: it's fuse3's, setuid root)".to_string();
        }
        Some((f, Ok(m))) if m.uid() != 0 || m.mode() & 0o4000 == 0 => {
            return format!(
                " (the fusermount3 first on the PATH, {}, isn't setuid root, so it can't mount as you: Homebrew's libfuse's, say. Put the system's first: ln -s /usr/bin/fusermount3 ~/.local/bin/, with ~/.local/bin before Homebrew's)",
                f.display()
            );
        }
        _ => {}
    }
    // (fusermount3's own failure comes as its message)
    if (e.kind() == std::io::ErrorKind::PermissionDenied
        || e.to_string().contains("Permission denied"))
        && std::path::Path::new("/sys/kernel/security/apparmor").exists()
    {
        return " (AppArmor's fusermount3 profile may not let it mount here: journalctl -k says, if it's that; a mount point under $HOME or /tmp is allowed)".to_string();
    }
    String::new()
}

// Whether makerfs is mounted at `mount` (its own, then: one at a time).
fn mounted(mount: &Path) -> bool {
    let Ok(t) = std::fs::read_to_string("/proc/self/mounts") else {
        return false;
    };
    // (a space in the path is written \040)
    let at = mount.to_string_lossy().replace(' ', "\\040");
    t.lines().any(|l| {
        let f: Vec<&str> = l.split(' ').collect();
        f.len() > 2 && f[0] == "makerfs" && f[1] == at && f[2].starts_with("fuse")
    })
}

// The mount, if it's still there once the session's gone, detached: what
// fuser does as root is a plain umount, which fails while anything has a
// file open in it, or its directory (the makers' programs, killed only
// after this: see main), and leaves it. (Not as root, it goes through
// fusermount3 -u, which detaches it: as here.)
fn detach(mount: &Path) {
    if !mounted(mount) {
        return;
    }
    let Ok(c) = std::ffi::CString::new(mount.as_os_str().as_encoded_bytes()) else {
        return;
    };
    if unsafe { libc::umount2(c.as_ptr(), libc::MNT_DETACH) } == 0 {
        say!("makerfs: detached {}, which was busy", mount.display());
    } else {
        say!(
            "makerfs: {} is still mounted: {}",
            mount.display(),
            std::io::Error::last_os_error()
        );
    }
}

// makerfs's options that take a value, and those that don't
const VALUED: [&str; 3] = ["--refresh", "--memory", "--python"];
const FLAGS: [&str; 4] = ["--clean", "--prune", "--refresh-all", "--retry-failed"];
// (what's given by place, as the settings name it)
const PLACED: [&str; 1] = ["workspace"];
// every setting's default, beside makerfs; this directory's own
const SETTINGS: &str = "makerfs.toml";
const LOCAL: &str = "local.toml";

// makerfs's settings, in four layers, each over the ones before it (as the
// tools take theirs: tools/mconfig.py):
//
//   1. makerfs.toml beside makerfs (built: target/PROFILE/, copied there by
//      build.rs; installed: PREFIX/bin): every setting, with its value.
//      makerfs has none of its own: one missing there, or one there that
//      isn't makerfs's, is an error.
//   2. ./local.toml, its [makerfs] table. Its tables are the programs'
//      (formats::TOOLS), and no other.
//   3. The environment: makerfs.KEY=VALUE.
//   4. The command line, its WORKSPACE too.
//
// A key is an option's name (refresh-all), or workspace; a value is of the type makerfs.toml's is. In the environment, it's
// as TOML writes it (true, ["a", "b"]), but a string's as it is (no
// quotes), and an array may be one string alone. "" is a setting not set.
// Relative paths are from where makerfs is run. They're
// schema/formats.scala's Makerfs (makerfs.toml's generated from it).
fn settings(line: Vec<String>) -> formats::Makerfs {
    let here = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(SETTINGS)))
        .unwrap_or_else(|| PathBuf::from(SETTINGS));
    let fail = |why: String| -> ! {
        say!("makerfs: {why}");
        std::process::exit(2)
    };
    let read = |file: &Path| -> toml::Table {
        let text = std::fs::read_to_string(file)
            .unwrap_or_else(|e| fail(format!("{}: {e}", file.display())));
        text.parse().unwrap_or_else(|e: toml::de::Error| {
            // (where, as Python's tomllib says it: line and column, from 1)
            let at = e.span().map_or(0, |s| s.start).min(text.len());
            let line = text[..at].matches('\n').count() + 1;
            let column = at - text[..at].rfind('\n').map_or(0, |i| i + 1) + 1;
            fail(format!(
                "{}: {} (at line {line}, column {column})",
                file.display(),
                e.message()
            ))
        })
    };
    let base = read(&here);
    let keys: Vec<&str> = VALUED
        .iter()
        .chain(&FLAGS)
        .map(|o| &o[2..])
        .chain(PLACED)
        .collect();
    for k in &keys {
        if !base.contains_key(*k) {
            fail(format!("{}: no {k}: it has every setting", here.display()))
        }
    }
    let typed = |k: &str, v: toml::Value, at: &str| -> toml::Value {
        let Some(b) = base.get(k) else {
            fail(format!(
                "{at}: not one of makerfs's (see {})",
                here.display()
            ))
        };
        if b.type_str() != v.type_str() {
            fail(format!(
                "{at}: {}, as its default is, not {}",
                b.type_str(),
                v.type_str()
            ))
        }
        v
    };
    for k in base.keys() {
        if !keys.contains(&k.as_str()) {
            fail(format!("{}: {k}: not one of makerfs's", here.display()))
        }
    }
    let mut merged = base.clone();
    if Path::new(LOCAL).is_file() {
        let mut tables = read(Path::new(LOCAL));
        // (a table of a program's alone, so a misspelled one isn't missed)
        if let Some(k) = tables
            .keys()
            .find(|k| !formats::TOOLS.contains(&k.as_str()))
        {
            fail(format!(
                "{LOCAL}: [{k}]: not one of the programs' ({})",
                formats::TOOLS.join(", ")
            ))
        }
        match tables.remove("makerfs") {
            None => {}
            Some(toml::Value::Table(t)) => {
                for (k, v) in t {
                    let v = typed(&k, v, &format!("{LOCAL}: [makerfs] {k}"));
                    merged.insert(k, v);
                }
            }
            Some(_) => fail(format!("{LOCAL}: makerfs: a table, [makerfs]")),
        }
    }
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| k.starts_with("makerfs."))
        .collect();
    env.sort();
    for (var, text) in env {
        let k = &var["makerfs.".len()..];
        let at = format!("${var}");
        let v = match base.get(k) {
            Some(toml::Value::String(_)) => toml::Value::String(text),
            Some(toml::Value::Array(_)) if !text.trim_start().starts_with('[') => {
                toml::Value::Array(vec![toml::Value::String(text)])
            }
            _ => format!("v = {text}")
                .parse::<toml::Table>()
                .ok()
                .and_then(|mut t| t.remove("v"))
                .unwrap_or_else(|| fail(format!("{at}: {text:?} isn't a TOML value"))),
        };
        merged.insert(k.to_string(), typed(k, v, &at));
    }
    // (the command line's)
    let (mut given, mut placed) = (toml::Table::new(), Vec::new());
    let mut it = line.into_iter();
    while let Some(a) = it.next() {
        let key = a.trim_start_matches('-').to_string();
        if FLAGS.contains(&a.as_str()) {
            given.insert(key, toml::Value::Boolean(true));
        } else if VALUED.contains(&a.as_str()) {
            let v = toml::Value::String(it.next().unwrap_or_else(|| usage()));
            if a == "--refresh" {
                match given
                    .entry(key)
                    .or_insert_with(|| toml::Value::Array(Vec::new()))
                {
                    toml::Value::Array(vs) => vs.push(v),
                    _ => unreachable!(),
                }
            } else {
                given.insert(key, v);
            }
        } else if a.starts_with("--") {
            usage()
        } else {
            placed.push(a);
        }
    }
    if placed.len() > PLACED.len() {
        usage()
    }
    for (k, v) in PLACED.iter().zip(placed) {
        merged.insert(k.to_string(), toml::Value::String(v));
    }
    merged.extend(given);
    toml::Value::Table(merged)
        .try_into()
        .unwrap_or_else(|e: toml::de::Error| fail(format!("its settings: {}", e.message())))
}

fn usage() -> ! {
    say!(
        "usage: makerfs [--clean] [--prune] [--refresh CLOCK]... [--refresh-all] [--retry-failed] [--memory SIZE|none] [--python PYTHON] [WORKSPACE]"
    );
    std::process::exit(2)
}

// SIZE in bytes: a number, maybe with K, M, G or T (times 1024s)
fn size(text: &str) -> Option<u64> {
    let (n, times) = match text.char_indices().last()? {
        (i, 'K' | 'k') => (&text[..i], 1u64 << 10),
        (i, 'M' | 'm') => (&text[..i], 1 << 20),
        (i, 'G' | 'g') => (&text[..i], 1 << 30),
        (i, 'T' | 't') => (&text[..i], 1 << 40),
        _ => (text, 1),
    };
    n.parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(times))
        .filter(|&b| b > 0)
}

// the machine's memory, in bytes
fn machine_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = info
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))?
        .trim()
        .strip_suffix("kB")?;
    kb.trim().parse::<u64>().ok().map(|k| k * 1024)
}

// Whether what's run in a scope of `bytes` of memory (fs::memory_scope)
// can be, here: Err with why not (no systemd for the user, say).
fn can_cap(bytes: u64) -> Result<(), String> {
    let scope = fs::memory_scope(bytes);
    let out = std::process::Command::new(&scope[0])
        .args(&scope[1..])
        .arg("true")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", scope[0]))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(why
        .lines()
        .next()
        .map_or_else(|| out.status.to_string(), str::to_string))
}

fn bytes_text(b: u64) -> String {
    match b {
        _ if b >= 1 << 30 => format!("{:.1}G", b as f64 / (1u64 << 30) as f64),
        _ if b >= 1 << 20 => format!("{:.1}M", b as f64 / (1u64 << 20) as f64),
        _ => format!("{b} bytes"),
    }
}

// The makers' Python, as the python setting names it: a program on the
// PATH, as it is (python3); a path, absolute, from where makerfs is run
// (the makers' process runs elsewhere). Not resolved: a venv's bin/python
// is a link to its interpreter, and is a venv only by its own path.
fn makers_python(p: &str) -> PathBuf {
    if p.is_empty() {
        say!("makerfs: python: a program (python3), or a path to one");
        std::process::exit(2)
    }
    if !p.contains('/') {
        return PathBuf::from(p);
    }
    std::path::absolute(p).unwrap_or_else(|e| {
        say!("makerfs: python {p}: {e}");
        std::process::exit(2)
    })
}

// what `python --version` says, or why it can't be run
fn python_version(python: &Path) -> Result<String, String> {
    let out = std::process::Command::new(python)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })
    .trim()
    .to_string();
    if out.status.success() {
        Ok(said)
    } else {
        Err(format!("{} ({said})", out.status))
    }
}

fn absolute(p: &str) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|e| {
        say!("makerfs: {p}: {e}");
        std::process::exit(2)
    })
}

// makes directory `p` (and what's above it) if there's nothing there, and
// says so. (Something there it can't see, such as the mount a crash left,
// is for later: see main.)
fn make_dir(p: &str) {
    if std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        if let Err(e) = std::fs::create_dir_all(p) {
            say!("makerfs: making {p}: {e}");
            std::process::exit(2)
        }
        say!("makerfs: made {p}");
    }
}

// Whether `ws` is a workspace this makerfs can use (see META), or a new
// one (no store.json, and no store yet); with `clean`, any workspace of a
// makerfs's, an older one's too (its store's emptied). Else it says why
// not, and exits.
fn check_workspace(ws: &Path, clean: bool) {
    let refuse = |why: String| -> ! {
        say!("makerfs: {}: {why}", ws.display());
        std::process::exit(2)
    };
    if ws.join(META).exists() {
        let garbled = || -> ! {
            refuse(format!(
                "its {META} is garbled (see schema/formats.scala, Store): start it over with --clean"
            ))
        };
        match version_of(ws) {
            _ if clean => {}
            None => garbled(),
            Some((major, minor)) if major != VERSION.0 => refuse(format!(
                "a workspace of version {major}.{minor}, which this makerfs (its workspaces {}.{}) can't read: start it over with --clean",
                VERSION.0, VERSION.1
            )),
            // (of this major: what it is, all of it)
            Some(_) if read_meta(ws).is_none() => garbled(),
            Some(_) => {}
        }
        return;
    }
    let old = ws.join(OLD_STORE);
    if old.join(META).exists() || old.join(OLD_MARK).exists() {
        if !clean {
            refuse(format!(
                "a workspace of an older makerfs (its store in {OLD_STORE}/), which this one can't read: start it over with --clean"
            ))
        }
        return;
    }
    let store = ws.join(W_STORE);
    if std::fs::read_dir(&store).is_ok_and(|mut d| d.next().is_some()) {
        refuse(format!(
            "its {W_STORE}/ isn't empty, and there's no {META}: it isn't a workspace of makerfs's"
        ))
    }
}

// the version in the workspace's store.json, if it's there, as it should
// be, whatever else is (another major's may be another Store: what's
// always so is its version)
fn version_of(ws: &Path) -> Option<(i64, i64)> {
    let text = std::fs::read_to_string(ws.join(META)).ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    match v.get("version")?.as_array()?[..] {
        [ref major, ref minor] => Some((major.as_i64()?, minor.as_i64()?)),
        _ => None,
    }
}

// the workspace's store emptied (made if need be), and an older makerfs's
// store (s/) gone, and its store.json made new
fn clear_store(ws: &Path) -> std::io::Result<()> {
    let store = ws.join(W_STORE);
    for d in [&store, &ws.join(OLD_STORE)] {
        if let Ok(entries) = std::fs::read_dir(d) {
            for e in entries.flatten() {
                fs::remove_tree(&e.path())?;
            }
        }
    }
    let _ = std::fs::remove_dir(ws.join(OLD_STORE));
    std::fs::create_dir_all(&store)?;
    let _ = std::fs::remove_file(ws.join(META));
    write_meta(ws, None)
}

// store.json, or None if it isn't there, or isn't a Store
fn read_meta(ws: &Path) -> Option<formats::Store> {
    serde_json::from_str(&std::fs::read_to_string(ws.join(META)).ok()?).ok()
}

// store.json, its mount_path `mount` (None: null), and its version at least
// this makerfs's (a newer minor's kept, and what it added, its rest: an
// older makerfs of the major leaves alone what it doesn't know), written
// durably
fn write_meta(ws: &Path, mount: Option<&Path>) -> std::io::Result<()> {
    let (version, rest) = match read_meta(ws) {
        Some(s) if s.version.0 == VERSION.0 && s.version.1 > VERSION.1 => (s.version, s.rest),
        Some(s) => (VERSION, s.rest),
        None => (VERSION, Default::default()),
    };
    let store = formats::Store {
        mount_path: mount.map(|m| m.to_string_lossy().into_owned()),
        version,
        rest,
    };
    let mut text = serde_json::to_string(&store)?;
    text.push('\n');
    persist::write_durably(&ws.join(META), text.as_bytes())
}

// The workspace, locked for this makerfs, while it runs: one store, one
// makerfs. Two at once would undo each other: a start sets aside the
// product directories its snapshot doesn't name (the other's newest),
// kills what's running in the store's scratch space (the other's makers),
// and each would write its snapshot over the other's. A flock, which the
// kernel lets go of however makerfs ends, a crash too; not inherited by
// what it runs (Rust opens files close-on-exec). Its pid, in the file, is
// for saying who has it (in a container, the pid it has there).
fn lock_workspace(ws: &Path) -> std::fs::File {
    use std::io::{Read, Seek, Write};
    use std::os::fd::AsRawFd;
    let path = ws.join(W_LOCK);
    let mut f = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) => {
            say!("makerfs: locking the workspace ({}): {e}", path.display());
            std::process::exit(2)
        }
    };
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            let mut pid = String::new();
            let _ = f.read_to_string(&mut pid);
            let who = match pid.trim() {
                "" => String::new(),
                p => format!(" (pid {p})"),
            };
            say!(
                "makerfs: {} is in use by another makerfs{who}: a workspace is one makerfs's at a time",
                ws.display()
            );
        } else {
            say!("makerfs: locking the workspace ({}): {e}", path.display());
        }
        std::process::exit(2)
    }
    let _ = f
        .set_len(0)
        .and_then(|()| f.rewind())
        .and_then(|()| writeln!(f, "{}", std::process::id()));
    f
}

// productions' scratch space, emptied at every start (what was there set
// aside, to be deleted meanwhile: see fs::TRASH)
fn clear_tmp(store: &Path) -> std::io::Result<()> {
    let tmp = store.join("tmp");
    fs::set_aside(store, &tmp)?;
    std::fs::create_dir(&tmp)
}

// makerfs RUN_MAKER PARENT DIR PROGRAM ARG...: how makerfs (PARENT)
// starts the makers' process (see fs::Inner::makers). It leads a process
// group of its own (so a ^C where makerfs runs isn't sent to it: makerfs
// decides); then it goes into DIR and runs PROGRAM there. It ends when
// makerfs does, its stdin closing (makerfs.serve). (Not PR_SET_PDEATHSIG,
// which is sent when the *thread* that started it ends, and tokio's come
// and go: it killed the makers' process, and the tests in it, in a run.)
fn run_maker(args: &[std::ffi::OsString]) -> ! {
    use std::os::unix::process::CommandExt;
    let [parent, dir, program, rest @ ..] = args else {
        std::process::exit(2)
    };
    unsafe {
        libc::setpgid(0, 0);
    }
    // (makerfs gone before that: so is this)
    if parent.to_str().and_then(|p| p.parse::<libc::pid_t>().ok())
        != Some(unsafe { libc::getppid() })
    {
        std::process::exit(1)
    }
    if let Err(e) = std::env::set_current_dir(dir) {
        say!("makerfs: going into {}: {e}", dir.display());
        std::process::exit(1)
    }
    let e = std::process::Command::new(program).args(rest).exec();
    say!("makerfs: can't run {}: {e}", program.display());
    std::process::exit(127)
}

fn main() {
    let all: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if all.get(1).is_some_and(|a| a == fs::RUN_MAKER) {
        run_maker(&all[2..])
    }
    let s = settings(std::env::args().skip(1).collect());
    let (clean, prune, refresh_all, retry_failed) =
        (s.clean, s.prune, s.refresh_all, s.retry_failed);
    let refresh = s.refresh;
    // (None: not set; Some(None): none)
    let memory: Option<Option<u64>> = match s.memory.as_str() {
        "" => None,
        "none" => Some(None),
        m => Some(Some(size(m).unwrap_or_else(|| {
            say!(
                "makerfs: memory {m}: a size is a number of bytes, maybe with K, M, G or T, or none"
            );
            std::process::exit(2)
        }))),
    };
    let python = makers_python(&s.python);
    let w = s.workspace;
    if w.is_empty() {
        say!(
            "makerfs: a WORKSPACE is required: on the command line, in {LOCAL} ([makerfs] workspace = ...), or as makerfs.workspace=..."
        );
        std::process::exit(2)
    }
    make_dir(&w);
    let ws = absolute(&w);
    // (the tree: put there by hand, as itself or a link to it)
    let tree = std::fs::canonicalize(ws.join(W_TREE)).unwrap_or_else(|e| {
        say!(
            "makerfs: {}: {e}: it's the tree to mount, a directory or a link to one (ln -s ~/src/grader/template {})",
            ws.join(W_TREE).display(),
            ws.join(W_TREE).display()
        );
        std::process::exit(2)
    });
    if !tree.is_dir() {
        say!("makerfs: {}: not a directory", tree.display());
        std::process::exit(2)
    }
    // (not canonicalized: a mount a crash left can't be looked at)
    let (mount, store) = (ws.join(W_MOUNT), ws.join(W_STORE));
    if ws.starts_with(&tree) {
        say!(
            "makerfs: {} is in its tree ({}): it'd be mounted in itself",
            ws.display(),
            tree.display()
        );
        std::process::exit(2)
    }
    log_to(&ws.join(W_LOG));
    // (held to the end: dropped, it's let go of)
    let _locked = lock_workspace(&ws);
    check_workspace(&ws, clean);
    make_dir(&mount.to_string_lossy());
    make_dir(&store.to_string_lossy());
    // (mounted when the last run ended, as store.json says: it didn't end
    // cleanly; what's below sees to what that left)
    if let Some(at) = read_meta(&ws).and_then(|s| s.mount_path) {
        say!(
            "makerfs: the workspace's last run, at {at}, didn't end cleanly (a crash, or killed): its mount_path is still set"
        );
    }

    let has_state = filestore::has_state(&store);
    // (its state, as read: the writer's to start from)
    let mut index = None;
    let loaded = if clean {
        None
    } else if has_state && !prune {
        // (loaded when touched: what's read now is what's not loaded)
        let (lazy, read) = filestore::read_lazy(&store).unwrap_or_else(|why| {
            say!("makerfs: reading the store's state: {why}");
            std::process::exit(1)
        });
        index = Some(read);
        match fs::MakerFs::load_lazy(
            tree.clone(),
            store.clone(),
            mount.clone(),
            lazy,
            retry_failed,
        ) {
            Ok(fs) => Some(fs),
            Err(why) => {
                say!("makerfs: loading the store's state: {why}");
                std::process::exit(1)
            }
        }
    } else if has_state {
        // (all of it, to be pruned; a failure is said, not started over:
        // what's there is kept)
        let (snap, read) = filestore::read_state(&store).unwrap_or_else(|why| {
            say!("makerfs: reading the store's state: {why}");
            std::process::exit(1)
        });
        index = Some(read);
        match fs::MakerFs::load(
            tree.clone(),
            store.clone(),
            mount.clone(),
            prune,
            snap,
            retry_failed,
        ) {
            Ok(fs) => Some(fs),
            Err(why) => {
                say!("makerfs: loading the store's state: {why}");
                std::process::exit(1)
            }
        }
    } else {
        None
    };
    let fs = match loaded {
        Some(fs) => fs,
        None => {
            if let Err(e) = clear_store(&ws) {
                say!("makerfs: clearing {}: {e}", store.display());
                std::process::exit(1)
            }
            fs::MakerFs::new(tree, store.clone(), mount.clone())
        }
    };
    // (before its scratch space goes: what a crash left running there)
    match fs::kill_makers(&store) {
        0 => {}
        n => say!("makerfs: killed {n} processes the last run's makers left running"),
    }
    // (and, with them gone, the mount a crash left, if it's there: "not
    // connected", which mounting on would fail)
    if std::fs::metadata(&mount)
        .err()
        .and_then(|e| e.raw_os_error())
        == Some(libc::ENOTCONN)
    {
        let ok = std::process::Command::new("fusermount3")
            .arg("-u")
            .arg(&mount)
            .status()
            .is_ok_and(|s| s.success());
        say!(
            "makerfs: {} was left mounted by a crash: {}",
            mount.display(),
            if ok {
                "unmounted"
            } else {
                "couldn't unmount it"
            }
        );
    }
    if let Err(e) = clear_tmp(&store) {
        say!("makerfs: {}: {e}", store.join("tmp").display());
        std::process::exit(1)
    }
    fs::empty_trash(&store);
    // (given, and it can't be: an error; the default: said, and not capped)
    let cap = match memory {
        Some(m) => m.map(|b| (b, true)),
        None => machine_memory().map(|b| (b / 4 * 3, false)),
    };
    match cap {
        None => say!("makerfs: the makers' memory isn't capped"),
        Some((b, given)) => match can_cap(b) {
            Ok(()) => {
                fs.cap_memory(b);
                say!(
                    "makerfs: the makers, and all they run, can use {} of memory",
                    bytes_text(b)
                );
            }
            Err(why) if given => {
                say!("makerfs: can't cap the makers' memory: {why}");
                std::process::exit(1)
            }
            Err(why) => say!("makerfs: can't cap the makers' memory, so it isn't: {why}"),
        },
    }
    match python_version(&python) {
        Ok(v) => say!("makerfs: the makers' Python: {} ({v})", python.display()),
        Err(why) => {
            say!(
                "makerfs: the makers' Python, {}, doesn't run: {why} (see makerfs.toml, python)",
                python.display()
            );
            std::process::exit(2)
        }
    }
    fs.makers_python(python);
    fs.refresh(&refresh, refresh_all);
    if let Err(e) = fs.write_state(index) {
        say!("makerfs: the store's state: {e}");
        std::process::exit(2)
    }
    fs.save();

    // ^C and kill unmount (the session's threads inherit the mask); SIGUSR1
    // (tools/mstop) does too, once what's being made is made
    let mut signals: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut signals);
        libc::sigaddset(&mut signals, libc::SIGINT);
        libc::sigaddset(&mut signals, libc::SIGTERM);
        libc::sigaddset(&mut signals, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_BLOCK, &signals, std::ptr::null_mut());
    }

    let mut config = fuser::Config::default();
    config.mount_options = vec![
        // (not DefaultPermissions: checking them, the kernel asks for the
        // attributes of every directory on a path, each time: half of all
        // requests. makerfs refuses what's refused itself, and only who
        // mounted it gets in at all)
        fuser::MountOption::FSName("makerfs".to_string()),
    ];
    // Requests are tasks, on a thread per core (see MakerFs::bg); a thread
    // more, now and then, while one is busy with the disk (moving a
    // product into the store). Made with ^C and kill blocked, as above.
    let cores = std::thread::available_parallelism().map_or(8, |n| n.get());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cores)
        .max_blocking_threads(cores)
        .thread_name("makerfs")
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            say!("makerfs: {e}");
            std::process::exit(1)
        });
    fs.start(rt.handle().clone());
    let saver = fs.handle();
    let last = fs.handle();
    let session = match fuser::spawn_mount(fs, &mount, &config) {
        Ok(s) => s,
        Err(e) => {
            say!(
                "makerfs: mounting {}: {e}{}",
                mount.display(),
                mount_hint(&e)
            );
            std::process::exit(1)
        }
    };
    // (to tell the kernel a production's view is gone: see fs::view_ended)
    last.notify_with(session.notifier());
    if let Err(e) = write_meta(&ws, Some(&mount)) {
        say!("makerfs: {}: {e}", ws.join(META).display());
    }
    say!("makerfs: serving at {}", mount.display());
    // (a crash loses at most the last second: the next run produces it again)
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            saver.save();
            // (and what kept it busy, if it was)
            saver.report();
        }
    });
    // until ^C or kill, or until it's unmounted from outside (fusermount3
    // -u, umount): then the session has ended, and so does this. Or, after
    // SIGUSR1, until nothing's been made for two seconds running (what a
    // request from outside already in was making may go on to make
    // something else: a moment to see it doesn't), new requests from
    // outside refused meanwhile (see MakerFs::refused).
    let wait = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    let (mut draining, mut idle, mut said) = (false, 0, std::time::Instant::now());
    loop {
        let sig = unsafe { libc::sigtimedwait(&signals, std::ptr::null_mut(), &wait) };
        if sig == libc::SIGUSR1 {
            if !draining {
                draining = true;
                last.drain();
                say!("makerfs: stopping once what's being made is made: refusing new requests");
            }
            continue;
        }
        if draining {
            match last.producing() {
                0 => idle += 1,
                n => {
                    idle = 0;
                    if said.elapsed().as_secs() >= 10 {
                        say!("makerfs: stopping: {n} still being made");
                        said = std::time::Instant::now();
                    }
                }
            }
            if idle >= 2 {
                say!("makerfs: nothing being made: unmounting");
                break;
            }
        }
        if sig > 0 {
            say!("makerfs: unmounting");
            break;
        }
        if session.guard.is_finished() {
            say!("makerfs: unmounted");
            break;
        }
    }
    last.stopping();
    drop(session);
    detach(&mount);
    last.finish();
    // (unmounted, and saved: a clean shut down's mark; still mounted
    // (detach couldn't), it's left saying so)
    if !mounted(&mount)
        && let Err(e) = write_meta(&ws, None)
    {
        say!("makerfs: {}: {e}", ws.join(META).display());
    }
    // (after the last snapshot, so they're kept as not made, not as failed)
    match fs::kill_makers(&store) {
        0 => {}
        n => say!("makerfs: killed {n} processes of makers still running"),
    }
    // (requests still waiting are for a mount that's gone)
    rt.shutdown_background();
}
