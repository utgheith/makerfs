// makerfs: files made on demand, by a seccomp supervisor.
//
//   makerfs [--trace] TREE -- CMD [ARG...]
//
// runs CMD (in the current directory) with TREE made on demand. A directory
// D of TREE holding (maker)/make has every other name in it made, when
// it's opened (or stat'ed, or exec'ed), by running `(maker)/make NAME` in
// D, with OUT=the file to write it to. The maker exits 0 (made), 2 (no
// such name: ENOENT) or anything else (failed: EIO). What a production
// opens in TREE is its read set: a product is made again when something it
// read changed (by inode, size and mtime), and kept (early cutoff) when
// it's made the same. Products are plain files in TREE: what runs outside
// the supervisor sees them as last made.
//
// A maker in Python can be (maker)/maker.py instead, with a function
// produce(name, out): it's loaded once, and forked for each product (see
// fork.py).
//
// What's made depends on the maker.py too, and all it reads when it's
// loaded; unless there's a file (maker)/version: then on that instead.
//
// A maker may say what there is to make: (maker)/names, run as make is,
// writes the names to OUT, a line each (a maker.py's names() returns
// them). Then D's listing shows them: one not made yet is a placeholder,
// an empty file no one may read, made when it's opened in here.
//
// A directory <NAME> of D is a template, if it has a maker, whose
// instances (or instances()), run in D, says as names does what instances
// of it D has. Each is a directory of D, with the template's files and
// subdirectories, and its maker, which finds its instance's name in $NAME.
//
// If the template's (maker) has a file mkdir in it, its instances are the
// directories people make there, with mkdir.
//
// A path under TREE/.makerfs/unrecorded is the same one under TREE, made if
// need be, but not recorded as read: for what can't change what's made.
//
// What's opened as a directory is read too: its names.
//
// A product may be a directory: the maker makes one at OUT (names lists it
// as NAME/). It's one product: what's read below it is a read of it, and
// nothing below it can be written.
//
// The shape: the main thread is the supervisor, unfiltered. Each
// production (and CMD) is run by a worker thread that has a filter of its
// own, with a listener, on itself: whatever it forks and execs inherits
// the filter. So a listener's notifications are its worker's transaction's
// reads (of a maker.py's, which makes many at once, they're told apart by
// process group: see Forker). A reader thread per listener turns them
// into events for the supervisor, which answers them in any order:
// CONTINUE once what's asked for is ready (the kernel then opens the real
// file), or an error. What to make, and when, is up to the verified
// core (verified_core.rs), which knows units and versions, not
// files: see "unit" for what's a unit here. The supervisor's own state is
// in TREE/.makerfs.
//
// Not here: see DESIGN.md's limits.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::SystemTime;

use libc::{c_long, seccomp_notif, sock_filter};

// (runs a maker.py)
const FORK: &str = include_str!("fork.py");

// (what decides: proved, see tools/verus-prove.sh)
// (it's in the subset of Rust Verus checks: `i = i + 1`, `len() > 0` and an
// `if` in an `if`, not `+=`, `is_empty` or let chains)
#[allow(
    dead_code,
    clippy::assign_op_pattern,
    clippy::len_zero,
    clippy::collapsible_if
)]
mod verified_core;
use verified_core::{ABSENT, Check, Core, Demand, Dep, Kind, Status, TxId, Unit, UnitId, Version};

// (in a forker's answers: not a job, but that it's loaded its maker)
const LOADED: TxId = TxId::MAX;
// (a worker: a pooled thread, filtered for good, with its listener)
type Slot = usize;

enum Event {
    // (a worker's listener, once its filter is installed, and its thread)
    Listener(Slot, RawFd, i32),
    Notif(Slot, RawFd, seccomp_notif),
    // (a listener none of whose tasks are left)
    Hup(RawFd),
    // (a worker's command exited: its code, -1 if it didn't exit)
    Done(Slot, i32),
    // (a worker's forker started: its pipes)
    ForkerUp(Slot, ChildStdin, ChildStdout),
    // (a forker's answer: "TX CODE", a job of it done)
    Reply(Slot, TxId, i32),
}

// what a worker's given to run
enum Job {
    Cmd(Command),
    Run(Command),
    Fork(Command),
}

// ---- the filter

const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

// the syscalls that name a path to read (a stat or an exec is a read too)
const TRACED: [c_long; 16] = [
    libc::SYS_readlink,
    libc::SYS_readlinkat,
    libc::SYS_chdir,
    libc::SYS_open,
    libc::SYS_openat,
    libc::SYS_openat2,
    libc::SYS_creat,
    libc::SYS_stat,
    libc::SYS_lstat,
    libc::SYS_newfstatat,
    libc::SYS_statx,
    libc::SYS_access,
    libc::SYS_faccessat,
    libc::SYS_faccessat2,
    libc::SYS_execve,
    libc::SYS_execveat,
];

fn filter() -> Vec<sock_filter> {
    let ld = |k: u32| sock_filter {
        code: (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16,
        jt: 0,
        jf: 0,
        k,
    };
    let ret = |k: u32| sock_filter {
        code: (libc::BPF_RET | libc::BPF_K) as u16,
        jt: 0,
        jf: 0,
        k,
    };
    let jump = |op: u32, k: u32, jt: u8, jf: u8| sock_filter {
        code: (libc::BPF_JMP | op | libc::BPF_K) as u16,
        jt,
        jf,
        k,
    };
    // (0 the arch; 1 x86_64?; 2 the number; 3 x32?; 4.. the traced; then
    // io_uring_setup?, and the returns)
    let n = TRACED.len();
    let (notify, enosys, kill) = (6 + n, 7 + n, 8 + n);
    let to = |from: usize, target: usize| (target - from - 1) as u8;
    let mut f = vec![
        ld(4),
        jump(libc::BPF_JEQ, AUDIT_ARCH_X86_64, 0, to(1, kill)),
        ld(0),
        jump(libc::BPF_JGE, X32_SYSCALL_BIT, to(3, kill), 0),
    ];
    for (i, nr) in TRACED.iter().enumerate() {
        f.push(jump(libc::BPF_JEQ, *nr as u32, to(4 + i, notify), 0));
    }
    // (io_uring's operations aren't syscalls: they'd go unseen)
    f.push(jump(
        libc::BPF_JEQ,
        libc::SYS_io_uring_setup as u32,
        to(4 + n, enosys),
        0,
    ));
    f.push(ret(libc::SECCOMP_RET_ALLOW));
    f.push(ret(libc::SECCOMP_RET_USER_NOTIF));
    f.push(ret(libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32));
    f.push(ret(libc::SECCOMP_RET_KILL_PROCESS));
    f
}

// installs the filter on the calling thread (only: no TSYNC), its listener
fn install() -> RawFd {
    let f = filter();
    let prog = libc::sock_fprog {
        len: f.len() as u16,
        filter: f.as_ptr() as *mut sock_filter,
    };
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            die(&format!(
                "no_new_privs: {}",
                std::io::Error::last_os_error()
            ));
        }
        let fd = libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_NEW_LISTENER,
            &prog as *const libc::sock_fprog,
        );
        if fd < 0 {
            die(&format!("seccomp: {}", std::io::Error::last_os_error()));
        }
        fd as RawFd
    }
}

// Ctrl-C is for CMD, which is in our group: if it ends, so do we, the records
// saved; if it doesn't (a shell), nor do we. (A handler, not SIG_IGN, which
// CMD would inherit; and if it's ignored already, it stays so.)
fn leave_ctrl_c() {
    extern "C" fn nothing(_: libc::c_int) {}
    unsafe {
        let mut a: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut a);
        if a.sa_sigaction == libc::SIG_DFL {
            a.sa_sigaction = nothing as extern "C" fn(libc::c_int) as usize;
            a.sa_flags = libc::SA_RESTART;
            libc::sigaction(libc::SIGINT, &a, std::ptr::null_mut());
        }
    }
}

fn die(why: &str) -> ! {
    eprintln!("makerfs: {why}");
    std::process::exit(1)
}

// a worker: a thread that filters itself, then runs the jobs it's given,
// one at a time. A job's command, its leader, is a process group of its own,
// killed when it exits. What leaves the group (by setsid, say) is still
// below the leader, a subreaper: an orphan becomes its child. So a call is
// the job's if its process is, or is below, the leader; and what's left
// when the leader exits becomes ours, and is killed (see reap). CMD stays in
// our group: one of its own would be in the terminal's background, and
// stopped when it read from it.
fn worker(slot: Slot, events: Sender<Event>) -> Sender<Job> {
    let (jobs, rx) = channel::<Job>();
    std::thread::spawn(move || {
        let fd = install();
        match LISTENERS.get(slot) {
            Some(l) => l.store(fd, Ordering::Relaxed),
            None => die("too many jobs at once"),
        }
        let _ = events.send(Event::Listener(slot, fd, unsafe { libc::gettid() }));
        for job in rx {
            let (mut cmd, forker, own_group) = match job {
                Job::Cmd(cmd) => (cmd, false, false),
                Job::Run(cmd) => (cmd, false, true),
                Job::Fork(cmd) => (cmd, true, true),
            };
            if own_group {
                cmd.process_group(0);
            }
            if forker {
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
            }
            let code = match cmd.spawn() {
                Ok(mut child) => {
                    if let (Some(i), Some(o)) = (child.stdin.take(), child.stdout.take()) {
                        let _ = events.send(Event::ForkerUp(slot, i, o));
                    }
                    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                    if own_group {
                        unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                    }
                    code
                }
                Err(e) => {
                    eprintln!("makerfs: {:?}: {e}", cmd.get_program());
                    -1
                }
            };
            let _ = events.send(Event::Done(slot, code));
        }
    });
    jobs
}

