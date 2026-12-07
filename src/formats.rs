// generated from schema/formats.scala by schema/generate.scala (make schema): don't edit
// (not every format's makerfs's to use: some are the tools')
#![allow(dead_code)]

/// WORKSPACE/store.json: the workspace's superblock (as a file system's),
/// what says a directory is a makerfs workspace (see src/main.rs, META).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Store {
    /// where it's mounted, absolute, while it is; null when it isn't (a
    /// path when makerfs starts: a run that didn't end cleanly)
    pub mount_path: Option<String>,
    /// its format's (MAJOR, MINOR): a major's change is one an older
    /// makerfs couldn't read; a minor's, one it could
    pub version: (i64, i64),
    /// what a newer minor added: kept as it is when it's written again
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// makerfs's settings: every one, with its default (makerfs has none of its
/// own). Copied beside the program when it's built (build.rs) and
/// installed (make install). Over them, in order: ./local.toml's [makerfs]
/// table, the environment's makerfs.KEY=VALUE, and the command line (see
/// src/main.rs, settings). "" is a setting not set. Relative paths are from
/// where makerfs is run. Under mpod, workspace and memory are mpod's (given
/// on makerfs's command line).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Makerfs {
    /// The workspace: a directory of tree (the tree to mount, or a link to it,
    /// put there by hand), mount (where it's mounted), store, log and
    /// store.json (made by makerfs). On the command line: WORKSPACE.
    pub workspace: String,
    /// The most memory the makers, and all they run, may use together: a size
    /// (K, M, G and T are powers of 1024), or "none"; "": three quarters of the
    /// machine's (with systemd; without it, no cap).
    pub memory: String,
    /// Empty the store first (--clean).
    pub clean: bool,
    /// Drop from the store first what no current listing reaches (--prune).
    pub prune: bool,
    /// Refresh these clocks (MOUNT/.clock/*) at the start, so what read them is
    /// made again (--refresh CLOCK, again for each).
    pub refresh: Vec<String>,
    /// Refresh all of them (--refresh-all).
    #[serde(rename = "refresh-all")]
    pub refresh_all: bool,
    /// Make every failure kept again when it's next asked for (--retry-failed).
    #[serde(rename = "retry-failed")]
    pub retry_failed: bool,
    /// The makers' Python: a program found on the PATH, or a path to one (a
    /// venv's bin/python, say), relative to where makerfs is run. It's run
    /// once at the start (--version), and makerfs stops if it can't be
    /// (--python).
    pub python: String,
}

/// mdeps's settings: every one, with its default (mdeps has none of its own).
/// Over them, in order: ./local.toml's [mdeps] table, the environment's
/// mdeps.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mdeps is run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mdeps {
    /// The workspace (WORKSPACE on the command line).
    pub workspace: String,
    /// The path in the workspace's mount, from its top, to show what it was
    /// made from (PATH on the command line; required).
    pub path: String,
    /// The other way: what read PATH, and what read that (--up).
    pub up: bool,
    /// How many levels; -1: all (--depth).
    pub depth: i64,
    /// Every read, on a line of its own (--all).
    pub all: bool,
}

/// mpod's settings: every one, with its default (mpod has none of its own).
/// Over them, in order: ./local.toml's [mpod] table, the environment's
/// mpod.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mpod is run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mpod {
    /// What to run in: an image, published or local (--image); one of it and
    /// dockerfile is required.
    pub image: String,
    /// Or what to run in, made from a Dockerfile (DOCKERFILE on the command
    /// line, without an image).
    pub dockerfile: String,
    /// Pull the image, even if it's here: a newer :latest (--pull).
    pub pull: bool,
    /// The script run in the mount (required; SCRIPT on the command line).
    /// (The tree makerfs mounts is the workspace's: WORKSPACE/tree, the tree
    /// or a link to it.)
    pub script: String,
    /// The script's arguments (ARG... on the command line, after SCRIPT; the
    /// command line's DOCKERFILE SCRIPT ARG... are all or none).
    pub args: Vec<String>,
    /// The workspace: the store, the logs, and the mount. On ZFS, the file
    /// system it's on is snapshotted before each run (--workspace).
    pub workspace: String,
    /// Of mpod's snapshots, keep the newest this many (--keep); with
    /// keep-days's, the rest are destroyed (none taken by hand).
    pub keep: i64,
    /// Of mpod's snapshots, keep the newest of each of the last this many
    /// days, UTC (--keep-days).
    #[serde(rename = "keep-days")]
    pub keep_days: i64,
    /// The most memory the container may use, as podman takes it ("40g");
    /// "": three quarters of the machine's (--memory).
    pub memory: String,
    /// Once the script ends, stop makerfs at once if it hasn't stopped after
    /// this many seconds; 0: wait for it (--timeout).
    pub timeout: f64,
    /// Host directories or files shared, read-only: HOST, or HOST:PATH (where
    /// it is in the container; --share, again for each).
    pub share: Vec<String>,
    /// Directories first on PATH, for makerfs and all it runs: a toolchain of
    /// the host's, shared with share (--path, again for each).
    pub path: Vec<String>,
}

