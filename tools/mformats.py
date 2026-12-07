# generated from schema/formats.scala by schema/generate.scala (make schema): don't edit

from __future__ import annotations

from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

type Decoder[T] = Callable[[Any, str], T]


def _bool(v: Any, at: str) -> bool:
    if not isinstance(v, bool):
        raise ValueError(f"{at}: not true or false: {v!r}")
    return v


def _int(v: Any, at: str) -> int:
    if not isinstance(v, int) or isinstance(v, bool):
        raise ValueError(f"{at}: not a whole number: {v!r}")
    return v


def _float(v: Any, at: str) -> float:
    if not isinstance(v, (int, float)) or isinstance(v, bool):
        raise ValueError(f"{at}: not a number: {v!r}")
    return float(v)


def _str(v: Any, at: str) -> str:
    if not isinstance(v, str):
        raise ValueError(f"{at}: not a string: {v!r}")
    return v


def _opt[T](f: Decoder[T]) -> Decoder[T | None]:
    return lambda v, at: None if v is None else f(v, at)


def _list[T](f: Decoder[T]) -> Decoder[list[T]]:
    def d(v: Any, at: str) -> list[T]:
        if not isinstance(v, list):
            raise ValueError(f"{at}: not an array: {v!r}")
        return [f(x, f"{at}[{i}]") for i, x in enumerate(v)]

    return d


def _dict[T](f: Decoder[T]) -> Decoder[dict[str, T]]:
    def d(v: Any, at: str) -> dict[str, T]:
        return {k: f(x, f"{at}.{k}") for k, x in _object(v, at).items()}

    return d


def _array(v: Any, at: str, n: int) -> list[Any]:
    if not isinstance(v, list) or len(v) != n:
        raise ValueError(f"{at}: not an array of {n}: {v!r}")
    return v


def _object(v: Any, at: str) -> dict[str, Any]:
    if not isinstance(v, dict):
        raise ValueError(f"{at}: not an object: {v!r}")
    return v


def _only(o: dict[str, Any], names: tuple[str, ...], at: str) -> None:
    unknown = sorted(set(o) - set(names))
    if unknown:
        raise ValueError(f"{at}: {', '.join(unknown)}: not one of its fields ({', '.join(names)})")


def _field(o: dict[str, Any], name: str, at: str) -> Any:
    if name not in o:
        raise ValueError(f"{at}: no {name}")
    return o[name]


def _tuple2[A, B](f0: Decoder[A], f1: Decoder[B]) -> Decoder[tuple[A, B]]:
    def d(v: Any, at: str) -> tuple[A, B]:
        a = _array(v, at, 2)
        return (f0(a[0], f"{at}[0]"), f1(a[1], f"{at}[1]"))

    return d


@dataclass
class Store:
    """
    WORKSPACE/store.json: the workspace's superblock (as a file system's),
    what says a directory is a makerfs workspace (see src/main.rs, META).
    """

    mount_path: str | None
    """
    where it's mounted, absolute, while it is; null when it isn't (a
    path when makerfs starts: a run that didn't end cleanly)
    """
    version: tuple[int, int]
    """
    its format's (MAJOR, MINOR): a major's change is one an older
    makerfs couldn't read; a minor's, one it could
    """
    rest: dict[str, Any]
    """what a newer minor added: kept as it is when it's written again"""

    @staticmethod
    def from_json(v: Any, at: str = "Store") -> Store:
        o = _object(v, at)
        return Store(
            mount_path=_opt(_str)(o.get("mount_path"), f"{at}.mount_path"),
            version=_tuple2(_int, _int)(_field(o, "version", at), f"{at}.version"),
            rest={k: x for k, x in o.items() if k not in ("mount_path", "version")},
        )

    def to_json(self) -> dict[str, Any]:
        return {"mount_path": self.mount_path, "version": [self.version[0], self.version[1]], **self.rest}


