"""Makers, in Python, all in one process: makerfs starts it (makerfs.serve)
on its first production, and asks it to list or produce, many requests at
once, each a task on one event loop.

A maker directory's (maker)/maker.py defines one subclass of Maker:

    import makerfs

    class Greetings(makerfs.Maker):
        def __init__(self, req, course, project=None, **_):
            super().__init__(req)        # self.req: the request it answers
            ...                          # and the instances it's in, each
                                         # its directory, a MountPath:
                                         # course.name is "os101" (names:
                                         # its parent's, one fewer; **_:
                                         # any others, as the tree grows)

        def label(self):                 # for the tests' log ($MAKERFS_LOG)
            return "greetings"

        async def list(self):            # the names it makes (NAME/ a
            return ["a.txt", "b/"]       # directory, NAME@ a link)

        async def produce(self, name):   # NAME, into req.out(NAME)
            text = await self.req.read_text("../inputs/greeting.txt")
            self.req.out(name).write_text(text)

        async def names(self):           # a template's maker: its
            return [...]                 # directory's instances

        @classmethod
        def version(cls):                # what it makes, as of this
            return 2                     # version (see Maker.version)

An instance answers one request, as a maker's process did, and is made
with it: the Request (its transaction, its directory, where its output
goes), and the template instances it's in, as keywords, each the
instance's directory (in courses/<course>/,
course=MountPath("/grader/courses/os101"): its .name is the instance's).
Nothing about a request is anywhere else: what reads, runs or says
something for it is given it.

What it reads, it reads through makerfs, which records the read for the
request's transaction, makes the name first if need be (or waits for
whoever's making it), and says where its bytes are: req.read_text("../x"),
req.path("../x"), req.listdir("../x"). Never with open() on the mount:
one process asks for its own products there, and a read waiting on a
production its own process makes would wait forever. (The process's
directory is an empty one, outside the mount: a relative path is nowhere.)
Programs it runs (req.run(...)) read through the mount, in the request's
view, as makers always have, and are recorded there; or, in a product,
from the store itself, the product recorded once.

Nothing blocks the event loop: what takes a while and isn't a program
(extracting a tar, copying a tree) goes to a thread, with blocking(...).
"""

import asyncio
import errno as errnos
import functools
import importlib.util
import io
import json
import os
import posixpath
import shlex
import sys
import time
import traceback
from collections.abc import AsyncIterator, Awaitable, Callable, Coroutine, Iterator, Sequence
from contextlib import asynccontextmanager, contextmanager, nullcontext
from dataclasses import dataclass, field
from datetime import UTC, datetime
from pathlib import Path, PurePosixPath
from typing import IO, Any, Literal, NoReturn, overload

__all__ = ["Maker", "Request", "MountPath", "Ran", "Names", "Failed", "fail", "note", "blocking", "limit", "once"]


class MountPath(PurePosixPath):
    """a path in the mount, from its root: MountPath("/grader/courses/os101")
    (/ is the mount's root, not the machine's). Wherever a request takes a
    path, a MountPath is one from the root, and a plain one is relative to
    the request's directory."""

# what list() and names() return: names, a line each (NAME/ a directory,
# NAME@ a link). (An alias, as a maker's `list` method hides the type's
# name in its class.)
type Names = list[str]
# a path: a MountPath (from the mount's root), or relative to a request's
# directory, or absolute (on the machine: in the mount, or, for a run's
# directory, anywhere)
type PathLike = str | os.PathLike[str]
# where a program's output goes (a pipe, nowhere, a file...)
type Dest = int | IO[Any] | None


class Failed(Exception):
    """a production that fails, and why (no traceback: the why says it)"""


def fail(why: str) -> NoReturn:
    raise Failed(why)


def note(line: str) -> None:
    """a line in $MAKERFS_LOG (the tests count what was asked)"""
    if log := os.environ.get("MAKERFS_LOG"):
        with open(log, "a") as f:
            f.write(line + "\n")


@dataclass
class Ran[T: (bytes, str)]:
    """what a program run said: bytes, or, run with text=True, str"""
    returncode: int
    stdout: T
    stderr: T