// (every worker's listener, for as long as we run)
static LISTENERS: [AtomicI32; 1024] = [const { AtomicI32::new(-1) }; 1024];

// cmd, run in dir. A process that's started has our listeners till it's its
// program: if we're killed meanwhile, it would wait for ever for the answer
// to its first call, having kept open what it's to come from. So it closes
// them before that: chdir, which is a call, comes after. And it's a job's
// leader, unless it's a forker (its children are).
fn ours_in(cmd: &mut Command, dir: &Path, leader: bool) {
    let dir = CString::new(dir.as_os_str().as_bytes()).unwrap_or_default();
    let before = move || unsafe {
        for fd in LISTENERS
            .iter()
            .map(|l| l.load(Ordering::Relaxed))
            .filter(|fd| *fd >= 0)
        {
            libc::close(fd);
        }
        if leader && libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::chdir(dir.as_ptr()) != 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    unsafe { cmd.pre_exec(before) };
}

// a forker's answers, as events
fn answers(slot: Slot, out: ChildStdout, events: Sender<Event>) {
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let mut f = line.split_whitespace().map(|s| s.parse::<i64>());
            if let (Some(Ok(tx)), Some(Ok(code))) = (f.next(), f.next()) {
                let _ = events.send(Event::Reply(slot, tx as TxId, code as i32));
            }
        }
    });
}

// a listener's reader (started by the supervisor, so unfiltered)
fn reader(tx: Slot, fd: RawFd, events: Sender<Event>) {
    std::thread::spawn(move || {
        loop {
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut p, 1, -1) } < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break;
            }
            if p.revents & libc::POLLIN != 0 {
                let mut n: seccomp_notif = unsafe { std::mem::zeroed() };
                // (fails if the task's gone since: nothing to answer)
                if unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_RECV, &mut n) } == 0 {
                    let _ = events.send(Event::Notif(tx, fd, n));
                }
            } else if p.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                break;
            }
        }
        let _ = events.send(Event::Hup(fd));
    });
}

// answers a notification: 0 to let the call go on, else its error
fn reply(fd: RawFd, id: u64, err: i32) {
    let mut r: libc::seccomp_notif_resp = unsafe { std::mem::zeroed() };
    r.id = id;
    if err == 0 {
        r.flags = libc::SECCOMP_USER_NOTIF_FLAG_CONTINUE as u32;
    } else {
        r.error = -err;
    }
    // (fails if the task's gone: nothing to do)
    unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_SEND, &r) };
}

// is the call still waiting? (its arguments read since are what it asked)
fn valid(fd: RawFd, id: u64) -> bool {
    unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_ID_VALID, &id) == 0 }
}

// ---- the calls' paths

fn read_mem(pid: u32, addr: u64, len: usize) -> Option<Vec<u8>> {
    let f = fs::File::open(format!("/proc/{pid}/mem")).ok()?;
    let mut buf = vec![0; len];
    // (a short read where a page isn't mapped)
    let n = f.read_at(&mut buf, addr).ok()?;
    buf.truncate(n);
    Some(buf)
}

// what a call does with its path: opens it to write, opens it, or neither
// (a stat, an exec; an O_PATH, which can't be read by)
#[derive(Clone, Copy, PartialEq)]
enum Does {
    Write,
    Open,
    Look,
}

// the path the call names, absolute, what it does with it, and whether
// it follows it, if it's a link;
// Some(None) for a call that names none of its own (an empty path, of
// AT_EMPTY_PATH); None if it can't be read
fn decode(n: &seccomp_notif) -> Option<Option<(PathBuf, Does, bool)>> {
    let (a, pid) = (n.data.args, n.pid);
    let nofollow = match n.data.nr as c_long {
        libc::SYS_lstat | libc::SYS_readlink | libc::SYS_readlinkat => true,
        libc::SYS_newfstatat | libc::SYS_faccessat2 => a[3] as i32 & libc::AT_SYMLINK_NOFOLLOW != 0,
        libc::SYS_statx => a[2] as i32 & libc::AT_SYMLINK_NOFOLLOW != 0,
        libc::SYS_open => a[1] as i32 & libc::O_NOFOLLOW != 0,
        libc::SYS_openat => a[2] as i32 & libc::O_NOFOLLOW != 0,
        _ => false,
    };
    let (dirfd, ptr, flags) = match n.data.nr as c_long {
        libc::SYS_openat => (a[0] as i32, a[1], Some(a[2])),
        libc::SYS_openat2 => {
            // (struct open_how's first field: its flags)
            let how = read_mem(pid, a[2], 8)?;
            (
                a[0] as i32,
                a[1],
                Some(u64::from_ne_bytes(how.try_into().ok()?)),
            )
        }
        libc::SYS_newfstatat
        | libc::SYS_statx
        | libc::SYS_faccessat
        | libc::SYS_faccessat2
        | libc::SYS_execveat
        | libc::SYS_readlinkat => (a[0] as i32, a[1], None),
        libc::SYS_open => (libc::AT_FDCWD, a[0], Some(a[1])),
        libc::SYS_creat => (libc::AT_FDCWD, a[0], Some(libc::O_WRONLY as u64)),
        // (stat, lstat, access, execve, chdir, readlink)
        _ => (libc::AT_FDCWD, a[0], None),
    };
    let does = match flags.map(|f| f as i32) {
        Some(f) if f & libc::O_PATH != 0 => Does::Look,
        Some(f) if f & (libc::O_WRONLY | libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC) != 0 => {
            Does::Write
        }
        Some(_) => Does::Open,
        None => Does::Look,
    };
    let mut raw = read_mem(pid, ptr, libc::PATH_MAX as usize)?;
    raw.truncate(raw.iter().position(|b| *b == 0)?);
    if raw.is_empty() {
        return Some(None);
    }
    let raw = Path::new(OsStr::from_bytes(&raw));
    let base = if raw.is_absolute() {
        PathBuf::new()
    } else if dirfd == libc::AT_FDCWD {
        fs::read_link(format!("/proc/{pid}/cwd")).ok()?
    } else {
        fs::read_link(format!("/proc/{pid}/fd/{dirfd}")).ok()?
    };
    Some(Some((normalize(&base.join(raw)), does, !nofollow)))
}

// (lexically: a symlink's `..` isn't followed)
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

// tid's process group (None: it's gone)
fn group(tid: i32) -> Option<i32> {
    let g = unsafe { libc::getpgid(tid) };
    (g >= 0).then_some(g)
}