@dataclass
class Makerfs:
    """
    makerfs's settings: every one, with its default (makerfs has none of its
    own). Copied beside the program when it's built (build.rs) and
    installed (make install). Over them, in order: ./local.toml's [makerfs]
    table, the environment's makerfs.KEY=VALUE, and the command line (see
    src/main.rs, settings). "" is a setting not set. Relative paths are from
    where makerfs is run. Under mpod, workspace and memory are mpod's (given
    on makerfs's command line).
    """

    workspace: str
    """
    The workspace: a directory of tree (the tree to mount, or a link to it,
    put there by hand), mount (where it's mounted), store, log and
    store.json (made by makerfs). On the command line: WORKSPACE.
    """
    memory: str
    """
    The most memory the makers, and all they run, may use together: a size
    (K, M, G and T are powers of 1024), or "none"; "": three quarters of the
    machine's (with systemd; without it, no cap).
    """
    clean: bool
    """Empty the store first (--clean)."""
    prune: bool
    """Drop from the store first what no current listing reaches (--prune)."""
    refresh: list[str]
    """
    Refresh these clocks (MOUNT/.clock/*) at the start, so what read them is
    made again (--refresh CLOCK, again for each).
    """
    refresh_all: bool
    """Refresh all of them (--refresh-all)."""
    retry_failed: bool
    """Make every failure kept again when it's next asked for (--retry-failed)."""
    python: str
    """
    The makers' Python: a program found on the PATH, or a path to one (a
    venv's bin/python, say), relative to where makerfs is run. It's run
    once at the start (--version), and makerfs stops if it can't be
    (--python).
    """

    @staticmethod
    def from_json(v: Any, at: str = "Makerfs") -> Makerfs:
        o = _object(v, at)
        _only(o, ("workspace", "memory", "clean", "prune", "refresh", "refresh-all", "retry-failed", "python"), at)
        return Makerfs(
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            memory=_str(_field(o, "memory", at), f"{at}.memory"),
            clean=_bool(_field(o, "clean", at), f"{at}.clean"),
            prune=_bool(_field(o, "prune", at), f"{at}.prune"),
            refresh=_list(_str)(_field(o, "refresh", at), f"{at}.refresh"),
            refresh_all=_bool(_field(o, "refresh-all", at), f"{at}.refresh-all"),
            retry_failed=_bool(_field(o, "retry-failed", at), f"{at}.retry-failed"),
            python=_str(_field(o, "python", at), f"{at}.python"),
        )

    def to_json(self) -> dict[str, Any]:
        return {
            "workspace": self.workspace,
            "memory": self.memory,
            "clean": self.clean,
            "prune": self.prune,
            "refresh": [x0 for x0 in self.refresh],
            "refresh-all": self.refresh_all,
            "retry-failed": self.retry_failed,
            "python": self.python,
        }


@dataclass
class Mdeps:
    """
    mdeps's settings: every one, with its default (mdeps has none of its own).
    Over them, in order: ./local.toml's [mdeps] table, the environment's
    mdeps.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mdeps is run.
    """

    workspace: str
    """The workspace (WORKSPACE on the command line)."""
    path: str
    """
    The path in the workspace's mount, from its top, to show what it was
    made from (PATH on the command line; required).
    """
    up: bool
    """The other way: what read PATH, and what read that (--up)."""
    depth: int
    """How many levels; -1: all (--depth)."""
    all: bool
    """Every read, on a line of its own (--all)."""

    @staticmethod
    def from_json(v: Any, at: str = "Mdeps") -> Mdeps:
        o = _object(v, at)
        _only(o, ("workspace", "path", "up", "depth", "all"), at)
        return Mdeps(
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            path=_str(_field(o, "path", at), f"{at}.path"),
            up=_bool(_field(o, "up", at), f"{at}.up"),
            depth=_int(_field(o, "depth", at), f"{at}.depth"),
            all=_bool(_field(o, "all", at), f"{at}.all"),
        )

    def to_json(self) -> dict[str, Any]:
        return {"workspace": self.workspace, "path": self.path, "up": self.up, "depth": self.depth, "all": self.all}