@dataclass
class Request:
    """what a maker is asked, and what it reads, runs and says for it"""
    id: int
    verb: str             # list, produce or names
    name: str | None      # produce's
    tx: int               # its transaction: whose reads are recorded
    dir: str              # the directory it makes, from the mount's root
    output: Path          # where what it makes goes
    mount: Path
    # by template variable: the instance's name (as programs run get it,
    # $course), and its directory
    vars: dict[str, str] = field(default_factory=dict)
    dirs: dict[str, MountPath] = field(default_factory=dict)
    # programs it's running, and turns it's waiting for (see _doing)
    _programs: int = 0
    _turns: int = 0

    def here(self) -> MountPath:
        """the directory it makes"""
        return MountPath("/", self.dir)

    # --- where things go ---

    def out(self, *parts: str) -> Path:
        """where what it makes goes (and `parts` below)"""
        return self.output.joinpath(*parts)

    def scratch(self) -> Path:
        """the production's own space in the store, removed after it, outside
        the mount (out() is in it)"""
        return self.output.parent

    def say(self, line: str) -> None:
        """a line for whoever watches makerfs, kept in the production's log
        (the store's production_logs/), timed"""
        _send({"id": self.id, "log": line})

    # --- what it's doing, for whoever watches (mtop): nothing depends on it ---

    def describe(self, text: str) -> None:
        """what the production is, in words, for whoever watches: mtop shows
        it in place of the path it makes. Again to change it."""
        _send({"id": self.id, "about": text})

    def happy(self) -> None:
        """what it makes is, by the maker's own lights, a success (a test that
        passed, say). Only for whoever watches: mtop counts the happy and
        the sad among what's made, and shows the latest sad ones. A maker
        that never says has no opinion (most don't); one that says twice is
        taken at its last word. Kept in the production's log too."""
        _send({"id": self.id, "mood": "happy"})

    def sad(self, why: str = "") -> None:
        """what it makes is, by the maker's own lights, a failure, and `why`
        (a test that failed, say): it's still made, and kept (a production
        that fails, an exception or makerfs.fail, is neither). See happy."""
        _send({"id": self.id, "mood": "sad", "why": why})

    def _doing(self, programs: int = 0, turns: int = 0) -> None:
        self._programs += programs
        self._turns += turns
        _send({"id": self.id, "programs": self._programs, "turns": self._turns})

    @contextmanager
    def waiting(self) -> Iterator[None]:
        """while it waits for its turn at something (a limit; hardware
        threads): blocked, not working, to whoever watches"""
        self._doing(turns=1)
        try:
            yield
        finally:
            self._doing(turns=-1)

    @asynccontextmanager
    async def turn(self, limit: asyncio.Semaphore) -> AsyncIterator[None]:
        """a turn at `limit` (see limit), waited for if need be, and held
        until the end of the async with"""
        if limit.locked():
            with self.waiting():
                await limit.acquire()
        else:
            await limit.acquire()
        try:
            yield
        finally:
            limit.release()

    # --- reading, through makerfs ---

    def _rel(self, rel: PathLike) -> str:
        """`rel` (from the mount's root, a MountPath; from the request's
        directory; or, absolute, in the mount), as a path from the mount's
        root"""
        s = os.fspath(rel)
        if isinstance(rel, MountPath):
            p = posixpath.normpath(s.lstrip("/") or ".")
        elif os.path.isabs(s):
            if not self._in_mount(s):
                raise OSError(errnos.ENOENT, "not in the mount", s)
            p = posixpath.normpath(s[len(str(self.mount)):].lstrip("/") or ".")
        else:
            p = posixpath.normpath(posixpath.join(self.dir, s))
        if p == ".":
            return ""
        if p == ".." or p.startswith("../") or p.startswith("/"):
            raise OSError(errnos.ENOENT, "outside the mount", s)
        return p

    def _in_mount(self, p: PathLike) -> bool:
        m, s = str(self.mount), os.fspath(p)
        return s == m or s.startswith(m + "/")

    async def _ask(self, op: str, rel: PathLike, outside: bool) -> dict[str, Any]:
        p = self._rel(rel)
        got = await _call({"op": op, "tx": None if outside else self.tx, "path": p})
        if "errno" in got:
            e = got["errno"]
            raise OSError(e, os.strerror(e), p)
        return got

    async def path(self, rel: PathLike, outside: bool = False) -> Path:
        """where `rel` is (a file's bytes, or a product directory's tree), read
        by the request (unless `outside`: not recorded). A computed
        directory's real one holds only its own files: list it with
        listdir."""
        return Path((await self._ask("path", rel, outside))["real"])

    async def exists(self, rel: PathLike, outside: bool = False) -> bool:
        try:
            await self._ask("path", rel, outside)
            return True
        except FileNotFoundError:
            return False

    async def is_dir(self, rel: PathLike, outside: bool = False) -> bool:
        try:
            return (await self.path(rel, outside)).is_dir()
        except FileNotFoundError:
            return False

    async def read_bytes(self, rel: PathLike, outside: bool = False) -> bytes:
        return (await self.path(rel, outside)).read_bytes()

    async def read_text(self, rel: PathLike, outside: bool = False) -> str:
        return (await self.path(rel, outside)).read_text()

    async def read_json(self, rel: PathLike, outside: bool = False) -> Any:
        return json.loads(await self.read_text(rel, outside))

    async def clock(self, name: str) -> datetime:
        """Clock `name` (.clock/NAME), read: what the request makes is made
        again when it's refreshed, as with any read. When it last was.

        A clock is how a maker says it looks outside the tree (at a server,
        a dropbox): refreshing it, people's or a tool's to do (`touch
        .clock/NAME`, --refresh), is what tells makerfs that may have
        changed. Never a maker's: a refresh makes stale what read the
        clock, its own production too."""
        if not name or "/" in name or name in (".", ".."):
            raise ValueError(f"not a clock's name: {name!r}")
        text = await self.read_text(MountPath("/.clock", name))
        return datetime.fromtimestamp(int(text.split()[0]) if text.split() else 0, UTC)

    async def listdir(self, rel: PathLike = ".", outside: bool = False) -> list[str]:
        """the names in directory `rel`, as the mount lists them (a computed
        one's: its files, its instances, its maker's names), sorted"""
        return sorted((await self._ask("list", rel, outside))["names"])

    # --- running programs ---

    @overload
    async def run(self, args: Sequence[str | os.PathLike[str]], *, cwd: PathLike = ".", check: bool = True,
                  input: bytes | None = None, text: Literal[False] = False, env: dict[str, str] | None = None,
                  stdout: Dest = asyncio.subprocess.PIPE, stderr: Dest = asyncio.subprocess.PIPE,
                  outside: bool = False, limit: asyncio.Semaphore | None = None, keep: int | None = None,
                  say: bool = False) -> Ran[bytes]: ...

    @overload
    async def run(self, args: Sequence[str | os.PathLike[str]], *, cwd: PathLike = ".", check: bool = True,
                  input: bytes | None = None, text: Literal[True], env: dict[str, str] | None = None,
                  stdout: Dest = asyncio.subprocess.PIPE, stderr: Dest = asyncio.subprocess.PIPE,
                  outside: bool = False, limit: asyncio.Semaphore | None = None, keep: int | None = None,
                  say: bool = False) -> Ran[str]: ...

    async def run(self, args: Sequence[str | os.PathLike[str]], *, cwd: PathLike = ".", check: bool = True,
                  input: bytes | None = None, text: bool = False, env: dict[str, str] | None = None,
                  stdout: Dest = asyncio.subprocess.PIPE, stderr: Dest = asyncio.subprocess.PIPE,
                  outside: bool = False, limit: asyncio.Semaphore | None = None,
                  keep: int | None = None, say: bool = False) -> Ran[bytes] | Ran[str]:
        """runs `args` in `cwd` (from the request's directory; or, absolute, a
        directory outside the mount), and what it said. In a product, it
        runs in the store's copy (the product read, once); elsewhere in the
        mount, in the request's view, where what it reads is recorded
        (unless `outside`). With `check`, a failure fails the production.
        With `limit` (see limit), it waits its turn, once `cwd` is ready
        (never holding a turn while what it needs is made, which may need
        one). With `keep`, only the first `keep` bytes of what it writes to
        stdout and to stderr are kept, the rest read and dropped: all of it
        is held here, otherwise, in the one process that answers every
        request, and a program that writes without end (a test, until its
        timeout) takes them all down. With `say`, its command line is said
        (see say) as it starts, and how it ended, and how long it took."""
        where: str
        if not isinstance(cwd, MountPath) and os.path.isabs(cwd) and not self._in_mount(cwd):
            where = os.fspath(cwd)
        else:
            # (made, or found fresh, first: going there, the program asks
            # makerfs about each name on the way, and a program starting
            # holds this process up until it's started)
            got = await self._ask("path", cwd, outside)
            if got.get("product"):
                where = got["real"]
            else:
                p = self._rel(cwd)
                where = str(self.mount / p) if outside else str(self.mount / ".tx" / str(self.tx) / p)
        e = {**os.environ, **self.vars, "MAKERFS_OUT": str(self.output), "MAKERFS_TX": str(self.tx),
             "MAKERFS_MOUNT": str(self.mount), **(env or {})}
        async with self.turn(limit) if limit else nullcontext():
            self._doing(programs=1)
            started = time.monotonic()
            if say:
                self.say(f"$ {shlex.join(map(str, args))}" + ("" if where == str(self.scratch()) else f"  (in {where})"))
            try:
                proc = await asyncio.create_subprocess_exec(
                    *map(str, args), cwd=where, env=e,
                    stdin=asyncio.subprocess.PIPE if input is not None else asyncio.subprocess.DEVNULL,
                    stdout=stdout, stderr=stderr)
                o: bytes | None
                err: bytes | None
                if keep is None:
                    o, err = await proc.communicate(input)
                else:
                    o, err = await _kept(proc, input, keep)
            finally:
                self._doing(programs=-1)
        o, err = o or b"", err or b""
        code = proc.returncode if proc.returncode is not None else -1
        if say:
            self.say(f"  exit {code} ({time.monotonic() - started:.2f}s)")
        if check and code != 0:
            msg = err.decode(errors="replace").strip()
            fail(f"{' '.join(map(str, args))}: {msg or f'exit {code}'}")
        if text:
            return Ran(code, o.decode(errors="replace"), err.decode(errors="replace"))
        return Ran(code, o, err)