/// mrmdir's settings: every one, with its default (mrmdir has none of its
/// own). Over them, in order: ./local.toml's [mrmdir] table, the
/// environment's mrmdir.KEY=VALUE, and the command line (see
/// tools/mconfig.py). Relative paths are from where mrmdir is run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mrmdir {
    /// The directories to remove (required). On the command line: DIR...
    pub dir: Vec<String>,
    /// How many processes remove at once (-j; 0: one to each core). Past 8 or
    /// so they mostly wait on each other (in the kernel; ZFS's), so more slows it.
    pub jobs: i64,
    /// What it's doing, as top shows it (-v).
    pub verbose: bool,
    /// Roll a ZFS file system back to its @empty snapshot (to empty it in an
    /// instant) even if that destroys snapshots newer than it, mpod's say
    /// (--drop-snapshots).
    #[serde(rename = "drop-snapshots")]
    pub drop_snapshots: bool,
}

/// msetup's settings: every one, with its default (msetup has none of its
/// own). Over them, in order: ./local.toml's [msetup] table, the
/// environment's msetup.KEY=VALUE, and the command line (see
/// tools/mconfig.py). "" is a setting not set. Relative paths are from where
/// msetup is run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Msetup {
    /// The makerfs repository, REPO[#BRANCH]; "": the origin of the checkout
    /// msetup is in, at its branch (--makerfs).
    pub makerfs: String,
    /// The accounts with a mount, NAME=REPO[#BRANCH]: each over REPO's tree
    /// (--account, again for each).
    pub account: Vec<String>,
    /// The ZFS pool (--pool).
    pub pool: String,
    /// The machine's name; "": its short host name (--machine).
    pub machine: String,
    /// Enable and start each account's makerfs (--start).
    pub start: bool,
    /// Say what would be done, and do nothing (--dry-run).
    #[serde(rename = "dry-run")]
    pub dry_run: bool,
}

/// mstat's settings: every one, with its default (mstat has none of its own).
/// Over them, in order: ./local.toml's [mstat] table, the environment's
/// mstat.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mstat is run. On the
/// command line: WORKSPACE [INTERVAL [COUNT]].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mstat {
    /// The workspace whose mount (WORKSPACE/mount) to count.
    pub workspace: String,
    /// Seconds between lines; 0: one line, what it did since it was mounted
    /// (INTERVAL).
    pub interval: f64,
    /// How many lines; 0: until ^C (COUNT).
    pub count: i64,
    /// A line per kind of request too (-o).
    pub o: bool,
    /// Each line's time first (-t).
    pub t: bool,
    /// Not the first line, what it did since it was mounted (-y).
    pub y: bool,
}

/// mstop's settings: every one, with its default (mstop has none of its own).
/// Over them, in order: ./local.toml's [mstop] table, the environment's
/// mstop.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mstop is run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mstop {
    /// The workspace whose makerfs to stop; "": the only makerfs mounted
    /// (WORKSPACE on the command line).
    pub workspace: String,
    /// If it hasn't stopped after this many seconds, stop it at once (what's
    /// still being made is killed, to be made at the next run); 0: wait
    /// (--timeout).
    pub timeout: f64,
}

/// mtop's settings: every one, with its default (mtop has none of its own).
/// Over them, in order: ./local.toml's [mtop] table, the environment's
/// mtop.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mtop is run.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mtop {
    /// The workspace whose mount (WORKSPACE/mount) to watch (WORKSPACE on the
    /// command line).
    pub workspace: String,
    /// Print it once, no screen redrawn (--once).
    pub once: bool,
    /// How often to redraw, in seconds (-n).
    pub n: f64,
}

/// mtree's settings: every one, with its default (mtree has none of its own).
/// Over them, in order: ./local.toml's [mtree] table, the environment's
/// mtree.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mtree is run. On the
/// command line: WORKSPACE [PATH].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mtree {
    /// The workspace (WORKSPACE).
    pub workspace: String,
    /// The path in its store to draw; "": all of it (PATH).
    pub path: String,
    /// Only this many levels; 0: all of them (-L).
    pub depth: i64,
    /// Directories only (-d).
    pub dirs: bool,
    /// Sizes, on disk (-s).
    pub sizes: bool,
}

/// mzfs's settings: every one, with its default (mzfs has none of its own).
/// Over them, in order: ./local.toml's [mzfs] table, the environment's
/// mzfs.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
/// setting not set. Relative paths are from where mzfs is run. On the
/// command line: DATASET [MOUNTPOINT [OWNER]].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mzfs {
    /// The ZFS file system to make, and its parents if they're missing
    /// (required; DATASET).
    pub dataset: String,
    /// Where it's mounted; "": ZFS's own, /POOL/... (MOUNTPOINT).
    pub mountpoint: String,
    /// Who owns it, and its snapshots; "": the user logged in, the one who ran
    /// sudo if it's run by sudo (OWNER).
    pub owner: String,
}

/// the programs with settings: local.toml's tables, a table each, and no other
#[rustfmt::skip] // (one a line, however many)
pub const TOOLS: [&str; 10] = [
    "makerfs",
    "mdeps",
    "mpod",
    "mrmdir",
    "msetup",
    "mstat",
    "mstop",
    "mtop",
    "mtree",
    "mzfs",
];