@dataclass
class Mpod:
    """
    mpod's settings: every one, with its default (mpod has none of its own).
    Over them, in order: ./local.toml's [mpod] table, the environment's
    mpod.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mpod is run.
    """

    image: str
    """
    What to run in: an image, published or local (--image); one of it and
    dockerfile is required.
    """
    dockerfile: str
    """
    Or what to run in, made from a Dockerfile (DOCKERFILE on the command
    line, without an image).
    """
    pull: bool
    """Pull the image, even if it's here: a newer :latest (--pull)."""
    script: str
    """
    The script run in the mount (required; SCRIPT on the command line).
    (The tree makerfs mounts is the workspace's: WORKSPACE/tree, the tree
    or a link to it.)
    """
    args: list[str]
    """
    The script's arguments (ARG... on the command line, after SCRIPT; the
    command line's DOCKERFILE SCRIPT ARG... are all or none).
    """
    workspace: str
    """
    The workspace: the store, the logs, and the mount. On ZFS, the file
    system it's on is snapshotted before each run (--workspace).
    """
    keep: int
    """
    Of mpod's snapshots, keep the newest this many (--keep); with
    keep-days's, the rest are destroyed (none taken by hand).
    """
    keep_days: int
    """
    Of mpod's snapshots, keep the newest of each of the last this many
    days, UTC (--keep-days).
    """
    memory: str
    """
    The most memory the container may use, as podman takes it ("40g");
    "": three quarters of the machine's (--memory).
    """
    timeout: float
    """
    Once the script ends, stop makerfs at once if it hasn't stopped after
    this many seconds; 0: wait for it (--timeout).
    """
    share: list[str]
    """
    Host directories or files shared, read-only: HOST, or HOST:PATH (where
    it is in the container; --share, again for each).
    """
    path: list[str]
    """
    Directories first on PATH, for makerfs and all it runs: a toolchain of
    the host's, shared with share (--path, again for each).
    """

    @staticmethod
    def from_json(v: Any, at: str = "Mpod") -> Mpod:
        o = _object(v, at)
        _only(
            o,
            (
                "image",
                "dockerfile",
                "pull",
                "script",
                "args",
                "workspace",
                "keep",
                "keep-days",
                "memory",
                "timeout",
                "share",
                "path",
            ),
            at,
        )
        return Mpod(
            image=_str(_field(o, "image", at), f"{at}.image"),
            dockerfile=_str(_field(o, "dockerfile", at), f"{at}.dockerfile"),
            pull=_bool(_field(o, "pull", at), f"{at}.pull"),
            script=_str(_field(o, "script", at), f"{at}.script"),
            args=_list(_str)(_field(o, "args", at), f"{at}.args"),
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            keep=_int(_field(o, "keep", at), f"{at}.keep"),
            keep_days=_int(_field(o, "keep-days", at), f"{at}.keep-days"),
            memory=_str(_field(o, "memory", at), f"{at}.memory"),
            timeout=_float(_field(o, "timeout", at), f"{at}.timeout"),
            share=_list(_str)(_field(o, "share", at), f"{at}.share"),
            path=_list(_str)(_field(o, "path", at), f"{at}.path"),
        )

    def to_json(self) -> dict[str, Any]:
        return {
            "image": self.image,
            "dockerfile": self.dockerfile,
            "pull": self.pull,
            "script": self.script,
            "args": [x0 for x0 in self.args],
            "workspace": self.workspace,
            "keep": self.keep,
            "keep-days": self.keep_days,
            "memory": self.memory,
            "timeout": self.timeout,
            "share": [x0 for x0 in self.share],
            "path": [x0 for x0 in self.path],
        }


@dataclass
class Mrmdir:
    """
    mrmdir's settings: every one, with its default (mrmdir has none of its
    own). Over them, in order: ./local.toml's [mrmdir] table, the
    environment's mrmdir.KEY=VALUE, and the command line (see
    tools/mconfig.py). Relative paths are from where mrmdir is run.
    """

    dir: list[str]
    """The directories to remove (required). On the command line: DIR..."""
    jobs: int
    """
    How many processes remove at once (-j; 0: one to each core). Past 8 or
    so they mostly wait on each other (in the kernel; ZFS's), so more slows it.
    """
    verbose: bool
    """What it's doing, as top shows it (-v)."""
    drop_snapshots: bool
    """
    Roll a ZFS file system back to its @empty snapshot (to empty it in an
    instant) even if that destroys snapshots newer than it, mpod's say
    (--drop-snapshots).
    """

    @staticmethod
    def from_json(v: Any, at: str = "Mrmdir") -> Mrmdir:
        o = _object(v, at)
        _only(o, ("dir", "jobs", "verbose", "drop-snapshots"), at)
        return Mrmdir(
            dir=_list(_str)(_field(o, "dir", at), f"{at}.dir"),
            jobs=_int(_field(o, "jobs", at), f"{at}.jobs"),
            verbose=_bool(_field(o, "verbose", at), f"{at}.verbose"),
            drop_snapshots=_bool(_field(o, "drop-snapshots", at), f"{at}.drop-snapshots"),
        )

    def to_json(self) -> dict[str, Any]:
        return {
            "dir": [x0 for x0 in self.dir],
            "jobs": self.jobs,
            "verbose": self.verbose,
            "drop-snapshots": self.drop_snapshots,
        }


