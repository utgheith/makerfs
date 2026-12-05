# makerfs

[![check](https://github.com/utgheith/makerfs/actions/workflows/check.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/check.yml)
[![verify](https://github.com/utgheith/makerfs/actions/workflows/verify.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/verify.yml)
[![e2e](https://github.com/utgheith/makerfs/actions/workflows/e2e.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/e2e.yml)

A FUSE file system that is also a dependency-tracking system: build
systems, graders, and other pipelines can be built on it. Its first use
is a course's autograder.

## Start here

Pick what fits you best:

| You are... | You want to... | Start at |
|---|---|---|
| **A student** | know how your work is graded | [the grader's For students](https://github.com/utgheith/grader/blob/makerfs/README.md#for-students), then [The ideas it's built on](#the-ideas-its-built-on) |
| **A TA** | find a student's results, run the grader, see why something ran | [the grader's For TAs](https://github.com/utgheith/grader/blob/makerfs/README.md#for-tas) |
| Anyone else | write makers, run a server, read its data, change the core, or try it on your own project | [Everyone else](#everyone-else) |

Everyone is welcome to send a pull request: see
[Contributing](#contributing).

## The ideas it's built on

Each of these is a classic idea in computer science. Here's where it
shows up in makerfs, and where to read more:

| Idea | In makerfs | Read more |
|---|---|---|
| **Lazy evaluation** | A file is made only when it's read, never ahead of time. | [Reading](DESIGN.md#reading) |
| **Memoization, incremental computation** | A made file is kept and reused until an input changes. | [Transactions](DESIGN.md#transactions), [Versions](DESIGN.md#versions); *Build Systems à la Carte* (Mokhov, Mitchell, Peyton Jones, 2018) |
| **Dynamic dependency tracking** | What a maker reads is recorded as it runs, not declared up front (unlike a Makefile). | [Transactions](DESIGN.md#transactions) |
| **File systems in user space** | makerfs is an ordinary program that the kernel asks for files, through FUSE. | [The tree](DESIGN.md#the-tree), [The maker protocol](DESIGN.md#the-maker-protocol) |
| **Transactions, crash consistency** | A production's output and what it read are committed together; a failed one's output is discarded. | [Transactions](DESIGN.md#transactions), [Persistence](DESIGN.md#persistence) |
| **Log-structured storage, Merkle trees** | The store's design borrows from LFS (Rosenblum and Ousterhout, 1991) and git's content-addressed objects. | [A git store](DESIGN.md#a-git-store) |
| **Copy-on-write snapshots** | ZFS snapshots are the store's history: instant, and cheap. | [The store as files, history as snapshots](DESIGN.md#the-store-as-files-history-as-snapshots) |
| **Formal models, model checking** | `model/` describes the core's behavior, and the grader's on it, once, in a small Scala language that both runs (a simulator, and a model checker that explores every state) and prints as [Quint](https://quint-lang.org). Try `scala-cli run model -- --bug shallow` (or `declared`, or `no-cutoff`): the checker finds the shortest way each breaks it. | `model/tracking.scala`, `model/grader.scala` |
| **Formal verification** | A core property (a version is never reused) is proved with Verus. | [Structure, and verification](DESIGN.md#structure-and-verification) |

A good way in: read the [greetings example](#a-first-example) below,
then [DESIGN.md](DESIGN.md) from the top.

## Everyone else

| You want to... | Read |
|---|---|
| try it on your own project | [A first example](#a-first-example), [Quick start](#quick-start), then [DESIGN.md](DESIGN.md) |
| write or change makers | [A first example](#a-first-example), [The maker protocol](DESIGN.md#the-maker-protocol), [In the mount](#in-the-mount), [mdeps](#mdeps-what-a-product-was-made-from), [Testing](#testing) |
| run makerfs on a server | [Building](#building), [Keeping a mount up for good](#keeping-a-mount-up-for-good), [mpod](#mpod-run-a-script-on-the-mount-in-a-container), [mzfs](#mzfs-a-zfs-file-system-for-a-workspace), [Settings](#settings) |
| read its data from another program | [Formats and their bindings](#formats-and-their-bindings), [The workspace](#the-workspace) |
| change the core | [DESIGN.md](DESIGN.md), [Structure, and verification](DESIGN.md#structure-and-verification), [Testing](#testing), [Contributing](#contributing) |

## A first example

The key ideas:

- **Files are made when they're read.** A directory holding `(maker)/`
  has its files made by its maker, a Python class in
  `(maker)/maker.py`.
- **What a production reads is recorded.** A file is made again only
  when something its production read has changed.
- **Templates.** A directory named `<NAME>` is a template: its parent has
  one directory per instance, each built from it, with `$NAME` set for
  its makers.
- **Versions.** A maker can say its version (a classmethod `version()`,
  a number its author raises when what it makes changes). Then an edit
  that keeps the number remakes nothing. Without one, any edit to the
  maker's files remakes all it made.

`example/greetings/(maker)/maker.py` makes a greeting per name in
`example/inputs/names.txt`:

```python
class Greetings(makerfs.Maker):
    async def names_txt(self) -> list[str]:
        return [n for n in (await self.req.read_text("../inputs/names.txt")).splitlines() if n]

    async def list(self) -> makerfs.Names:
        return [f"{n}.txt" for n in await self.names_txt()]

    async def produce(self, file: str) -> None:
        greeting = (await self.req.read_text("../inputs/greeting.txt")).rstrip("\n")
        self.req.out(file).write_text(f"{greeting}, {file[:-4]}\n")
```

```
$ cat MOUNT/greetings/alice.txt
hello, alice
```

- Edit `inputs/greeting.txt`, and the next read of `alice.txt` makes it
  again.
- Edit something it didn't read, and it doesn't.
- Add a name to `names.txt`, and a new file appears.

## Quick start

```
make build PROFILE=debug
mkdir -p workspace && ln -s ../example workspace/tree
target/debug/makerfs workspace             # ^C unmounts
```

## Building

`make help` lists the targets:

| Target | What it does |
|---|---|
| `all` | `build`, then `test` (the default) |
| `build` | `cargo build` |
| `test` | the unit tests |
| `e2e` | the end-to-end tests (`tests/run.sh`) |
| `verify` | Verus, on `src/verified_core.rs` |
| `schema` | the formats' bindings (see [Formats](#formats-and-their-bindings)) |
| `model` | checks the formal model (`model/`), and writes it as Quint |
| `lint` | clippy and mypy |
| `format` | `cargo fmt` |
| `install`, `uninstall` | see below |
| `clean` | removes `target/` |

Two variables:

- `PROFILE`: `release` (the default) or `debug`.
- `PREFIX`: where `install` puts things, `/opt/makerfs` by default
  (`DESTDIR` goes before it, for packaging):
  - `PREFIX/bin`: makerfs, mstop, mtop, mstat, mdeps, mtree and mrmdir,
    each with its settings' defaults beside it (`makerfs.toml`, ...).
  - `PREFIX/lib/systemd/user`: the unit, its paths made `PREFIX`'s.
  - `PREFIX/share/makerfs`: the unit's env file template.

```
make install PREFIX=$HOME/.local
```

## The workspace

makerfs is given a workspace: one directory with all it uses
(`./workspace` if none is given). The tools are given the same one.

| Path | What it is |
|---|---|
| `WORKSPACE/tree` | the tree to mount, or a link to it: the one thing put there by hand |
| `WORKSPACE/mount` | where it's mounted |
| `WORKSPACE/store` | the store: what's been made, and what each production read |
| `WORKSPACE/log` | what makerfs and its makers say, each run's after the last's |
| `WORKSPACE/store.json` | the superblock: `{"mount_path": "/abs/mount", "version": [2, 0]}` |

- All but the tree are made if they aren't there.
- Change the `tree` link and it's another tree: start over with `--clean`.
- `mount_path` is set while it's mounted, and `null` after. A path there
  at the start means the last run didn't end cleanly, and makerfs says so.
- The repository's `workspace/` is ignored by git and by VS Code: an
  editor that lists a mount makes what it lists.

The store is reused by the next run over the same tree: only what's
changed since is made again. It's a directory of files:

- `store/products/`: the products, at their paths in the mount.
- `store/units/DIR/(units)`: each directory's units (what's made, its
  version, what it read).
- `store/production_logs/`: what each production's maker said.

Versions:

- makerfs uses a workspace of its own major version, whatever the minor.
- It refuses one of another major, or with no `store.json` (an older
  makerfs's, with its store in `s/`). `--clean` starts it over.

History: makerfs keeps none. On ZFS, snapshots of the store's dataset
are its history, taken by a policy of your own (see DESIGN.md's "The
store as files, history as snapshots").

## makerfs's options

| Option | What it does |
|---|---|
| `--clean` | empties the store first |
| `--prune` | first drops from the store what no current listing reaches |
| `--refresh CLOCK` | refreshes a clock (`MOUNT/.clock/CLOCK`), so what read it is made again |
| `--refresh-all` | refreshes every clock |
| `--retry-failed` | makes every kept failure again when it's next asked for |
| `--memory SIZE` | caps the memory the makers, and all they run, use together |

- `--prune` drops an old commit's checkout, a test's runs once the test
  is gone, an instance removed with `rmdir`: with their products and what
  only they read. It works from what's recorded, so nothing's made.
- Clocks are what makers read to say they look outside the tree (at git,
  say): `touch MOUNT/.clock/git` refreshes one while it's mounted.
- A failure is kept until something it read changes. `--retry-failed` is
  for what makerfs can't see was fixed: a disk that filled, a server
  that was down.
- `--memory`:
  - `40G` (`K`, `M`, `G` and `T` are powers of 1024), or `none`.
  - The default is three quarters of the machine's.
  - It's a systemd scope: past the cap, the kernel kills the biggest
    program in it, which fails what ran it, rather than whatever it
    picks of all that's running.
  - Without systemd, the default is no cap, and a SIZE is an error.

## In the mount

- **A stat never runs a maker.** `ls -l` and `ls --color` are as quick as
  the directory's list. A name not made yet shows as empty, dated 1970.
- **Opening a file, or going into a directory, makes it.**
- **The busy log.** Each second it's busy (half a second of handling
  requests, or 2000 of them), makerfs logs what kept it busy:

  ```
  makerfs: busy: 41k requests in 1.0s (lookup 20k 2.1s, getattr 12k 0.9s, ...), up to 280 at once; waiting for the lock 2.4s (longest 35ms)
  makerfs: busy:   12k in /grader/courses/C/projects/P/submissions/S/git/objects
  ```

  - Times are summed over requests handled at once, so they can exceed
    the second.
  - Lock waits near the second's length mean the requests are taking
    turns rather than running at once.

## Tools

All in `tools/`. Each takes `WORKSPACE` (by default `./workspace`, or
what its [settings](#settings) say).

### mtop: what's being made

```
tools/mtop [--once] [-n SECS] [WORKSPACE]
```

Like `top`:

- A line per production at work, the longest-working first (time blocked
  not counted), with how many requests wait on it.
- What it makes: in words if its maker describes it
  (`req.describe("run os101::p1::phase1&phase2::alice::007(bob)#0")`),
  else its maker's last line and its path.
- Blocked productions (waiting on another, or for a turn at hardware
  threads or a limit) are only counted.
- At the top, the hit ratio: of the products asked for, how many were
  there already and how many had to be made, in this burst of work (a
  burst ends after 5 seconds of nothing) and since it was mounted. A
  product counts once a burst.
- It reads `MOUNT/.status`, a JSON line made when it's read.

### mstat: rates, like iostat

```
tools/mstat [-o] [-t] [-y] [WORKSPACE [INTERVAL [COUNT]]]
tools/mstat workspace 5          # a line every 5 seconds
```

- The first line: rates since it was mounted. Then, with INTERVAL, a line
  each INTERVAL seconds (COUNT lines, if given).
- Each line: requests a second and how long each took; lookups, reads,
  writes and their MB; products asked for, the share already there, and
  made; productions that changed what was there, made it the same, or
  failed; what's at work and blocked now; the makers' happy and sad.
- `-o`: a line per kind of request too (as `iostat -x`).
- `-t`: each line's time first.
- `-y`: leave out the first line.

### mdeps: what a product was made from

```
tools/mdeps WORKSPACE PATH
tools/mdeps workspace greetings/alice.txt
tools/mdeps --up workspace inputs/names.txt
```

- A tree: what PATH's production read, what each of those read, down to
  the sources. What's out of date is marked `!`.
- `--up`: the other way, what was made from PATH.
- `--depth N`: only N levels. `--all`: every read on a line of its own.
- It reads the store's files: it makes nothing, and needs no mount.
- A read from outside a view isn't recorded, so isn't shown.

### mtree: what's in the store

```
tools/mtree [-L N] [-d] [-s] [WORKSPACE [PATH]]
tools/mtree -s workspace greetings
```

- Like `tree`: a line per product, under its directory as in the mount,
  with its status (made, failed, not made, absent).
- `-s`: sizes on disk (a directory's: all below it). `-d`: directories
  only. `-L N`: N levels.
- At the end, what's in the store that no product is: directories no unit
  refers to (removed at the next mount), the logs, `trash/` and `tmp/`.
- Like mdeps, it reads the store's files and makes nothing.

### mrmdir: rm -rf, faster

```
tools/mrmdir [-j N] [-v] [--drop-snapshots] DIR...
tools/mrmdir old-workspace
```

- Removes in N processes at once (8): a store goes about three times as
  fast on ZFS. A single huge directory gains less (the kernel takes its
  unlinks one at a time).
- Doesn't go into another file system mounted below DIR (a makerfs mount
  is left, and said), nor follow a symbolic link.
- A mount point is emptied, and left.
- A ZFS file system with an `@empty` snapshot (mzfs takes one) is rolled
  back to it: instant, however much is in it. It falls back to removing
  file by file, and says why, when the rollback would destroy newer
  snapshots (mpod's) or a file system is mounted below.
  `--drop-snapshots` rolls back all the same.
- `-v`: shows what it's doing, as top does.

### mstop: stop once what's being made is made

```
tools/mstop [--timeout SECS] [WORKSPACE]
```

^C stops makerfs at once, killing what's being made (it's made again at
the next run). mstop instead:

1. Has makerfs refuse new requests from outside ("Transport endpoint is
   not connected"), while it goes on answering its makers'.
2. Once nothing's been made for two seconds, makerfs unmounts, saves and
   exits.
3. mstop checks that makerfs, its threads, its makers and all they ran
   are gone, and says what isn't.

- Without WORKSPACE: the only makerfs mounted.
- `--timeout SECS`: stop it at once if it hasn't stopped by then (the
  seconds left are counted down). A ^C does the same.
- A second ^C leaves mstop; makerfs goes on stopping.

### mpod: run a script on the mount, in a container

```
tools/mpod [OPTIONS] DOCKERFILE SCRIPT [ARG...]
tools/mpod [OPTIONS] --image NAME [--pull] SCRIPT [ARG...]
```

```
mkdir -p workspace && ln -s ~/src/grader/template workspace/tree     # once
tools/mpod --image docker.io/NAME/tools:latest ~/src/grader/template/runner
```

What it does:

1. Builds makerfs (`cargo build --release`) and makes the image (or pulls
   NAME if it isn't here; `--pull`: a newer one). Both are quick when
   nothing changed.
2. On ZFS, snapshots the workspace's file system (see below).
3. Starts a rootless podman container with:
   - this repository, the tree and the workspace, at their own paths (the
     store is the one makerfs uses on the host);
   - `~/.ssh` (read-only) and the ssh agent;
   - the host's time zone;
   - a memory cap (`--memory`, three quarters of the machine's by default);
   - `$HOME` set to yours, but not mounted: `--share` what else the
     makers read;
   - `NAME.workspace` set to the workspace for each program with one, so
     all that runs there (makerfs, the script, a `podman exec` by hand)
     is of this workspace.
4. Starts makerfs there (`target/release/makerfs`, just built: the image's
   glibc must be no older than the host's).
5. Runs SCRIPT in the mount (its copy there, if it's in the tree), with
   `$MAKERFS_MOUNT` set. Its output goes to `WORKSPACE/SCRIPT.log`; mtop
   shows meanwhile.
6. When SCRIPT ends, or at ^C: mstop stops makerfs, and the container
   goes. A second ^C stops makerfs at once.

mpod exits as SCRIPT did.

Options:

| Option | What it does |
|---|---|
| `--workspace DIR` | the workspace, made if need be |
| `--share HOST[:PATH]` | shares a host directory or file, read-only, at PATH (default: its own path); again for more |
| `--path DIR` | puts DIR first on `PATH` for makerfs and all it runs; again for more |
| `--memory SIZE` | the container's memory cap, as podman takes it (`40g`) |
| `--timeout SECS` | stops makerfs at once if it hasn't stopped SECS after SCRIPT ends |
| `--keep N`, `--keep-days D` | which snapshots to keep (below) |

- **The toolchain clock.** makerfs's `toolchain` clock is refreshed when
  what `PATH` finds may have changed since the last run (another image,
  another `--path`, a file changed in one). So the grader's tests run
  again with the new tools, and only those.
- **makerfs's settings are makerfs's.** `--refresh`, `--retry-failed`, ...
  come from makerfs's own [settings](#settings): the `local.toml` where
  mpod is run, and `makerfs.KEY` in mpod's environment. Its workspace
  and memory are mpod's (no cap of its own: the container's is the one).
- **Watching it.** The workspace is the host's: its logs and the store can
  be looked at as it runs. The mount is only in the container.

Snapshots, if the workspace is on ZFS:

- Before the container starts, mpod snapshots the file system it's on,
  named for the time in UTC: `tank/makerfs@2026-12-01T14:05:09Z`.
- Then it destroys its older snapshots of that form (none taken by hand),
  but the newest `--keep N` (20) and the newest of each of the last
  `--keep-days D` (7) days.

### mzfs: a ZFS file system for a workspace

```
tools/mzfs DATASET [MOUNTPOINT [OWNER]]
tools/mzfs tank/makerfs /tank/makerfs
ln -s ~/src/grader/template /tank/makerfs/tree
```

- Dedup and lz4 on; OWNER's (by default, who ran it), with its snapshots
  OWNER's to take and destroy.
- A new workspace's `store.json` in it, snapshotted as `@empty`: to start
  over by (`zfs rollback DATASET@empty`), or for mrmdir to empty it by.
- All it needs then is its tree.

## Settings

makerfs and every tool take their settings in four layers. Each is over
the ones before it:

1. **`NAME.toml`, beside the program:** every setting, with its default.
   - `makerfs.toml` is in the repository's top, copied beside the binary
     when it's built and installed; the tools' are `tools/mpod.toml`, ...
   - They're generated (see [Formats](#formats-and-their-bindings)).
   - The programs have no defaults of their own: a setting missing there,
     or one there that isn't the program's, is an error.
2. **`./local.toml`:** a table per program, this directory's own (not in
   git):

   ```toml
   [mpod]
   image = "docker.io/NAME/tools:latest"
   workspace = "/tank/makerfs"
   share = ["/srv/dropbox"]          # the dropbox
   script = "/srv/grader/template/runner"
   args = ["-time", "3600"]

   [makerfs]
   retry-failed = true
   ```

   With that, plain `tools/mpod` is that run.
   - Only the programs' tables are allowed: a misspelled one (`[makefs]`)
     is an error, not ignored.
   - `python3 tools/mconfig.py > local.toml` writes one to start from,
     every setting in it commented out.
3. **The environment:** `NAME.KEY=VALUE`.

   ```
   env mpod.keep=5 tools/mpod                   # env: the shell won't take a name with a dot
   env makerfs.refresh='["git", "dropbox"]' target/debug/makerfs
   ```

   - VALUE is as TOML writes it (`true`, `5`, `["a", "b"]`), but a string
     is as it is, with no quotes, and an array may be one string alone.
4. **The command line:** `tools/mpod --keep 5`.
   - Arguments given by place are all or none: given any, the rest are
     `NAME.toml`'s. `tools/mtree WORKSPACE` draws all of the store,
     whatever PATH `local.toml` gives.

Keys and values:

- A key is the option's long name (`keep-days`), what a short one sets
  (mtree's `-L`: `depth`), or an argument given by place, as the usage
  names it (`workspace`, `path`; mpod's `dockerfile`, `script`, `args`).
- A value must be of the type its default is.
- `""` is a setting not set; `NAME.toml` says what that means.
- An array a layer gives replaces the lower layers' (it isn't added to).
- Relative paths are from where the program is run.

## Formats and their bindings

The formats makerfs shares, `store.json` and every program's settings,
are described once, as Scala case classes in `schema/formats.scala`:

```scala
case class Mtree(
    // Only this many levels; 0: all of them (-L).
    depth: Long = 0,
    ...
) derives Generator
```

- `Generator` (in `schema/generate.scala`, one file) is a type class that
  writes each type's bindings. `make schema` generates them, and they're
  checked in:

  | Generated | For |
  |---|---|
  | `src/formats.rs` | makerfs (serde) |
  | `tools/mformats.py` | the tools (dataclasses) |
  | `schema/json/NAME.schema.json` | other readers, and editors |
  | `schema/json/local.schema.json` | `local.toml` |
  | `makerfs.toml`, `tools/NAME.toml` | each program's defaults (its case class's parameters') |

- The comment above a case class or a field is its description in each.
- Edit `formats.scala`, not what's generated, then run `make schema`
  (it needs [scala-cli](https://scala-cli.virtuslab.org/)).
  `tests/run.sh` checks they're current. A build needs neither.
- `.taplo.toml` gives editors that use Taplo (VS Code's Even Better TOML)
  the schemas of each `NAME.toml` and of `local.toml`. Settings are
  completed and described as you type, and a misspelled or mistyped one
  is marked.

## Keeping a mount up for good

makerfs runs as a systemd user service of the account the mount is for:

- Only who mounted it gets in, so each account with a mount (a grader's,
  say) runs its own, over its own tree.
- It starts at boot, and again if it fails.
- When it's stopped (at shutdown, say), mstop stops it, so what's being
  made is made first.
- A mount a crash left is unmounted before it starts.
- What runs in the mount is for the account to start, as it likes.

On a machine:

- makerfs is installed once, in `/opt/makerfs`, by an account of its own,
  `makerfs`, which every account's service runs.
- A pull and a `make install` there upgrade them all, each once it's
  restarted. (Not before: it's not a checkout's `target/release`, which a
  pull would change under it.)
- Each account's file systems are ZFS datasets under `rp2/MACHINE`:
  - its home, `rp2/MACHINE/ACCOUNT` at `/home/ACCOUNT`;
  - its workspace in it, a dataset of its own, so the store can be
    snapshotted apart from the rest.

### With msetup

`tools/msetup` does all of what's below, as root, from a checkout of
makerfs, for the accounts it's given:

```
sudo tools/msetup --account grader=git@github.com:OWNER/grader#BRANCH --start
sudo tools/msetup --dry-run --account grader=git@github.com:OWNER/grader#BRANCH    # what it would do
```

- Run it again to upgrade: what's there is left as it is, but for a pull,
  a build and an install.
- It says what's left to do by hand (a key a server has to take, a
  grader's `config.json`).

### By hand

Once a machine, as root: the `makerfs` account, and its install directory.

```
zfs create -o mountpoint=/home/makerfs rp2/MACHINE/makerfs
useradd -d /home/makerfs -s /bin/bash makerfs
chown makerfs:makerfs /home/makerfs
install -d -o makerfs -g makerfs -m 755 /opt/makerfs
```

As makerfs (`sudo machinectl shell makerfs@`), to install, and to
upgrade:

```
git clone REPOSITORY ~/makerfs      # the first time; then git -C ~/makerfs pull
cd ~/makerfs && make install        # in /opt/makerfs
```

A running makerfs goes on as it was until it's restarted
(`systemctl --user restart makerfs`, as each account).

For each account with a mount, as root:

```
zfs create -o mountpoint=/home/ACCOUNT rp2/MACHINE/ACCOUNT
useradd -d /home/ACCOUNT -s /bin/bash ACCOUNT
zfs create rp2/MACHINE/ACCOUNT/workspace       # at /home/ACCOUNT/workspace
chown -R ACCOUNT:ACCOUNT /home/ACCOUNT
# (snapshots without root, before an upgrade, say; on Linux, what
# unmounts, as rollback, still needs it)
zfs allow -u ACCOUNT snapshot,hold,release,send,diff,userprop,compression rp2/MACHINE/ACCOUNT
loginctl enable-linger ACCOUNT                 # at boot, with no one logged in
```

- If the machine runs `updatedb`, add `/home/ACCOUNT/workspace` to
  `PRUNEPATHS` in `/etc/updatedb.conf`: a program that lists the mount
  makes what it lists.
- Keep it out of editors' workspaces and backups too (back up the store,
  if anything).

Then as the account, in a session of its own, as `systemctl --user`
needs (`sudo -iu ACCOUNT` isn't one: "Failed to connect to bus"):

```
sudo machinectl shell ACCOUNT@
```

1. Put its tree in its home (its own repository, say), and an ssh key in
   `~/.ssh` with no passphrase if its makers fetch over ssh (there's no
   agent).
2. Install the unit and its env file:

   ```
   install -D -m 644 /opt/makerfs/share/makerfs/makerfs.env ~/.config/makerfs/makerfs.env
   systemctl --user link /opt/makerfs/lib/systemd/user/makerfs.service
   ```

3. Set the workspace in `~/.config/makerfs/makerfs.env` (more options,
   such as `--memory 40G`, go in `ARGS`):

   ```
   WORKSPACE=/home/ACCOUNT/workspace
   ```

   and link its tree:

   ```
   ln -s ~/TREE ~/workspace/tree
   ```

4. Start it, and look at its log before anything's run in it:

   ```
   systemctl --user daemon-reload
   systemctl --user enable --now makerfs
   journalctl --user -u makerfs                   # until it's mounted (a mount that failed, say)
   tail ~/workspace/log                           # what it and its makers say, then
   ```

Before restarting it on an upgrade, snapshot the workspace, to have the
store as it was if the new makerfs is wrong:

```
zfs snapshot rp2/MACHINE/ACCOUNT/workspace@before
```

## The grader

The course grader built on makerfs is a repository of its own,
[grader](https://github.com/utgheith/grader/blob/makerfs) (branch `makerfs`), which has makerfs as a submodule:

- `template/`: its tree, the makers that build a course's courses,
  projects, submissions and runs from its git server and dropbox.
- `test/`: its end-to-end tests, on a stand-in server with made-up
  students.
- `setup` and `run`: a machine made ready for it, and a round of grading
  in a container (mpod).

Its design is in [its DESIGN.md](https://github.com/utgheith/grader/blob/makerfs/DESIGN.md), and so is
[giving it hardware threads of its own](https://github.com/utgheith/grader/blob/makerfs/DESIGN.md#reserving-the-graders-threads).

## Testing

- `cargo test`: the core's unit tests, and the snapshot format's.
- `tests/run.sh`: mounts a copy of `example/` (in `$TMPDIR`, out of your
  editor's reach) and checks it end to end, across runs too. Needs git
  and Python 3.12+. (The grader's own are its repository's.)
- `make verify` (`tools/verus-prove.sh`): verifies `src/verified_core.rs`
  with Verus (that a version is never reused: see DESIGN.md). `$VERUS` is
  its binary, of the release `Cargo.toml`'s `vstd` is pinned to.
- `tools/verus-subset.sh`: checks `src/verified_core.rs` still fits in
  Verus.
- `tools/typecheck.sh [TREE...]`: checks the Python's types strictly (the
  makers' library and every maker in each TREE, `example/` by default),
  with mypy.

## Contributing

Pull requests are welcome, from students especially: this repository is
meant to be read, questioned and improved.

Getting started:

1. Read [The ideas it's built on](#the-ideas-its-built-on) and [A first example](#a-first-example),
   then [DESIGN.md](DESIGN.md).
2. Build it and run the tests (Linux, with FUSE, git and Python 3.12+):

   ```
   make            # build, and the unit tests
   make e2e        # mounts a copy of example/ and checks it end to end
   make lint       # clippy and mypy
   ```

3. Pick something: [TODO.md](TODO.md) lists open questions and ideas. A
   clearer sentence in a doc, a test for a case that isn't covered, or a
   question as an issue are all good first contributions.

A good pull request:

- Does one thing, and says why in its description.
- Comes with a test, in `tests/run.sh` or `cargo test`, when it changes
  behavior.
- Passes `make lint` and `make e2e`.
- Edits `schema/formats.scala`, not the files generated from it, and runs
  `make schema` (see [Formats](#formats-and-their-bindings)).
- Updates the README or DESIGN.md when it changes what they say.

Never commit a grader's `config.json`, ssh keys, or anything about real
students: the repository is public. The grader's tests use a stand-in
server with made-up students, for this reason.

## License

makerfs is licensed under either of

- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), or
- the MIT license ([LICENSE-MIT](LICENSE-MIT)),

at your option.

Unless you explicitly state otherwise, any contribution you intentionally
submit for inclusion in makerfs, as defined in the Apache-2.0 license,
shall be dual licensed as above, without any additional terms or
conditions.