// tid's process's parent
fn parent(tid: i32) -> Option<i32> {
    let s = fs::read_to_string(format!("/proc/{tid}/stat")).ok()?;
    // (PID (COMM) STATE PPID ...: COMM may have anything in it)
    s[s.rfind(')')? + 1..]
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

// the children of one of our threads (those it started; the main thread,
// which starts none, has the orphans we're given)
fn children(thread: i32) -> Vec<i32> {
    let s = fs::read_to_string(format!("/proc/self/task/{thread}/children")).unwrap_or_default();
    s.split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect()
}

// ends what jobs that are done left running (killed, one's children become
// ours: so till there are none)
fn reap() {
    loop {
        let left = children(std::process::id() as i32);
        if left.is_empty() {
            return;
        }
        for &p in &left {
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
        for p in left {
            unsafe { libc::waitpid(p, std::ptr::null_mut(), 0) };
        }
    }
}

// a read of a directory's names is kept as one of DIR/(listing)
const LISTING: &str = "(listing)";
// and of where a link points, as one of LINK/(link)
const LINK: &str = "(link)";

// the version of what's read: a file's, its inode, size and mtime; a
// directory's, only that it is one; a listing's, its names; or "absent" (a
// placeholder is too: what it's for isn't made)
fn stamp(p: &Path) -> String {
    if p.file_name() == Some(OsStr::new(LINK)) {
        let to = p.parent().and_then(|l| fs::read_link(l).ok());
        return to.map_or("absent".to_string(), |t| {
            format!("link:{}", t.display().to_string().replace(' ', "\\s"))
        });
    }
    if p.file_name() == Some(OsStr::new(LISTING)) {
        let Some(mut names) = p.parent().and_then(entries) else {
            return "absent".to_string();
        };
        names.retain(|n| n != ".makerfs");
        let mut h = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&names, &mut h);
        return format!("names:{:016x}", std::hash::Hasher::finish(&h));
    }
    match fs::metadata(p) {
        Ok(m) if is_placeholder(&m) => "absent".to_string(),
        Ok(m) if m.is_dir() => "dir".to_string(),
        Ok(m) => format!(
            "{}:{}:{}.{:09}",
            m.ino(),
            m.size(),
            m.mtime(),
            m.mtime_nsec()
        ),
        _ => "absent".to_string(),
    }
}

// a product's stamp: a directory's is when it was put there (nothing in it
// changes after)
fn made(p: &Path) -> String {
    match fs::metadata(p) {
        Ok(m) if m.is_dir() && !is_placeholder(&m) => {
            format!("{}:{}.{:09}", m.ino(), m.mtime(), m.mtime_nsec())
        }
        _ => stamp(p),
    }
}

// (sorted)
fn entries(d: &Path) -> Option<Vec<OsString>> {
    let mut names: Vec<OsString> = fs::read_dir(d)
        .ok()?
        .flatten()
        .map(|e| e.file_name())
        .collect();
    names.sort();
    Some(names)
}

// (a file's, or a directory's)
fn is_placeholder(m: &fs::Metadata) -> bool {
    (m.is_dir() || m.is_file() && m.size() == 0) && m.mode() & 0o777 == 0
}

// removes what's at p, if anything is, and all below it
fn remove(p: &Path) -> std::io::Result<()> {
    if !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        return fs::remove_file(p);
    }
    // (an empty one first: a placeholder can't be listed)
    if fs::remove_dir(p).is_ok() {
        return Ok(());
    }
    for n in fs::read_dir(p)? {
        remove(&n?.path())?;
    }
    fs::remove_dir(p)
}

// are a and b the same, but for their times?
fn same(a: &Path, b: &Path) -> bool {
    let (Ok(m), Ok(n)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    if m.mode() != n.mode() {
        return false;
    }
    if m.is_symlink() {
        return fs::read_link(a).ok() == fs::read_link(b).ok();
    }
    if m.is_dir() {
        let (Some(names), Some(others)) = (entries(a), entries(b)) else {
            return false;
        };
        return names == others && names.iter().all(|n| same(&a.join(n), &b.join(n)));
    }
    m.size() == n.size() && fs::read(a).is_ok_and(|x| fs::read(b).is_ok_and(|y| x == y))
}

// a list's names (a directory's less its /)
fn lines(p: &Path) -> Vec<OsString> {
    let text = fs::read(p).unwrap_or_default();
    let text = text.strip_suffix(b"\n").unwrap_or(&text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split(|b| *b == b'\n')
        .map(|n| OsStr::from_bytes(n.strip_suffix(b"/").unwrap_or(n)).to_os_string())
        .collect()
}

fn is_template(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b"<") && name.as_bytes().ends_with(b">")
}

// has d a maker that makes things? (or one only for being a template)
fn makes(d: &Path) -> bool {
    d.join("(maker)/maker.py").exists() || d.join("(maker)/make").exists()
}

// (a name that can't be a product's, or an instance's)
fn hidden(n: &OsStr) -> bool {
    n.as_bytes().first().is_none_or(|b| b".(<".contains(b))
}

// is d an instance of a template? (made by us, not by people: its maker's
// a link to its template's)
fn is_instance(d: &Path) -> bool {
    fs::read_link(d.join("(maker)")).is_ok_and(|l| l.starts_with(".."))
}

// do people make d's template t's instances?
fn by_mkdir(d: &Path, t: &OsStr) -> bool {
    d.join(t).join("(maker)/mkdir").exists()
}

// makes d (or brings it up to date) an instance: what's in the template is
// at up, from d. Its directories are d's own, as what's made in them is
// d's; its files, makers and templates are links.
fn instantiate(template: &Path, d: &Path, up: &Path) -> std::io::Result<()> {
    if !d.is_dir() {
        fs::create_dir(d)?;
    }
    for n in entries(template).unwrap_or_default() {
        let (from, to, link) = (template.join(&n), d.join(&n), up.join(&n));
        if from.is_dir() && n != "(maker)" && !is_template(&n) {
            instantiate(&from, &to, &Path::new("..").join(up).join(&n))?;
        } else if fs::read_link(&to).ok().as_ref() != Some(&link) {
            let _ = fs::remove_file(&to);
            symlink(&link, &to)?;
        }
    }
    // (what's gone from the template)
    for n in entries(d).unwrap_or_default() {
        let to = d.join(&n);
        if fs::symlink_metadata(&to).is_ok_and(|m| m.is_symlink()) && !to.exists() {
            fs::remove_file(&to)?;
        }
    }
    Ok(())
}

// ---- the supervisor
//
// What to do is the core's to say (src/verified_core.rs): what's
// fresh, what to bring up to date first, what to wait for, what's a cycle.
// Here is what it can't know: what paths are, and what's in the files.

// a unit of the core's: something that's read, and has a version
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    // a path as people left it: a file, or a directory's being one, or
    // DIR/(listing), or LINK/(link)
    Source(PathBuf),
    // what a maker makes: at its path, or a list (see list)
    Product(PathBuf),
    // whether a directory is an instance, as its template's maker lists
    // them: so what's in one isn't made again when another comes or goes
    Instance(PathBuf),
    // a maker.py, loaded, by its (maker)'s directory: what the loading read
    Loaded(PathBuf),
}

impl Key {
    fn parts(&self) -> (char, &Path) {
        match self {
            Key::Source(p) => ('S', p),
            Key::Product(p) => ('P', p),
            Key::Instance(p) => ('I', p),
            Key::Loaded(p) => ('L', p),
        }
    }
}

// who reads: a production, or None, CMD (nothing's recorded)
type By = Option<TxId>;

// a call, to answer
struct Call {
    by: By,
    fd: RawFd,
    id: u64,
    path: PathBuf,
    does: Does,
    // (a link at its end too)
    follow: bool,
    // (or not to be recorded)
    quiet: bool,
}

// what's wanted, once a unit's up to date. It's begun again from the top: what
// was found before is found again, at once
enum Then {
    Call(Call),
    // a production, to start
    Start(TxId),
}

// why something can't go on: a unit isn't up to date (bring it, and try
// again), or it's an error
enum Stop {
    For(UnitId),
    Fail(i32),
}

// a unit to bring up to date: the last of `stack`, which is for the one
// before it, ...
struct Ask {
    by: By,
    stack: Vec<UnitId>,
    then: Then,
}

enum Todo {
    Bring(Ask),
    Then(Then),
}

// a production that's running
struct Work {
    unit: UnitId,
    out: PathBuf,
}

// what a worker's doing
enum Use {
    Idle,
    Cmd,
    Job(TxId),
    Forker,
}

struct SlotState {
    jobs: Sender<Job>,
    now: Use,
    // (its thread; and the process it's started, once it's made a call)
    thread: i32,
    leader: Option<i32>,
}

impl SlotState {
    // is g the group of the process its thread has started?
    fn leads(&mut self, g: i32) -> bool {
        if self.leader.is_none() && children(self.thread).contains(&g) {
            self.leader = Some(g);
        }
        self.leader == Some(g)
    }

    // is tid, whose group is g, of its job?
    fn has(&mut self, tid: i32, g: i32) -> bool {
        let (mut cur, mut g) = (tid, g);
        loop {
            if self.leads(g) {
                return true;
            }
            match parent(cur) {
                // (its parent's us: left over from another)
                Some(p) if p > 1 && p != std::process::id() as i32 => cur = p,
                _ => return false,
            }
            match group(cur) {
                Some(of) => g = of,
                None => return false,
            }
        }
    }
}

// a maker.py's process (fork.py), which loads it, then forks a child for
// each product: a job. A job is a line on its stdin (see fork.py); it's
// done when "TX CODE" is on its stdout. They share a listener, so a call is
// its process's group's job's; the child makes the group, and says which
// job it is, by asking for MAKERFS_JOB/TX (a marker: the answer's ENOENT),
// before it runs any of the maker's code. What runs in a group of its own
// (timeout's commands do) is its parent's job's, or its parent's...
//
// Loading it is a production, of a unit of its own, that every job of its
// reads: when any of what it read changes, the forker's retired (its stdin's
// closed once it has no job), and a new one loads it for what comes next.
struct Forker {
    dir: PathBuf,
    // (its loading, if that's a production: not if it's up to date, and
    // only its process is wanted)
    loading: By,
    stdin: Option<ChildStdin>,
    // (jobs for it before it's up)
    queued: Vec<Vec<u8>>,
    // (its children's groups)
    groups: HashMap<i32, TxId>,
    jobs: HashSet<TxId>,
    retiring: bool,
}