@dataclass
class Msetup:
    """
    msetup's settings: every one, with its default (msetup has none of its
    own). Over them, in order: ./local.toml's [msetup] table, the
    environment's msetup.KEY=VALUE, and the command line (see
    tools/mconfig.py). "" is a setting not set. Relative paths are from where
    msetup is run.
    """

    makerfs: str
    """
    The makerfs repository, REPO[#BRANCH]; "": the origin of the checkout
    msetup is in, at its branch (--makerfs).
    """
    account: list[str]
    """
    The accounts with a mount, NAME=REPO[#BRANCH]: each over REPO's tree
    (--account, again for each).
    """
    pool: str
    """The ZFS pool (--pool)."""
    machine: str
    """The machine's name; "": its short host name (--machine)."""
    start: bool
    """Enable and start each account's makerfs (--start)."""
    dry_run: bool
    """Say what would be done, and do nothing (--dry-run)."""

    @staticmethod
    def from_json(v: Any, at: str = "Msetup") -> Msetup:
        o = _object(v, at)
        _only(o, ("makerfs", "account", "pool", "machine", "start", "dry-run"), at)
        return Msetup(
            makerfs=_str(_field(o, "makerfs", at), f"{at}.makerfs"),
            account=_list(_str)(_field(o, "account", at), f"{at}.account"),
            pool=_str(_field(o, "pool", at), f"{at}.pool"),
            machine=_str(_field(o, "machine", at), f"{at}.machine"),
            start=_bool(_field(o, "start", at), f"{at}.start"),
            dry_run=_bool(_field(o, "dry-run", at), f"{at}.dry-run"),
        )

    def to_json(self) -> dict[str, Any]:
        return {
            "makerfs": self.makerfs,
            "account": [x0 for x0 in self.account],
            "pool": self.pool,
            "machine": self.machine,
            "start": self.start,
            "dry-run": self.dry_run,
        }


@dataclass
class Mstat:
    """
    mstat's settings: every one, with its default (mstat has none of its own).
    Over them, in order: ./local.toml's [mstat] table, the environment's
    mstat.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mstat is run. On the
    command line: WORKSPACE [INTERVAL [COUNT]].
    """

    workspace: str
    """The workspace whose mount (WORKSPACE/mount) to count."""
    interval: float
    """
    Seconds between lines; 0: one line, what it did since it was mounted
    (INTERVAL).
    """
    count: int
    """How many lines; 0: until ^C (COUNT)."""
    o: bool
    """A line per kind of request too (-o)."""
    t: bool
    """Each line's time first (-t)."""
    y: bool
    """Not the first line, what it did since it was mounted (-y)."""

    @staticmethod
    def from_json(v: Any, at: str = "Mstat") -> Mstat:
        o = _object(v, at)
        _only(o, ("workspace", "interval", "count", "o", "t", "y"), at)
        return Mstat(
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            interval=_float(_field(o, "interval", at), f"{at}.interval"),
            count=_int(_field(o, "count", at), f"{at}.count"),
            o=_bool(_field(o, "o", at), f"{at}.o"),
            t=_bool(_field(o, "t", at), f"{at}.t"),
            y=_bool(_field(o, "y", at), f"{at}.y"),
        )

    def to_json(self) -> dict[str, Any]:
        return {
            "workspace": self.workspace,
            "interval": self.interval,
            "count": self.count,
            "o": self.o,
            "t": self.t,
            "y": self.y,
        }


@dataclass
class Mstop:
    """
    mstop's settings: every one, with its default (mstop has none of its own).
    Over them, in order: ./local.toml's [mstop] table, the environment's
    mstop.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mstop is run.
    """

    workspace: str
    """
    The workspace whose makerfs to stop; "": the only makerfs mounted
    (WORKSPACE on the command line).
    """
    timeout: float
    """
    If it hasn't stopped after this many seconds, stop it at once (what's
    still being made is killed, to be made at the next run); 0: wait
    (--timeout).
    """

    @staticmethod
    def from_json(v: Any, at: str = "Mstop") -> Mstop:
        o = _object(v, at)
        _only(o, ("workspace", "timeout"), at)
        return Mstop(
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            timeout=_float(_field(o, "timeout", at), f"{at}.timeout"),
        )

    def to_json(self) -> dict[str, Any]:
        return {"workspace": self.workspace, "timeout": self.timeout}


