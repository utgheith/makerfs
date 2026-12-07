// The formats makerfs shares, what its programs (makerfs, in Rust; the
// tools, in Python) read and write: their bindings, src/formats.rs and
// tools/mformats.py, are generated from these (see generate.scala).

// WORKSPACE/store.json: the workspace's superblock (as a file system's),
// what says a directory is a makerfs workspace (see src/main.rs, META).
case class Store(
    // where it's mounted, absolute, while it is; null when it isn't (a
    // path when makerfs starts: a run that didn't end cleanly)
    mount_path: Option[String],
    // its format's (MAJOR, MINOR): a major's change is one an older
    // makerfs couldn't read; a minor's, one it could
    version: (Long, Long),
    // what a newer minor added: kept as it is when it's written again
    rest: Rest
) derives Generator

// makerfs's settings: every one, with its default (makerfs has none of its
// own). Copied beside the program when it's built (build.rs) and
// installed (make install). Over them, in order: ./local.toml's [makerfs]
// table, the environment's makerfs.KEY=VALUE, and the command line (see
// src/main.rs, settings). "" is a setting not set. Relative paths are from
// where makerfs is run. Under mpod, workspace and memory are mpod's (given
// on makerfs's command line).
case class Makerfs(
    // The workspace: a directory of tree (the tree to mount, or a link to it,
    // put there by hand), mount (where it's mounted), store, log and
    // store.json (made by makerfs). On the command line: WORKSPACE.
    workspace: String = "workspace",
    // The most memory the makers, and all they run, may use together: a size
    // (K, M, G and T are powers of 1024), or "none"; "": three quarters of the
    // machine's (with systemd; without it, no cap).
    memory: String = "",
    // Empty the store first (--clean).
    clean: Boolean = false,
    // Drop from the store first what no current listing reaches (--prune).
    prune: Boolean = false,
    // Refresh these clocks (MOUNT/.clock/*) at the start, so what read them is
    // made again (--refresh CLOCK, again for each).
    refresh: List[String] = Nil,
    // Refresh all of them (--refresh-all).
    `refresh-all`: Boolean = false,
    // Make every failure kept again when it's next asked for (--retry-failed).
    `retry-failed`: Boolean = false,
    // The makers' Python: a program found on the PATH, or a path to one (a
    // venv's bin/python, say), relative to where makerfs is run. It's run
    // once at the start (--version), and makerfs stops if it can't be
    // (--python).
    python: String = "python3"
) derives Generator

// mdeps's settings: every one, with its default (mdeps has none of its own).
// Over them, in order: ./local.toml's [mdeps] table, the environment's
// mdeps.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mdeps is run.
case class Mdeps(
    // The workspace (WORKSPACE on the command line).
    workspace: String = "workspace",
    // The path in the workspace's mount, from its top, to show what it was
    // made from (PATH on the command line; required).
    path: String = "",
    // The other way: what read PATH, and what read that (--up).
    up: Boolean = false,
    // How many levels; -1: all (--depth).
    depth: Long = -1,
    // Every read, on a line of its own (--all).
    all: Boolean = false
) derives Generator

// mpod's settings: every one, with its default (mpod has none of its own).
// Over them, in order: ./local.toml's [mpod] table, the environment's
// mpod.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mpod is run.
case class Mpod(
    // What to run in: an image, published or local (--image); one of it and
    // dockerfile is required.
    image: String = "",
    // Or what to run in, made from a Dockerfile (DOCKERFILE on the command
    // line, without an image).
    dockerfile: String = "",
    // Pull the image, even if it's here: a newer :latest (--pull).
    pull: Boolean = false,
    // The script run in the mount (required; SCRIPT on the command line).
    // (The tree makerfs mounts is the workspace's: WORKSPACE/tree, the tree
    // or a link to it.)
    script: String = "",
    // The script's arguments (ARG... on the command line, after SCRIPT; the
    // command line's DOCKERFILE SCRIPT ARG... are all or none).
    args: List[String] = Nil,
    // The workspace: the store, the logs, and the mount. On ZFS, the file
    // system it's on is snapshotted before each run (--workspace).
    workspace: String = "workspace",
    // Of mpod's snapshots, keep the newest this many (--keep); with
    // keep-days's, the rest are destroyed (none taken by hand).
    keep: Long = 20,
    // Of mpod's snapshots, keep the newest of each of the last this many
    // days, UTC (--keep-days).
    `keep-days`: Long = 7,
    // The most memory the container may use, as podman takes it ("40g");
    // "": three quarters of the machine's (--memory).
    memory: String = "",
    // Once the script ends, stop makerfs at once if it hasn't stopped after
    // this many seconds; 0: wait for it (--timeout).
    timeout: Double = 0,
    // Host directories or files shared, read-only: HOST, or HOST:PATH (where
    // it is in the container; --share, again for each).
    share: List[String] = Nil,
    // Directories first on PATH, for makerfs and all it runs: a toolchain of
    // the host's, shared with share (--path, again for each).
    path: List[String] = Nil
) derives Generator