async def _kept(proc: asyncio.subprocess.Process, input: bytes | None, keep: int) -> tuple[bytes | None, bytes | None]:
    """proc's stdout and stderr (those piped), but only the first `keep`
    bytes of each, once it's ended, given `input`"""
    async def feed() -> None:
        if proc.stdin is None:
            return
        try:
            if input:
                proc.stdin.write(input)
                await proc.stdin.drain()
        except (BrokenPipeError, ConnectionResetError):
            pass
        finally:
            proc.stdin.close()

    async def first(s: asyncio.StreamReader | None) -> bytes | None:
        if s is None:
            return None
        kept = bytearray()
        while chunk := await s.read(1 << 16):
            if len(kept) < keep:
                kept += chunk[:keep - len(kept)]
        return bytes(kept)

    _, o, err = await asyncio.gather(feed(), first(proc.stdout), first(proc.stderr))
    await proc.wait()
    return o, err


async def blocking[**P, R](f: Callable[P, R], *args: P.args, **kwargs: P.kwargs) -> R:
    """f(...), on a thread: what takes a while and isn't a program"""
    return await asyncio.to_thread(f, *args, **kwargs)


_limits: dict[str, asyncio.Semaphore] = {}


def limit(name: str, n: int) -> asyncio.Semaphore:
    """a limit shared by every maker: at most `n` at once in
    `async with req.turn(limit(name, n)):`, or a req.run(..., limit=...)
    (the first `n` asked for is the one)"""
    if name not in _limits:
        _limits[name] = asyncio.Semaphore(n)
    return _limits[name]