@dataclass
class Mtop:
    """
    mtop's settings: every one, with its default (mtop has none of its own).
    Over them, in order: ./local.toml's [mtop] table, the environment's
    mtop.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mtop is run.
    """

    workspace: str
    """
    The workspace whose mount (WORKSPACE/mount) to watch (WORKSPACE on the
    command line).
    """
    once: bool
    """Print it once, no screen redrawn (--once)."""
    n: float
    """How often to redraw, in seconds (-n)."""

    @staticmethod
    def from_json(v: Any, at: str = "Mtop") -> Mtop:
        o = _object(v, at)
        _only(o, ("workspace", "once", "n"), at)
        return Mtop(
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            once=_bool(_field(o, "once", at), f"{at}.once"),
            n=_float(_field(o, "n", at), f"{at}.n"),
        )

    def to_json(self) -> dict[str, Any]:
        return {"workspace": self.workspace, "once": self.once, "n": self.n}


@dataclass
class Mtree:
    """
    mtree's settings: every one, with its default (mtree has none of its own).
    Over them, in order: ./local.toml's [mtree] table, the environment's
    mtree.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mtree is run. On the
    command line: WORKSPACE [PATH].
    """

    workspace: str
    """The workspace (WORKSPACE)."""
    path: str
    """The path in its store to draw; "": all of it (PATH)."""
    depth: int
    """Only this many levels; 0: all of them (-L)."""
    dirs: bool
    """Directories only (-d)."""
    sizes: bool
    """Sizes, on disk (-s)."""

    @staticmethod
    def from_json(v: Any, at: str = "Mtree") -> Mtree:
        o = _object(v, at)
        _only(o, ("workspace", "path", "depth", "dirs", "sizes"), at)
        return Mtree(
            workspace=_str(_field(o, "workspace", at), f"{at}.workspace"),
            path=_str(_field(o, "path", at), f"{at}.path"),
            depth=_int(_field(o, "depth", at), f"{at}.depth"),
            dirs=_bool(_field(o, "dirs", at), f"{at}.dirs"),
            sizes=_bool(_field(o, "sizes", at), f"{at}.sizes"),
        )

    def to_json(self) -> dict[str, Any]:
        return {
            "workspace": self.workspace,
            "path": self.path,
            "depth": self.depth,
            "dirs": self.dirs,
            "sizes": self.sizes,
        }


@dataclass
class Mzfs:
    """
    mzfs's settings: every one, with its default (mzfs has none of its own).
    Over them, in order: ./local.toml's [mzfs] table, the environment's
    mzfs.KEY=VALUE, and the command line (see tools/mconfig.py). "" is a
    setting not set. Relative paths are from where mzfs is run. On the
    command line: DATASET [MOUNTPOINT [OWNER]].
    """

    dataset: str
    """
    The ZFS file system to make, and its parents if they're missing
    (required; DATASET).
    """
    mountpoint: str
    """Where it's mounted; "": ZFS's own, /POOL/... (MOUNTPOINT)."""
    owner: str
    """
    Who owns it, and its snapshots; "": the user logged in, the one who ran
    sudo if it's run by sudo (OWNER).
    """

    @staticmethod
    def from_json(v: Any, at: str = "Mzfs") -> Mzfs:
        o = _object(v, at)
        _only(o, ("dataset", "mountpoint", "owner"), at)
        return Mzfs(
            dataset=_str(_field(o, "dataset", at), f"{at}.dataset"),
            mountpoint=_str(_field(o, "mountpoint", at), f"{at}.mountpoint"),
            owner=_str(_field(o, "owner", at), f"{at}.owner"),
        )

    def to_json(self) -> dict[str, Any]:
        return {"dataset": self.dataset, "mountpoint": self.mountpoint, "owner": self.owner}


# the programs with settings, and their settings' classes: local.toml's
# tables, a table each, and no other
TOOLS: dict[str, type] = {
    "makerfs": Makerfs,
    "mdeps": Mdeps,
    "mpod": Mpod,
    "mrmdir": Mrmdir,
    "msetup": Msetup,
    "mstat": Mstat,
    "mstop": Mstop,
    "mtop": Mtop,
    "mtree": Mtree,
    "mzfs": Mzfs,
}