impl Forker {
    // whose read a call of tid's is, if it isn't in the forker's own group
    // (None: left over from a job that's done)
    fn job_of(&self, tid: i32, g: i32) -> Option<By> {
        let (mut cur, mut g) = (tid, g);
        loop {
            if let Some(&tx) = self.groups.get(&g) {
                return Some(Some(tx));
            }
            cur = parent(cur)?;
            // (an orphan of a job that's done: its parent's us)
            if cur <= 1 || cur == std::process::id() as i32 {
                return None;
            }
            g = group(cur)?;
        }
    }
}

struct Sup {
    tree: PathBuf,
    own: PathBuf,
    trace: bool,
    // (a maker's maker.py, if it has one, rather than its make)
    fork: bool,
    core: Core,
    ids: HashMap<Key, UnitId>,
    // (by unit: what it is; what's there, as its version is of it (see
    // stamp); whether the file has it so)
    keys: Vec<Key>,
    stamps: Vec<String>,
    saved: Vec<bool>,
    // (TREE/.makerfs/deps, to append to)
    file: fs::File,
    works: HashMap<TxId, Work>,
    // (what waits for a production)
    parked: HashMap<TxId, Vec<Ask>>,
    // (given an answer that isn't one, EDEADLK: never committed)
    unwell: HashSet<TxId>,
    // (what to go on with, before the next event)
    todo: Vec<Todo>,
    events: Sender<Event>,
    slots: Vec<SlotState>,
    idle: Vec<Slot>,
    forkers: HashMap<Slot, Forker>,
    // (the forker a maker's directory's jobs go to)
    forking: HashMap<PathBuf, Slot>,
    // (the processes calls are refused from, once said)
    refused: HashSet<u32>,
    // (each directory's template, as of its mtime)
    templates: HashMap<PathBuf, ((i64, i64), Option<OsString>)>,
    // (the instances brought up to date with their templates)
    renewed: HashSet<PathBuf>,
    // (those people made, with mkdir: which directory it was)
    by_people: HashMap<PathBuf, (u64, Option<SystemTime>)>,
    looked: HashSet<UnitId>,
    // (the directories we've put names in, or taken some away, since
    // they were last listed)
    filled: HashSet<PathBuf>,
    made: HashSet<UnitId>,
    same: usize,
}