// mrmdir's settings: every one, with its default (mrmdir has none of its
// own). Over them, in order: ./local.toml's [mrmdir] table, the
// environment's mrmdir.KEY=VALUE, and the command line (see
// tools/mconfig.py). Relative paths are from where mrmdir is run.
case class Mrmdir(
    // The directories to remove (required). On the command line: DIR...
    dir: List[String] = Nil,
    // How many processes remove at once (-j; 0: one to each core). Past 8 or
    // so they mostly wait on each other (in the kernel; ZFS's), so more slows it.
    jobs: Long = 8,
    // What it's doing, as top shows it (-v).
    verbose: Boolean = false,
    // Roll a ZFS file system back to its @empty snapshot (to empty it in an
    // instant) even if that destroys snapshots newer than it, mpod's say
    // (--drop-snapshots).
    `drop-snapshots`: Boolean = false
) derives Generator

// msetup's settings: every one, with its default (msetup has none of its
// own). Over them, in order: ./local.toml's [msetup] table, the
// environment's msetup.KEY=VALUE, and the command line (see
// tools/mconfig.py). "" is a setting not set. Relative paths are from where
// msetup is run.
case class Msetup(
    // The makerfs repository, REPO[#BRANCH]; "": the origin of the checkout
    // msetup is in, at its branch (--makerfs).
    makerfs: String = "",
    // The accounts with a mount, NAME=REPO[#BRANCH]: each over REPO's tree
    // (--account, again for each).
    account: List[String] = Nil,
    // The ZFS pool (--pool).
    pool: String = "rp2",
    // The machine's name; "": its short host name (--machine).
    machine: String = "",
    // Enable and start each account's makerfs (--start).
    start: Boolean = false,
    // Say what would be done, and do nothing (--dry-run).
    `dry-run`: Boolean = false
) derives Generator

// mstat's settings: every one, with its default (mstat has none of its own).
// Over them, in order: ./local.toml's [mstat] table, the environment's
// mstat.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mstat is run. On the
// command line: WORKSPACE [INTERVAL [COUNT]].
case class Mstat(
    // The workspace whose mount (WORKSPACE/mount) to count.
    workspace: String = "workspace",
    // Seconds between lines; 0: one line, what it did since it was mounted
    // (INTERVAL).
    interval: Double = 0,
    // How many lines; 0: until ^C (COUNT).
    count: Long = 0,
    // A line per kind of request too (-o).
    o: Boolean = false,
    // Each line's time first (-t).
    t: Boolean = false,
    // Not the first line, what it did since it was mounted (-y).
    y: Boolean = false
) derives Generator

// mstop's settings: every one, with its default (mstop has none of its own).
// Over them, in order: ./local.toml's [mstop] table, the environment's
// mstop.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mstop is run.
case class Mstop(
    // The workspace whose makerfs to stop; "": the only makerfs mounted
    // (WORKSPACE on the command line).
    workspace: String = "",
    // If it hasn't stopped after this many seconds, stop it at once (what's
    // still being made is killed, to be made at the next run); 0: wait
    // (--timeout).
    timeout: Double = 0
) derives Generator

// mtop's settings: every one, with its default (mtop has none of its own).
// Over them, in order: ./local.toml's [mtop] table, the environment's
// mtop.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mtop is run.
case class Mtop(
    // The workspace whose mount (WORKSPACE/mount) to watch (WORKSPACE on the
    // command line).
    workspace: String = "workspace",
    // Print it once, no screen redrawn (--once).
    once: Boolean = false,
    // How often to redraw, in seconds (-n).
    n: Double = 1
) derives Generator

// mtree's settings: every one, with its default (mtree has none of its own).
// Over them, in order: ./local.toml's [mtree] table, the environment's
// mtree.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mtree is run. On the
// command line: WORKSPACE [PATH].
case class Mtree(
    // The workspace (WORKSPACE).
    workspace: String = "workspace",
    // The path in its store to draw; "": all of it (PATH).
    path: String = "",
    // Only this many levels; 0: all of them (-L).
    depth: Long = 0,
    // Directories only (-d).
    dirs: Boolean = false,
    // Sizes, on disk (-s).
    sizes: Boolean = false
) derives Generator

// mzfs's settings: every one, with its default (mzfs has none of its own).
// Over them, in order: ./local.toml's [mzfs] table, the environment's
// mzfs.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
// setting not set. Relative paths are from where mzfs is run. On the
// command line: DATASET [MOUNTPOINT [OWNER]].
case class Mzfs(
    // The ZFS file system to make, and its parents if they're missing
    // (required; DATASET).
    dataset: String = "",
    // Where it's mounted; "": ZFS's own, /POOL/... (MOUNTPOINT).
    mountpoint: String = "",
    // Who owns it, and its snapshots; "": the user logged in, the one who ran
    // sudo if it's run by sudo (OWNER).
    owner: String = ""
) derives Generator

@main def formats(out: String*): Unit =
  generate(
    out,
    formats = List(summon[Generator[Store]]),
    // (each program's settings, with their defaults: NAME.toml, and
    // local.toml's [NAME])
    tools = List(
      Tool("makerfs", Makerfs(), file = "makerfs.toml"),
      Tool("mdeps", Mdeps()),
      Tool("mpod", Mpod()),
      Tool("mrmdir", Mrmdir()),
      Tool("msetup", Msetup()),
      Tool("mstat", Mstat()),
      Tool("mstop", Mstop()),
      Tool("mtop", Mtop()),
      Tool("mtree", Mtree()),
      Tool("mzfs", Mzfs())
    )
  )