# --- makers ---------------------------------------------------------------

def once[R](method: Callable[..., Coroutine[Any, Any, R]]) -> Callable[..., Awaitable[R]]:
    """An async method of a maker, run once per instance: later calls, with
    the same arguments, get the first call's result (or its exception), and
    calls while it's running wait for it.

    Safe, as an instance answers one request, in one transaction: what the
    first call read is recorded for that transaction already, so the rest
    can read nothing new. (Across requests, nothing is shared: each is a
    transaction of its own, and records its own reads.)"""
    @functools.wraps(method)
    async def first(self: "Maker", *args: Any) -> R:
        done: dict[tuple[str, tuple[Any, ...]], asyncio.Future[R]] = self.__dict__.setdefault("_once", {})
        key = (method.__name__, args)
        if key not in done:
            done[key] = asyncio.ensure_future(method(self, *args))
        return await done[key]
    return first


class Maker:
    """a maker directory's maker: an instance per request, made with it and
    its template variables (which a maker that needs none can leave to
    this)"""

    def __init__(self, req: Request, **_: MountPath | None):
        self.req = req

    @classmethod
    def version(cls) -> int | None:
        """What it makes, as of this code: a number its author raises when
        a change to the maker (its (maker)/ files, all of them) changes what
        it makes, and only then. What it made is made again only when it's
        raised: an edit that keeps it (a log line, a faster way to the same
        result) remakes nothing. None (this): no version, so any edit to its
        files remakes all it made. Asked of the class, not an instance: a
        template's maker has one for all its instances."""
        return None

    def label(self) -> str | None:
        """what $MAKERFS_LOG calls it (None: nothing logged)"""
        return None

    async def list(self) -> Names:
        return []

    async def produce(self, name: str) -> None:
        pass

    async def names(self) -> Names:
        return []