impl Sup {
    fn rel<'a>(&self, p: &'a Path) -> &'a Path {
        p.strip_prefix(&self.tree).unwrap_or(p)
    }

    // ---- units

    fn unit(&mut self, key: Key) -> UnitId {
        if let Some(&u) = self.ids.get(&key) {
            return u;
        }
        let (u, stamp) = match &key {
            Key::Source(p) => {
                let s = stamp(p);
                (self.core.add_source(s != "absent"), s)
            }
            _ => (self.core.add_product(), "absent".to_string()),
        };
        self.add(key, stamp, false);
        u
    }

    fn add(&mut self, key: Key, stamp: String, saved: bool) {
        self.ids.insert(key.clone(), self.keys.len());
        self.keys.push(key);
        self.stamps.push(stamp);
        self.saved.push(saved);
    }

    // sees whether u's as the core has it: a source that's changed, or a
    // product that's gone (someone removed it)
    fn look(&mut self, u: UnitId) {
        match &self.keys[u] {
            Key::Source(p) => {
                let now = stamp(p);
                if now != self.stamps[u] {
                    self.core.source_changed(u, now != "absent");
                    self.stamps[u] = now;
                    self.saved[u] = false;
                }
            }
            Key::Product(p) => {
                let there = self.core.units[u].status == Status::Done
                    && self.core.units[u].version != ABSENT;
                if there && stamp(p) == "absent" {
                    self.core.forget(u);
                }
            }
            Key::Instance(_) | Key::Loaded(_) => {}
        }
    }

    // looks at u, and, the first time, at all it read, and what that read...
    // (A maker's loading, every time, as it's read by each of its jobs.) Not
    // at a source each time it's read: one that a maker reads and writes
    // too would have what it makes out of date as soon as it's made, and
    // made for ever. It's read as it was, then: the next run sees that it's
    // changed. (But for one that wasn't there: a directory just made.)
    fn look_into(&mut self, u: UnitId) {
        let mut at = vec![u];
        while let Some(v) = at.pop() {
            let source = matches!(self.keys[v], Key::Source(_));
            if !source || v != u || !self.looked.contains(&v) || self.stamps[v] == "absent" {
                self.look(v);
            }
            if self.looked.insert(v) || matches!(self.keys[v], Key::Loaded(_)) {
                at.extend(self.core.units[v].deps.iter().map(|d| d.unit));
            }
        }
    }

    // reads a unit, if it's up to date: for `by`, recorded if `record`
    fn read(&mut self, key: Key, by: By, record: bool) -> Result<(), Stop> {
        let u = self.unit(key);
        self.look_into(u);
        let fuel = self.core.units.len();
        if !matches!(self.core.check(u, fuel), Check::Fresh(_) | Check::Failed(_)) {
            return Err(Stop::For(u));
        }
        match if record {
            self.core.demand(u, by)
        } else {
            self.core.refresh(u, by)
        } {
            Demand::Ready(ABSENT) => Err(Stop::Fail(libc::ENOENT)),
            Demand::Ready(_) => Ok(()),
            _ => Err(Stop::Fail(libc::EIO)),
        }
    }

    // a source: there or not, it's the kernel that says
    fn read_source(&mut self, p: PathBuf, by: By, record: bool) {
        let _ = self.read(Key::Source(p), by, record);
    }

    // brings what's asked for up to date, then goes on with what it's for
    fn bring(&mut self, mut a: Ask) {
        while let Some(&u) = a.stack.last() {
            self.look(u);
            match self.core.refresh(u, a.by) {
                Demand::Ready(_) | Demand::Failed => {
                    a.stack.pop();
                }
                Demand::Refresh(d) => a.stack.push(d),
                Demand::Wait(t) => return self.parked.entry(t).or_default().push(a),
                Demand::Produce(t) => {
                    self.parked.entry(t).or_default().push(a);
                    let out = self.own.join("tmp").join(t.to_string());
                    let _ = remove(&out);
                    self.works.insert(t, Work { unit: u, out });
                    return self.start(t);
                }
                Demand::Deadlock => {
                    // (u waits for `by`; but if it's only for what was read
                    // last time that it's wanted, that may be read no more:
                    // make what read it, and see)
                    a.stack.pop();
                    match a.stack.last() {
                        Some(&v)
                            if matches!(
                                self.core.units[v].status,
                                Status::Done | Status::Failed
                            ) =>
                        {
                            self.core.forget(v)
                        }
                        _ => return self.interrupt(a),
                    }
                }
            }
        }
        self.todo.push(Todo::Then(a.then));
    }

    // it can't be had, for now: whoever asked gets EDEADLK, and if it's a
    // production, it's not one to keep
    fn interrupt(&mut self, a: Ask) {
        self.unwell.extend(a.by);
        match a.then {
            Then::Call(c) => reply(c.fd, c.id, libc::EDEADLK),
            Then::Start(t) => self.job_done(t, -1),
        }
    }

    fn go_on(&mut self) {
        while let Some(t) = self.todo.pop() {
            match t {
                Todo::Bring(a) => self.bring(a),
                Todo::Then(Then::Call(c)) => self.call(c),
                Todo::Then(Then::Start(t)) => self.start(t),
            }
        }
    }

    // t's done: what waits for it asks again (or, if it was interrupted, is
    // too)
    fn done(&mut self, t: TxId, interrupted: bool) {
        for a in self.parked.remove(&t).unwrap_or_default() {
            self.core.done_waiting(a.by, t);
            if interrupted {
                self.interrupt(a)
            } else {
                self.todo.push(Todo::Bring(a))
            }
        }
    }

    // ---- paths

    // what dir d's maker makes ("names"), or which instances of its template
    // d has ("instances"): a product of the maker's, kept in .makerfs, a name
    // a line
    fn list(&self, d: &Path, which: &str) -> PathBuf {
        self.own
            .join("lists")
            .join(self.rel(d))
            .join(format!("({which})"))
    }

    // of a list: its directory, and which
    fn listed(&self, p: &Path) -> Option<(PathBuf, &'static str)> {
        let p = p.strip_prefix(self.own.join("lists")).ok()?;
        let which = if p.file_name()? == "(names)" {
            "names"
        } else {
            "instances"
        };
        Some((self.tree.join(p.parent()?), which))
    }

    // where an instance that's no longer listed is kept, with all that's in
    // it, in case it is again
    fn aside(&self, d: &Path) -> PathBuf {
        self.own.join("aside").join(self.rel(d))
    }

    fn template(&mut self, d: &Path) -> Option<OsString> {
        let m = fs::metadata(d).ok()?;
        let at = (m.mtime(), m.mtime_nsec());
        if let Some((t, name)) = self.templates.get(d)
            && *t == at
        {
            return name.clone();
        }
        let name = entries(d)?
            .into_iter()
            .find(|n| is_template(n) && d.join(n).join("(maker)").is_dir());
        self.templates.insert(d.to_path_buf(), (at, name.clone()));
        name
    }

    // is what's at p a product, as we put it there?
    fn ours(&self, p: &Path) -> bool {
        self.ids
            .get(&Key::Product(p.to_path_buf()))
            .is_some_and(|&u| self.stamps[u] != "absent")
    }

    // the product p is, or is in, if it is: what people put somewhere comes
    // first, then its template's instances, then its maker's
    fn product(&mut self, p: &Path, by: By, record: bool) -> Result<Option<PathBuf>, Stop> {
        let rel = self.rel(p).to_path_buf();
        // (a maker's own, and a template as itself, are just files)
        if rel.iter().any(|c| c == "(maker)" || is_template(c)) {
            return Ok(None);
        }
        let mut d = self.tree.clone();
        for c in rel.iter() {
            let child = d.join(c);
            let there = fs::symlink_metadata(&child).ok();
            let ours = there.as_ref().is_none_or(is_placeholder) || self.ours(&child);
            if let Some(t) = self.template(&d).filter(|_| !hidden(c)) {
                if by_mkdir(&d, &t) {
                    // (once for each directory: one that's lost its maker
                    // since is being removed, by rm -r)
                    if let Some(m) = there.filter(|m| !ours && m.is_dir()) {
                        let id = (m.ino(), m.created().ok());
                        if self.by_people.insert(child.clone(), id) != Some(id) {
                            self.renew(&d, &t, &child);
                        }
                    }
                } else if ours || is_instance(&child) {
                    match self.read(Key::Instance(child.clone()), by, record) {
                        Ok(()) => self.renew(&d, &t, &child),
                        Err(Stop::Fail(libc::ENOENT)) => {}
                        Err(stop) => return Err(stop),
                    }
                }
            }
            if ours && makes(&d) && !is_instance(&child) {
                return Ok(Some(child));
            }
            if !child.is_dir() {
                return Ok(None);
            }
            d = child;
        }
        Ok(None)
    }

    // what's needed to list d: its instances there, and, for what its
    // maker makes, placeholders
    fn fill(&mut self, d: &Path, by: By, record: bool) -> Result<(), Stop> {
        if self.rel(d).iter().any(|c| c == "(maker)" || is_template(c)) {
            return Ok(());
        }
        if let Some(t) = self.template(d).filter(|t| !by_mkdir(d, t)) {
            let l = self.list(d, "instances");
            self.read(Key::Product(l.clone()), by, record)?;
            let names = lines(&l);
            for n in entries(d).unwrap_or_default() {
                if !names.contains(&n) && is_instance(&d.join(&n)) {
                    self.put_aside(&d.join(&n));
                }
            }
            for n in names {
                let i = d.join(n);
                if fs::symlink_metadata(&i).is_err() || is_instance(&i) {
                    self.renew(d, &t, &i);
                }
            }
        }
        if makes(d) {
            let l = self.list(d, "names");
            self.read(Key::Product(l.clone()), by, record)?;
            for n in lines(&l) {
                self.unmade(&d.join(n));
            }
        }
        Ok(())
    }

    // instance i of d's template t, made, or brought up to date (once)
    fn renew(&mut self, d: &Path, t: &OsStr, i: &Path) {
        if self.renewed.contains(i) && is_instance(i) {
            return;
        }
        if fs::symlink_metadata(i).is_err() {
            self.filled.insert(d.to_path_buf());
            let _ = fs::rename(self.aside(i), i);
        }
        if let Err(e) = instantiate(&d.join(t), i, &Path::new("..").join(t)) {
            die(&format!("instance {}: {e}", self.rel(i).display()));
        }
        self.renewed.insert(i.to_path_buf());
    }

    fn put_aside(&mut self, i: &Path) {
        let aside = self.aside(i);
        let _ = remove(&aside);
        let to = aside.parent().unwrap_or(&self.own);
        if let Err(e) = fs::create_dir_all(to).and_then(|_| fs::rename(i, &aside)) {
            die(&format!("putting {} aside: {e}", self.rel(i).display()));
        }
        self.filled.extend(i.parent().map(Path::to_path_buf));
        self.renewed.retain(|r| !r.starts_with(i));
    }

    // p, if there's nothing there but its maker lists it, has a placeholder
    fn unmade(&mut self, p: &Path) {
        let Some((d, n)) = p.parent().zip(p.file_name()) else {
            return;
        };
        if fs::symlink_metadata(p).is_ok() {
            return;
        }
        let names = fs::read(self.list(d, "names")).unwrap_or_default();
        let listed = |l: &[u8]| names.split(|b| *b == b'\n').any(|n| n == l);
        let made = if listed(n.as_bytes()) {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o000)
                .open(p)
                .map(|_| ())
        } else if listed(&[n.as_bytes(), b"/"].concat()) {
            fs::DirBuilder::new().mode(0o000).create(p)
        } else {
            return;
        };
        self.filled.insert(d.to_path_buf());
        if let Err(e) = made {
            die(&format!("{}: {e}", p.display()));
        }
    }

    // the first link on the way to p (or p, if it's to be followed), but
    // ours to a template: it, and where p is by it
    fn link(&self, p: &Path, follow: bool) -> Option<(PathBuf, PathBuf)> {
        let rel = p.strip_prefix(&self.tree).ok()?;
        let mut at = self.tree.clone();
        let mut parts = rel.iter();
        while let Some(c) = parts.next() {
            at.push(c);
            let rest = parts.as_path();
            if rest.as_os_str().is_empty() && !follow {
                return None;
            }
            let Ok(to) = fs::read_link(&at) else { continue };
            if to.iter().any(is_template) {
                return None;
            }
            let to = normalize(&at.parent()?.join(to).join(rest));
            return Some((at, to));
        }
        None
    }

    // ---- calls

    fn on_notif(&mut self, slot: Slot, fd: RawFd, n: seccomp_notif) {
        let (tid, state) = (n.pid as i32, &mut self.slots[slot]);
        if tid == state.thread {
            // (the worker itself, starting a job: /dev/null)
            return reply(fd, n.id, 0);
        }
        let by = group(tid).and_then(|g| match state.now {
            Use::Cmd => Some(None),
            Use::Job(t) => state.has(tid, g).then_some(Some(t)),
            Use::Forker => {
                let f = self.forkers.get(&slot)?;
                if state.leads(g) {
                    Some(f.loading)
                } else {
                    f.job_of(tid, g)
                }
            }
            Use::Idle => None,
        });
        let (mut path, does, follow) = match decode(&n) {
            Some(Some(call)) => call,
            Some(None) => return reply(fd, n.id, 0),
            None => {
                // (rather than let a read go by untracked)
                if valid(fd, n.id) {
                    eprintln!(
                        "makerfs: a call from {} whose path can't be read: refused",
                        n.pid
                    );
                    reply(fd, n.id, libc::EPERM);
                }
                return;
            }
        };
        if !valid(fd, n.id) {
            return;
        }
        // (a forker's child saying which job it is)
        if let Ok(rest) = path.strip_prefix(self.own.join("job")) {
            if let (Some(f), Ok(tx), Some(g)) = (
                self.forkers.get_mut(&slot),
                rest.to_string_lossy().parse(),
                group(n.pid as i32),
            ) && f.jobs.contains(&tx)
            {
                f.groups.insert(g, tx);
            }
            return reply(fd, n.id, libc::ENOENT);
        }
        let Some(by) = by else {
            // (left over from a job that's done: whose read would it be?)
            if self.refused.insert(n.pid) {
                eprintln!("makerfs: calls from {}, of no job: refused", n.pid);
            }
            return reply(fd, n.id, libc::EPERM);
        };
        let plain = path
            .strip_prefix(self.own.join("unrecorded"))
            .map(|p| self.tree.join(p))
            .ok();
        let quiet = plain.is_some();
        path = plain.unwrap_or(path);
        self.call(Call {
            by,
            fd,
            id: n.id,
            path,
            does,
            follow,
            quiet,
        })
    }

    fn call(&mut self, c: Call) {
        // (its production's over: no one's waiting for the answer)
        if c.by.is_some_and(|t| !self.works.contains_key(&t)) {
            return;
        }
        match self.walk(&c) {
            Ok(()) => reply(c.fd, c.id, 0),
            Err(Stop::Fail(err)) => reply(c.fd, c.id, err),
            Err(Stop::For(u)) => self.bring(Ask {
                by: c.by,
                stack: vec![u],
                then: Then::Call(c),
            }),
        }
    }

    // c's reads, through any links
    fn walk(&mut self, c: &Call) -> Result<(), Stop> {
        let (by, record) = (c.by, !c.quiet);
        let mut path = c.path.clone();
        for _ in 0..40 {
            if !path.starts_with(&self.tree) || path.starts_with(&self.own) {
                return Ok(());
            }
            let product = self.product(&path, by, record)?;
            let made = product.is_some();
            if let Some(p) = product {
                if c.does == Does::Write {
                    return Err(Stop::Fail(libc::EROFS));
                }
                self.read(Key::Product(p), by, record)?;
            }
            if let Some((at, to)) = self.link(&path, c.follow) {
                if !made {
                    self.read_source(at.join(LINK), by, record);
                }
                path = to;
                continue;
            }
            if made || c.does == Does::Write {
                return Ok(());
            }
            if c.does == Does::Open && path.is_dir() {
                self.fill(&path, by, record)?;
                if self.filled.remove(&path) {
                    let u = self.unit(Key::Source(path.join(LISTING)));
                    self.look(u);
                }
                path.push(LISTING);
            }
            self.read_source(path, by, record);
            return Ok(());
        }
        Err(Stop::Fail(libc::ELOOP))
    }

    // ---- productions

    // what names a maker's given: $NAME for each template d's in an
    // instance of
    fn vars(&self, d: &Path) -> Vec<(OsString, OsString)> {
        let mut vars = Vec::new();
        for i in d.ancestors().take_while(|i| **i != *self.tree) {
            if let (Ok(l), Some(n)) = (fs::read_link(i.join("(maker)")), i.file_name())
                && let Some(t) = l.iter().nth(1).filter(|t| is_template(t))
            {
                let t = &t.as_bytes()[1..t.len() - 1];
                vars.push((OsStr::from_bytes(t).to_os_string(), n.to_os_string()));
            }
        }
        vars
    }

    // starts t, if what it needs first is up to date
    fn start(&mut self, t: TxId) {
        let Some(w) = self.works.get(&t) else { return };
        let started = match self.keys[w.unit].clone() {
            Key::Product(p) => self.start_job(t, &p),
            Key::Instance(i) => self.start_instance(t, &i),
            Key::Loaded(dir) => {
                if let Some(&s) = self.forking.get(&dir) {
                    if self.trace {
                        eprintln!("makerfs: reload {}", self.rel(&dir).display());
                    }
                    self.retire(s);
                }
                self.forker(&dir, Some(t));
                Ok(())
            }
            Key::Source(_) => Err(Stop::Fail(libc::EIO)),
        };
        match started {
            Ok(()) => {}
            Err(Stop::For(u)) => self.bring(Ask {
                by: Some(t),
                stack: vec![u],
                then: Then::Start(t),
            }),
            Err(Stop::Fail(_)) => self.job_done(t, -1),
        }
    }

    fn start_instance(&mut self, t: TxId, i: &Path) -> Result<(), Stop> {
        let l = self.list(i.parent().unwrap_or(&self.tree), "instances");
        self.read(Key::Product(l.clone()), Some(t), true)?;
        let is = i
            .file_name()
            .is_some_and(|n| lines(&l).iter().any(|l| l == n));
        if !is && is_instance(i) {
            self.put_aside(i);
        }
        self.works.remove(&t);
        self.commit(
            t,
            is != self.is_there(t),
            is,
            if is { "instance" } else { "absent" }.to_string(),
        );
        self.done(t, false);
        Ok(())
    }

    fn start_job(&mut self, t: TxId, p: &Path) -> Result<(), Stop> {
        // (asked for by what read it last time, perhaps: its instance may
        // have to be put back first, or have gone, and it with it)
        let list = self.listed(p);
        let at = list.as_ref().map_or(p, |(d, _)| d).to_path_buf();
        let is = self.product(&at, Some(t), false)?;
        if list.is_none() && is.as_deref() != Some(p) || list.is_some() && !at.is_dir() {
            let _ = remove(&self.aside(p));
            self.job_done(t, 2);
            return Ok(());
        }
        // (the maker's, the function's, and the directory it's run in)
        let (maker, what, dir) = match self.listed(p) {
            None => {
                let dir = p.parent().unwrap_or(&self.tree).to_path_buf();
                (dir.join("(maker)"), "make", dir)
            }
            Some((dir, "names")) => (dir.join("(maker)"), "names", dir),
            Some((dir, _)) => {
                let of = self.template(&dir).unwrap_or_default();
                (dir.join(of).join("(maker)"), "instances", dir)
            }
        };
        let name = if what == "make" {
            p.file_name().unwrap_or_default()
        } else {
            OsStr::new("")
        };
        let out = self.works[&t].out.clone();
        let vars = self.vars(&dir);
        // (a job's a line of fields: one with a tab or a newline in it is
        // make's, if any)
        let mut job = format!("{t}\t{what}").into_bytes();
        for f in [dir.as_os_str(), name, out.as_os_str()] {
            job.push(b'\t');
            job.extend(f.as_bytes());
        }
        for (k, v) in &vars {
            job.push(b'\t');
            job.extend([k.as_bytes(), b"=", v.as_bytes()].concat());
        }
        let fields = 5 + vars.len();
        let plain = job.split(|b| *b == b'\t').count() == fields && !job.contains(&b'\n');
        job.push(b'\n');
        let python = self.fork && plain && maker.join("maker.py").exists();
        let slot = if python {
            Some(self.loaded(t, &maker)?)
        } else {
            None
        };
        if self.trace {
            match what {
                "make" => eprintln!("makerfs: make {}", self.rel(p).display()),
                _ => eprintln!("makerfs: {what} {}", self.rel(&dir).display()),
            }
        }
        if let Some(s) = slot {
            if let Some(f) = self.forkers.get_mut(&s) {
                f.jobs.insert(t);
            }
            self.send(s, job);
            return Ok(());
        }
        let program = maker.join(what);
        if what != "make" && !program.exists() {
            // (it doesn't say: none)
            self.read_source(program, Some(t), true);
            self.read_source(maker.join("maker.py"), Some(t), true);
            if let Err(e) = fs::write(&out, "") {
                die(&format!("{}: {e}", out.display()));
            }
            self.job_done(t, 0);
            return Ok(());
        }
        let mut cmd = Command::new(program);
        let stderr = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .unwrap_or_else(|e| die(&format!("dup: {e}")));
        if what == "make" {
            cmd.arg(name);
        }
        ours_in(&mut cmd, &dir, true);
        cmd.env("OUT", out).envs(vars);
        cmd.stdin(Stdio::null()).stdout(stderr);
        self.run(Use::Job(t), Job::Run(cmd));
        Ok(())
    }

    // the forker for a job of maker's, which reads its loading (or its
    // version, if it says one: that stands for it)
    fn loaded(&mut self, t: TxId, maker: &Path) -> Result<Slot, Stop> {
        // (an instance's maker's its template's: one process for all)
        let maker = fs::canonicalize(maker).unwrap_or(maker.to_path_buf());
        let dir = maker.parent().unwrap_or(&maker).to_path_buf();
        let version = maker.join("version");
        let says = version.exists();
        if says {
            self.read_source(version, Some(t), true);
        }
        self.read(Key::Loaded(dir.clone()), Some(t), !says)?;
        Ok(match self.forking.get(&dir) {
            Some(&s) => s,
            None => self.forker(&dir, None),
        })
    }

    // a new version for t's unit, if it's changed: it's `stamp`, now
    fn commit(&mut self, t: TxId, changed: bool, present: bool, stamp: String) {
        let u = self.core.txs[t].unit;
        self.core.commit(t, changed, present);
        self.stamps[u] = stamp;
        self.keep(u);
    }

    // was t's unit there (or an instance, ...), before?
    fn is_there(&self, t: TxId) -> bool {
        self.core.units[self.core.txs[t].unit].version != ABSENT
    }

    // t's job exited, with `code`
    fn job_done(&mut self, t: TxId, code: i32) {
        let Some(Work { unit: u, out }) = self.works.remove(&t) else {
            return;
        };
        let key = self.keys[u].clone();
        let Key::Product(p) = key else {
            // (a maker's loading; or an instance's list failed)
            self.saved[u] = false;
            let unwell = self.unwell.remove(&t);
            if unwell {
                self.core.abort(t);
            } else if code == 0 {
                self.commit(t, true, true, "loaded".to_string());
            } else {
                self.core.fail(t);
            }
            return self.done(t, unwell);
        };
        let list = self.listed(&p);
        let what = match &list {
            Some((d, which)) => format!("{}'s {which}", self.rel(d).display()),
            None => self.rel(&p).display().to_string(),
        };
        if self.unwell.remove(&t) {
            // (not its failure: not kept)
            let _ = remove(&out);
            eprintln!("makerfs: {what}: interrupted (EDEADLK)");
            self.core.abort(t);
            self.saved[u] = false;
            return self.done(t, true);
        }
        let bad = |n: &OsString| hidden(n) || n.as_bytes().contains(&b'/');
        let names = if list.is_some() {
            lines(&out)
        } else {
            Vec::new()
        };
        let code = match names.iter().find(|n| bad(n)) {
            Some(n) => {
                eprintln!("makerfs: {what}: {n:?} isn't a name");
                -1
            }
            None => code,
        };
        if code != 0 || !out.exists() {
            let _ = remove(&out);
            // (only ours: someone may have put something there just now)
            self.take_away(&p);
            self.unmade(&p);
            if code == 2 && list.is_none() {
                self.commit(t, self.is_there(t), false, "absent".to_string());
            } else {
                eprintln!("makerfs: {what}: failed ({code})");
                self.core.fail(t);
                self.saved[u] = false;
            }
            return self.done(t, false);
        }
        if let Some((d, which)) = &list {
            // (what it no longer lists goes, if it made it)
            for n in lines(&p)
                .into_iter()
                .filter(|n| *which == "names" && !names.contains(n))
            {
                self.take_away(&d.join(n));
            }
            if let Err(e) = fs::create_dir_all(p.parent().unwrap_or(&self.own)) {
                die(&format!("{what}: {e}"));
            }
        } else {
            self.made.insert(u);
        }
        // (early cutoff: made the same, the old one's kept, its version too)
        let changed = !self.is_there(t) || !same(&p, &out);
        // (recorded before it's put there: killed in between, what's there
        // isn't what was recorded, so it's made again)
        self.commit(t, changed, true, made(if changed { &out } else { &p }));
        if changed {
            if let Err(e) = self.put(&out, &p) {
                die(&format!("{what}: {e}"));
            }
        } else {
            let _ = remove(&out);
            self.same += list.is_none() as usize;
        }
        self.done(t, false)
    }

    // removes the product at p, or its placeholder
    fn take_away(&mut self, p: &Path) {
        if self.ours(p) || fs::symlink_metadata(p).is_ok_and(|m| is_placeholder(&m)) {
            let _ = remove(p);
            self.filled.extend(p.parent().map(Path::to_path_buf));
        }
        if let Some(&u) = self.ids.get(&Key::Product(p.to_path_buf())) {
            self.stamps[u] = "absent".to_string();
        }
    }

    // out, put at p, over what's there
    fn put(&self, out: &Path, p: &Path) -> std::io::Result<()> {
        let dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
        if !dir(out) && !dir(p) {
            return fs::rename(out, p);
        }
        let gone = self.own.join("gone");
        let _ = remove(&gone);
        match fs::symlink_metadata(p) {
            // (one that can't be written can't be renamed either)
            Ok(m) if is_placeholder(&m) => remove(p)?,
            Ok(_) => fs::rename(p, &gone)?,
            Err(_) => {}
        }
        fs::rename(out, p)?;
        let _ = remove(&gone);
        Ok(())
    }

    // ---- workers, and forkers

    // gives a worker (an idle one, else a new one) a job
    fn run(&mut self, now: Use, job: Job) -> Slot {
        let s = self.idle.pop().unwrap_or_else(|| {
            self.slots.push(SlotState {
                jobs: worker(self.slots.len(), self.events.clone()),
                now: Use::Idle,
                thread: 0,
                leader: None,
            });
            self.slots.len() - 1
        });
        (self.slots[s].now, self.slots[s].leader) = (now, None);
        if self.slots[s].jobs.send(job).is_err() {
            die("a worker's gone");
        }
        s
    }

    fn forker(&mut self, dir: &Path, loading: By) -> Slot {
        if self.trace {
            eprintln!("makerfs: load {}", self.rel(dir).display());
        }
        // (-P: not what's in the current directory, its products, as modules)
        let mut cmd = Command::new("python3");
        ours_in(&mut cmd, dir, false);
        cmd.args(["-P", "-c", FORK])
            .env("MAKERFS_JOB", self.own.join("job"));
        let s = self.run(Use::Forker, Job::Fork(cmd));
        let f = Forker {
            dir: dir.to_path_buf(),
            loading,
            stdin: None,
            queued: Vec::new(),
            groups: HashMap::new(),
            jobs: HashSet::new(),
            retiring: false,
        };
        self.forkers.insert(s, f);
        self.forking.insert(dir.to_path_buf(), s);
        s
    }

    fn send(&mut self, s: Slot, job: Vec<u8>) {
        let Some(f) = self.forkers.get_mut(&s) else {
            return;
        };
        match &mut f.stdin {
            // (a failure's seen as the forker's exit)
            Some(i) => {
                let _ = i.write_all(&job).and_then(|_| i.flush());
            }
            None => f.queued.push(job),
        }
    }

    // (its stdin closed once it has no job: it exits then)
    fn retire(&mut self, s: Slot) {
        if let Some(f) = self.forkers.get_mut(&s) {
            f.retiring = true;
            if f.jobs.is_empty() {
                f.stdin = None;
            }
        }
    }

    fn on_forker_up(&mut self, s: Slot, stdin: ChildStdin, stdout: ChildStdout) {
        answers(s, stdout, self.events.clone());
        let Some(f) = self.forkers.get_mut(&s) else {
            return;
        };
        f.stdin = Some(stdin);
        for job in std::mem::take(&mut f.queued) {
            self.send(s, job);
        }
        if self.forkers[&s].retiring {
            self.retire(s);
        }
    }

    // a forker's job done, or it's loaded its maker
    fn on_reply(&mut self, s: Slot, tx: TxId, code: i32) {
        let Some(f) = self.forkers.get_mut(&s) else {
            return;
        };
        if tx == LOADED {
            if let Some(t) = f.loading.take() {
                self.job_done(t, 0);
            }
            return;
        }
        if !f.jobs.remove(&tx) {
            return;
        }
        reap();
        f.groups.retain(|_, t| *t != tx);
        let retiring = f.retiring;
        self.job_done(tx, code);
        if retiring {
            self.retire(s);
        }
    }

    // a worker's command exited
    fn on_exit(&mut self, s: Slot, code: i32) {
        reap();
        match std::mem::replace(&mut self.slots[s].now, Use::Idle) {
            Use::Cmd => self.finish(code),
            Use::Job(t) => self.job_done(t, code),
            Use::Forker => {
                if let Some(f) = self.forkers.remove(&s) {
                    if self.forking.get(&f.dir) == Some(&s) {
                        self.forking.remove(&f.dir);
                    }
                    for g in f.groups.keys() {
                        unsafe { libc::killpg(*g, libc::SIGKILL) };
                    }
                    if !f.jobs.is_empty() || f.loading.is_some() {
                        eprintln!(
                            "makerfs: {}'s maker.py exited ({code})",
                            self.rel(&f.dir).display()
                        );
                    }
                    for t in f.jobs.into_iter().chain(f.loading) {
                        self.job_done(t, -1);
                    }
                }
            }
            Use::Idle => {}
        }
        self.idle.push(s);
    }

    fn finish(&mut self, code: i32) -> ! {
        let tmp = self.own.join("deps.tmp");
        let all: String = (0..self.keys.len()).map(|u| self.line(u)).collect();
        if let Err(e) =
            fs::write(&tmp, all + ".\n").and_then(|_| fs::rename(&tmp, self.own.join("deps")))
        {
            die(&format!("saving: {e}"));
        }
        // (those that were looked at, and up to date already)
        let fresh = self
            .keys
            .iter()
            .zip(&self.core.units)
            .enumerate()
            .filter(|(u, (k, unit))| {
                matches!(k, Key::Product(p) if !p.starts_with(&self.own))
                    && unit.verified_at != 0
                    && unit.version != ABSENT
                    && !self.made.contains(u)
            });
        eprintln!(
            "makerfs: made {} ({} the same), {} fresh",
            self.made.len(),
            self.same,
            fresh.count()
        );
        std::process::exit(if code < 0 { 1 } else { code })
    }

    // ---- the units, kept in TREE/.makerfs/deps

    // u, as it's kept: "U unit kind version stamp path", and, for what's
    // made and up to date as far as it knows, "R unit", with what it read,
    // UNIT:VERSION. (One with no R is to be made.)
    fn line(&self, u: UnitId) -> String {
        let unit = &self.core.units[u];
        let (kind, path) = self.keys[u].parts();
        let mut s = format!(
            "U {u} {kind} {} {} {}\n",
            unit.version,
            self.stamps[u],
            path.display()
        );
        if kind != 'S' && unit.status == Status::Done {
            s += &format!("R {u}");
            for d in &unit.deps {
                s += &format!(" {}:{}", d.unit, d.version);
            }
            s.push('\n');
        }
        s
    }

    // adds u to the file, with what it read that's not there as it is now;
    // and ".", at the end (without it, it wasn't all written: not kept).
    // (finish writes it whole)
    fn keep(&mut self, u: UnitId) {
        self.saved[u] = false;
        let mut s = String::new();
        let read: Vec<UnitId> = self.core.units[u].deps.iter().map(|d| d.unit).collect();
        for d in read.into_iter().chain([u]) {
            if !std::mem::replace(&mut self.saved[d], true) {
                s += &self.line(d);
            }
        }
        if let Err(e) = self.file.write_all((s + ".\n").as_bytes()) {
            die(&format!("saving: {e}"));
        }
    }

    // the units an earlier run kept; those whose files aren't as they were
    // then have changed
    fn load(&mut self) {
        let Ok(text) = fs::read_to_string(self.own.join("deps")) else {
            return;
        };
        // (its key, version and stamp, and, if it's made, what it read)
        type Kept = (Key, Version, String, Option<Vec<Dep>>);
        let mut kept: Vec<Option<Kept>> = Vec::new();
        for group in text
            .split_inclusive("\n.\n")
            .filter(|g| g.ends_with("\n.\n"))
        {
            for line in group.lines() {
                let mut f = line.splitn(6, ' ');
                let (what, Some(Ok(u))) = (f.next(), f.next().map(str::parse::<usize>)) else {
                    continue;
                };
                match (what, f.next(), f.next(), f.next(), f.next()) {
                    (Some("U"), Some(kind), Some(version), Some(stamp), Some(path)) => {
                        let p = PathBuf::from(path);
                        let key = match kind {
                            "S" => Key::Source(p),
                            "P" => Key::Product(p),
                            "I" => Key::Instance(p),
                            _ => Key::Loaded(p),
                        };
                        kept.resize_with(kept.len().max(u + 1), || None);
                        kept[u] = Some((
                            key,
                            version.parse().unwrap_or(ABSENT),
                            stamp.to_string(),
                            None,
                        ));
                    }
                    _ => {
                        let reads = line.split(' ').skip(2).filter_map(|r| {
                            let (unit, version) = r.split_once(':')?;
                            Some(Dep {
                                unit: unit.parse().ok()?,
                                version: version.parse().ok()?,
                            })
                        });
                        if let Some(Some((.., deps))) = kept.get_mut(u) {
                            *deps = Some(reads.collect());
                        }
                    }
                }
            }
        }
        let (mut units, mut changed, mut clock) = (Vec::new(), Vec::new(), 1);
        for (u, k) in kept.into_iter().enumerate() {
            // (one that was never kept: nothing read it)
            let none = || {
                (
                    Key::Loaded(PathBuf::new()),
                    ABSENT,
                    "absent".to_string(),
                    None,
                )
            };
            let (key, version, stamp, deps) = k.unwrap_or_else(none);
            let done = deps.is_some();
            let mut unit = Unit {
                kind: if matches!(key, Key::Source(_)) {
                    Kind::Source
                } else {
                    Kind::Product
                },
                version,
                status: if done || matches!(key, Key::Source(_)) {
                    Status::Done
                } else {
                    Status::Missing
                },
                deps: deps.unwrap_or_default(),
                verified_at: 0,
            };
            clock = unit
                .deps
                .iter()
                .map(|d| d.version)
                .fold(clock.max(version), Version::max);
            let mut stamp = stamp;
            match &key {
                Key::Source(p) => {
                    let now = self::stamp(p);
                    // (or it would be a product, now)
                    if now != stamp || now == "absent" && self.could_be_made(p) {
                        changed.push((u, now != "absent" || stamp == "absent"));
                        stamp = now;
                    }
                }
                Key::Product(p) => {
                    let place = |p: &Path| {
                        if p.exists() {
                            p.to_path_buf()
                        } else {
                            self.aside(p)
                        }
                    };
                    let now = made(&place(p));
                    // (set aside, its instance's link to its maker is broken)
                    let makes = p.starts_with(&self.own)
                        || p.parent().is_some_and(|d| makes(d) || !d.exists());
                    if !makes || stamp == "absent" && now != "absent" {
                        // (it's someone's: as a source that's changed)
                        unit.kind = Kind::Source;
                        unit.status = Status::Done;
                        unit.deps = Vec::new();
                        changed.push((u, true));
                        stamp = "absent".to_string();
                    } else if now != stamp {
                        // (it isn't as it was made: so nor is it at that
                        // version)
                        unit.status = Status::Missing;
                        unit.version = ABSENT;
                        unit.deps = Vec::new();
                    }
                }
                Key::Instance(_) | Key::Loaded(_) => {}
            }
            let theirs = unit.kind == Kind::Source && !matches!(key, Key::Source(_));
            units.push(unit);
            if theirs {
                // (if it's a product again, that's another)
                self.keys.push(Key::Source(PathBuf::new()));
                self.stamps.push(stamp);
                self.saved.push(false);
            } else {
                self.add(key, stamp, true);
            }
        }
        self.core = Core::restore(units, clock);
        for (u, present) in changed {
            self.core.source_changed(u, present);
            self.saved[u] = false;
        }
    }

    // p isn't there: would it be a maker's, if it were asked for?
    fn could_be_made(&self, p: &Path) -> bool {
        let rel = self.rel(p);
        if rel.iter().any(|c| c == "(maker)" || is_template(c)) {
            return false;
        }
        p.ancestors()
            .find(|a| a.parent().is_some_and(|d| d.is_dir()))
            .and_then(|a| a.parent())
            .is_some_and(makes)
    }
}