# by maker directory: its code's version (see _version), and its class
_loaded: dict[str, tuple[tuple[tuple[str, int, int, int], ...], type[Maker]]] = {}
_count = 0


def _version(d: Path) -> tuple[tuple[str, int, int, int], ...]:
    """what the maker's code is now: its .py files, as stat has them"""
    v = []
    for f in sorted(d.glob("*.py")):
        st = f.stat()
        v.append((f.name, st.st_mtime_ns, st.st_size, st.st_ino))
    return tuple(v)


def _maker(d: Path) -> type[Maker]:
    """directory `d`'s maker class, loaded again if its code changed
    (requests already answering keep the one they started with)"""
    global _count
    key = str(d)
    v = _version(d)
    if key in _loaded and _loaded[key][0] == v:
        return _loaded[key][1]
    if not (d / "maker.py").is_file():
        fail(f"no maker.py in {d}")
    # (a package of its own, so maker.py can import what's beside it:
    # from . import cpus)
    _count += 1
    pkg = f"_maker{_count}"
    spec = importlib.util.spec_from_file_location(pkg, d / "maker.py", submodule_search_locations=[str(d)])
    if spec is None or spec.loader is None:
        fail(f"can't load {d / 'maker.py'}")
    module = importlib.util.module_from_spec(spec)
    sys.modules[pkg] = module
    spec.loader.exec_module(module)
    found = [c for c in vars(module).values()
             if isinstance(c, type) and issubclass(c, Maker) and c is not Maker and c.__module__ == pkg]
    if len(found) != 1:
        fail(f"{d / 'maker.py'} defines {len(found)} makers, not one")
    _loaded[key] = (v, found[0])
    return found[0]


# What says the machine is short of something (room, memory, files), not
# that the maker, or what it read, is wrong: such a failure is tried again
# at the next read, rather than kept until something it read changes.
# (Not EIO: what the mount says when what was read failed, which makerfs
# itself tells apart.)
_UNWELL = {errnos.ENOSPC, errnos.EDQUOT, errnos.ENOMEM, errnos.EMFILE, errnos.ENFILE}


def _unwell(e: BaseException | None) -> bool:
    """whether `e`, or what it was raised from, says the machine's unwell"""
    seen = 0
    while e is not None and seen < 20:
        if isinstance(e, OSError) and e.errno in _UNWELL:
            return True
        e = e.__cause__ or e.__context__
        seen += 1
    return False


async def _answer(msg: dict[str, Any]) -> None:
    r = Request(id=msg["id"], verb=msg["verb"], name=msg.get("name"), tx=msg["tx"], dir=msg["dir"],
                output=Path(msg["out"]), mount=Path(msg["mount"]), vars=msg.get("vars") or {},
                dirs={k: MountPath("/", d) for k, d in (msg.get("dirs") or {}).items()})
    reply: dict[str, Any] = {"id": r.id}
    try:
        cls = _maker(Path(msg["maker"]))
        if r.verb == "version":
            v = cls.version()
            if v is not None and (isinstance(v, bool) or not isinstance(v, int)):
                fail(f"{cls.__name__}.version() is {v!r}, not a whole number (or None)")
            reply["listed"] = [] if v is None else [str(v)]
            reply["ok"] = True
            _send(reply)
            return
        try:
            m = cls(r, **r.dirs)
        except TypeError as e:
            fail(f"{cls.__name__} isn't made with {', '.join(r.vars) or 'no variables'}: {e}")
        if (label := m.label()) and os.environ.get("MAKERFS_LOG"):
            note(" ".join([label, r.verb, *([r.name] if r.name else [])]))
        if r.verb == "list":
            reply["listed"] = [str(n) for n in await m.list()]
        elif r.verb == "names":
            reply["listed"] = [str(n) for n in await m.names()]
        elif r.name is not None:
            await m.produce(r.name)
        else:
            fail("asked to produce no name")
        reply["ok"] = True
    except (Failed, OSError) as e:
        reply["error"] = str(e)
        reply["unwell"] = _unwell(e)
    except SystemExit as e:
        reply["error"] = str(e.code) if e.code not in (None, 0) else "exited"
    except Exception as e:
        for line in traceback.format_exc().rstrip().splitlines():
            r.say(line)
        reply["error"] = f"{type(e).__name__}: {e}"
        reply["unwell"] = _unwell(e)
    _send(reply)


# --- the protocol: JSON lines, both ways ---------------------------------

# the protocol's end of stdout (see serve)
_out: IO[bytes] = io.BytesIO()
# calls made, by number, waiting for their replies
_calls: dict[int, asyncio.Future[dict[str, Any]]] = {}
_next_call = 0


def _send(msg: dict[str, Any]) -> None:
    _out.write(json.dumps(msg).encode() + b"\n")
    _out.flush()


async def _call(msg: dict[str, Any]) -> dict[str, Any]:
    global _next_call
    _next_call += 1
    c = _next_call
    f: asyncio.Future[dict[str, Any]] = asyncio.get_running_loop().create_future()
    _calls[c] = f
    _send({"call": c, **msg})
    return await f


async def _serve() -> None:
    loop = asyncio.get_running_loop()
    reader = asyncio.StreamReader(limit=1 << 24)
    await loop.connect_read_pipe(lambda: asyncio.StreamReaderProtocol(reader), sys.stdin)
    tasks: set[asyncio.Task[None]] = set()
    while line := await reader.readline():
        msg = json.loads(line)
        if "reply" in msg:
            if f := _calls.pop(msg["reply"], None):
                f.set_result(msg)
            continue
        t = asyncio.create_task(_answer(msg))
        tasks.add(t)
        t.add_done_callback(tasks.discard)
    # (makerfs is gone, however it went: nothing's left to answer, and
    # nothing to wait for)
    os._exit(0)


def serve() -> None:
    """answers makerfs, on stdin and stdout, until it closes stdin"""
    global _out
    sys.dont_write_bytecode = True
    # (the protocol has stdout to itself: what's printed, and what the
    # programs run write there, goes to stderr, which makerfs shows as the
    # makers' process's, belonging to no request: a request's lines are its
    # req.say's)
    _out = os.fdopen(os.dup(1), "wb")
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    sys.modules.setdefault("makerfs", sys.modules[__name__])
    asyncio.run(_serve())