// TREE is this process's, till it exits: a second makerfs waits. Each has the
// records as it read them, and writes them all when it ends: two at once, and
// the last to end would drop what the other made, which would be taken for
// someone's own, and never made again. (What's run here doesn't hold it:
// it's closed at an exec.)
fn lock(own: &Path) -> std::io::Result<fs::File> {
    let f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(own.join("lock"))?;
    match f.try_lock() {
        Ok(()) => return Ok(f),
        Err(fs::TryLockError::WouldBlock) => {}
        Err(fs::TryLockError::Error(e)) => return Err(e),
    }
    eprintln!("makerfs: waiting for another makerfs on this tree to end");
    f.lock()?;
    Ok(f)
}

// (in the environment of all that's run here)
const INSIDE: &str = "MAKERFS_INSIDE";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let trace = args.first().is_some_and(|a| a == "--trace");
    let args = &args[trace as usize..];
    let (Some(tree), Some("--"), Some(_)) =
        (args.first(), args.get(1).map(|s| s.as_str()), args.get(2))
    else {
        die("usage: makerfs [--trace] TREE -- CMD [ARG...]")
    };
    // (it can't have a listener of its own; and on the same tree, would wait
    // for the one it's in for ever)
    if std::env::var_os(INSIDE).is_some() {
        die("can't be run under makerfs");
    }
    let tree = fs::canonicalize(tree).unwrap_or_else(|e| die(&format!("{tree}: {e}")));
    let own = tree.join(".makerfs");
    if let Err(e) = fs::create_dir_all(own.join("tmp")) {
        die(&format!("{}: {e}", own.display()));
    }
    let _lock = lock(&own).unwrap_or_else(|e| die(&format!("{}: {e}", own.join("lock").display())));
    if fs::symlink_metadata(own.join("unrecorded")).is_err()
        && let Err(e) = symlink("..", own.join("unrecorded"))
    {
        die(&format!("{}: {e}", own.display()));
    }
    // (Python writes no caches of what it compiles: in a (maker) they'd
    // change the tree, and elsewhere go unrecorded, though one may be out of
    // date: it's taken for its source's if the size and the second are)
    unsafe {
        std::env::set_var("PYTHONDONTWRITEBYTECODE", "1");
        std::env::set_var(INSIDE, "1");
    }
    // (what a maker leaves running, once it's gone, is ours, not init's: so
    // we're still its ancestor, and can read its memory with ptrace_scope 1)
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        die(&format!("subreaper: {}", std::io::Error::last_os_error()));
    }
    let file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(own.join("deps"));
    let file = file.unwrap_or_else(|e| die(&format!("{}: {e}", own.display())));
    let (events, rx) = channel();
    let mut sup = Sup {
        tree,
        own,
        trace,
        fork: std::env::var_os("MAKERFS_NO_FORK").is_none(),
        core: Core::new(),
        ids: HashMap::new(),
        keys: Vec::new(),
        stamps: Vec::new(),
        saved: Vec::new(),
        file,
        works: HashMap::new(),
        parked: HashMap::new(),
        unwell: HashSet::new(),
        todo: Vec::new(),
        events: events.clone(),
        slots: Vec::new(),
        idle: Vec::new(),
        forkers: HashMap::new(),
        forking: HashMap::new(),
        refused: HashSet::new(),
        templates: HashMap::new(),
        renewed: HashSet::new(),
        by_people: HashMap::new(),
        looked: HashSet::new(),
        filled: HashSet::new(),
        made: HashSet::new(),
        same: 0,
    };
    sup.load();
    let mut cmd = Command::new(&args[2]);
    cmd.args(&args[3..]);
    ours_in(&mut cmd, Path::new("."), true);
    leave_ctrl_c();
    sup.run(Use::Cmd, Job::Cmd(cmd));
    for ev in rx {
        match ev {
            Event::Listener(s, fd, thread) => {
                sup.slots[s].thread = thread;
                reader(s, fd, events.clone())
            }
            Event::Notif(s, fd, n) => sup.on_notif(s, fd, n),
            // (a worker's thread is gone: not expected)
            Event::Hup(fd) => {
                unsafe { libc::close(fd) };
            }
            Event::Done(s, code) => sup.on_exit(s, code),
            Event::ForkerUp(s, i, o) => sup.on_forker_up(s, i, o),
            Event::Reply(s, tx, code) => sup.on_reply(s, tx, code),
        }
        sup.go_on();
    }
}
