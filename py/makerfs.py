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

# (annotations aren't evaluated as it runs: they may name what the Python
# that runs makers hasn't, TypeForm, TypeIs; see TYPE_CHECKING, below)
from __future__ import annotations

import asyncio
import errno as errnos
import functools
import importlib.util
import inspect
import io
import json
import os
import posixpath
import shlex
import sys
import time
import traceback
import types
import typing
import weakref
from collections.abc import AsyncGenerator, Awaitable, Callable, Generator, Hashable, Sequence
from contextlib import asynccontextmanager, contextmanager, nullcontext
from dataclasses import dataclass, field
from datetime import UTC, datetime
from pathlib import Path, PurePosixPath
from typing import (
    IO,
    TYPE_CHECKING,
    Literal,
    NoReturn,
    TypeAliasType,
    Union,
    get_args,
    get_origin,
    is_typeddict,
    overload,
)

# Makers run on Python 3.12 and later (an image's, often older than the
# type checkers'), which hasn't these: they're only the type checkers' (both
# have typing_extensions' stubs), as annotations, never evaluated.
if TYPE_CHECKING:
    from typing_extensions import TypeForm, TypeIs  # pyright: ignore[reportMissingModuleSource]

__all__ = [
    "Maker",
    "Directory",
    "entry",
    "Entry",
    "File",
    "Link",
    "Json",
    "checked",
    "Request",
    "MountPath",
    "Ran",
    "Names",
    "Failed",
    "fail",
    "note",
    "blocking",
    "limit",
    "once",
]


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
type Dest = int | IO[bytes] | IO[str] | None
# what JSON holds
type Json = None | bool | int | float | str | list[Json] | dict[str, Json]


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
    verb: str  # list, produce or names
    name: str | None  # produce's
    tx: int  # its transaction: whose reads are recorded
    dir: str  # the directory it makes, from the mount's root
    output: Path  # where what it makes goes
    mount: Path
    # by template variable: the instance's name (as programs run get it,
    # $course), and its directory
    vars: dict[str, str] = field(default_factory=lambda: {})
    dirs: dict[str, MountPath] = field(default_factory=lambda: {})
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
    def waiting(self) -> Generator[None]:
        """while it waits for its turn at something (a limit; hardware
        threads): blocked, not working, to whoever watches"""
        self._doing(turns=1)
        try:
            yield
        finally:
            self._doing(turns=-1)

    @asynccontextmanager
    async def turn(self, limit: asyncio.Semaphore) -> AsyncGenerator[None]:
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
            p = posixpath.normpath(s[len(str(self.mount)) :].lstrip("/") or ".")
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

    async def _ask(self, op: str, rel: PathLike, outside: bool) -> dict[str, Json]:
        p = self._rel(rel)
        got = await _call({"op": op, "tx": None if outside else self.tx, "path": p})
        if "errno" in got:
            e = _field(got, "errno", int)
            raise OSError(e, os.strerror(e), p)
        return got

    async def path(self, rel: PathLike, outside: bool = False) -> Path:
        """where `rel` is (a file's bytes, or a product directory's tree), read
        by the request (unless `outside`: not recorded). A computed
        directory's real one holds only its own files: list it with
        listdir."""
        return Path(_field(await self._ask("path", rel, outside), "real", str))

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

    @overload
    async def read_json(self, rel: PathLike, *, outside: bool = False) -> Json: ...
    @overload
    async def read_json[T](self, rel: PathLike, shape: TypeForm[T], *, outside: bool = False) -> T: ...
    async def read_json(self, rel: PathLike, shape: TypeForm[object] = Json, *, outside: bool = False) -> object:
        """`rel`'s JSON: any (Json), or, given its `shape`, checked to be
        that (a type: dict[str, int], a TypedDict, list[Course], int | None...), so
        what's wrong with it fails here, saying where:
        await req.read_json("aliases.json", dict[str, int])"""
        value: object = json.loads(await self.read_text(rel, outside))
        _check(value, shape, str(rel))
        return value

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
        return sorted(_field(await self._ask("list", rel, outside), "names", list[str]))

    # --- running programs ---

    @overload
    async def run(
        self,
        args: Sequence[str | os.PathLike[str]],
        *,
        cwd: PathLike = ".",
        check: bool = True,
        input: bytes | None = None,
        text: Literal[False] = False,
        env: dict[str, str] | None = None,
        stdout: Dest = asyncio.subprocess.PIPE,
        stderr: Dest = asyncio.subprocess.PIPE,
        outside: bool = False,
        limit: asyncio.Semaphore | None = None,
        keep: int | None = None,
        say: bool = False,
    ) -> Ran[bytes]: ...

    @overload
    async def run(
        self,
        args: Sequence[str | os.PathLike[str]],
        *,
        cwd: PathLike = ".",
        check: bool = True,
        input: bytes | None = None,
        text: Literal[True],
        env: dict[str, str] | None = None,
        stdout: Dest = asyncio.subprocess.PIPE,
        stderr: Dest = asyncio.subprocess.PIPE,
        outside: bool = False,
        limit: asyncio.Semaphore | None = None,
        keep: int | None = None,
        say: bool = False,
    ) -> Ran[str]: ...

    async def run(
        self,
        args: Sequence[str | os.PathLike[str]],
        *,
        cwd: PathLike = ".",
        check: bool = True,
        input: bytes | None = None,
        text: bool = False,
        env: dict[str, str] | None = None,
        stdout: Dest = asyncio.subprocess.PIPE,
        stderr: Dest = asyncio.subprocess.PIPE,
        outside: bool = False,
        limit: asyncio.Semaphore | None = None,
        keep: int | None = None,
        say: bool = False,
    ) -> Ran[bytes] | Ran[str]:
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
                where = _field(got, "real", str)
            else:
                p = self._rel(cwd)
                where = str(self.mount / p) if outside else str(self.mount / ".tx" / str(self.tx) / p)
        e = {
            **os.environ,
            **self.vars,
            "MAKERFS_OUT": str(self.output),
            "MAKERFS_TX": str(self.tx),
            "MAKERFS_MOUNT": str(self.mount),
            **(env or {}),
        }
        async with self.turn(limit) if limit else nullcontext():
            self._doing(programs=1)
            started = time.monotonic()
            if say:
                self.say(
                    f"$ {shlex.join(map(str, args))}" + ("" if where == str(self.scratch()) else f"  (in {where})")
                )
            try:
                proc = await asyncio.create_subprocess_exec(
                    *map(str, args),
                    cwd=where,
                    env=e,
                    stdin=asyncio.subprocess.PIPE if input is not None else asyncio.subprocess.DEVNULL,
                    stdout=stdout,
                    stderr=stderr,
                )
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
                kept += chunk[: keep - len(kept)]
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


# --- types, checked as the program runs -----------------------------------


def _check[T](value: object, shape: TypeForm[T], where: str) -> TypeIs[T]:
    """Whether `value` is `shape`: it is, or this fails, saying `where` it
    is and what's wrong. `value` is anything (what's checked); `shape` a
    type, as written: a class (exactly, for bool, int, float and str,
    though an int is a float), None, a union, a Literal, a list[X], a
    dict[str, X], a TypedDict, or an alias of one (Json)."""
    _conforms(value, shape, where)
    return True


# (what isinstance says of JSON's containers, element types and all: it
# can't name them, so a type checker has them unknown; as checked here,
# each element is anything, until it's checked in turn)
def _is_list(v: object) -> TypeIs[list[object]]:
    return isinstance(v, list)


def _is_dict(v: object) -> TypeIs[dict[object, object]]:
    return isinstance(v, dict)


def _is_frozenset(v: object) -> TypeIs[frozenset[object]]:
    return isinstance(v, frozenset)


def _conforms(value: object, form: object, where: str) -> None:
    """_check's work: `form` is a type as Python has it, as it runs (a class,
    None, typing's forms...), not as the type checker does (a TypeForm)"""
    if isinstance(form, TypeAliasType):
        try:
            return _conforms(value, form.__value__, where)
        except Failed:
            fail(f"{where} is {value!r}, not {form.__name__}")
    origin, args = get_origin(form), get_args(form)
    if form is None or form is types.NoneType:
        ok = value is None
    elif origin in (Union, types.UnionType):
        for a in args:
            try:
                return _conforms(value, a, where)
            except Failed:
                pass
        ok = False
    elif origin is Literal:
        ok = any(type(value) is type(a) and value == a for a in args)
    elif origin is list:
        if not _is_list(value):
            ok = False
        else:
            for i, v in enumerate(value):
                _conforms(v, args[0], f"{where}[{i}]")
            return
    elif origin is dict:
        if not _is_dict(value):
            ok = False
        else:
            for k, v in value.items():
                _conforms(k, args[0], f"{where}, a key")
                _conforms(v, args[1], f"{where}[{k!r}]")
            return
    elif is_typeddict(form) and isinstance(form, type):
        if not _is_dict(value):
            ok = False
        else:
            hints = typing.get_type_hints(form)
            required: object = getattr(form, "__required_keys__", None)
            if not _is_frozenset(required):
                fail(f"can't check {where} against {form}: its required keys are {required!r}")
            for k in sorted(str(k) for k in required if k not in value):
                fail(f"{where} has no {k!r}")
            for k, v in value.items():
                if isinstance(k, str) and k in hints:
                    _conforms(v, hints[k], f"{where}[{k!r}]")
            return
    elif form is float:
        ok = type(value) in (int, float)
    elif form is bool or form is int or form is str:
        ok = type(value) is form
    elif isinstance(form, type):
        ok = isinstance(value, form)
    else:
        fail(f"can't check {where} against {form}")
    if not ok:
        fail(
            f"{where} is {value!r}, not {form.__name__ if isinstance(form, type) else str(form).replace('typing.', '')}"
        )


def checked[T](value: object, shape: TypeForm[T], where: str = "a value") -> T:
    """`value`, checked to be `shape` (as read_json checks a file: see
    _check), else a failure saying `where` it is and what's wrong:
    checked(config.get("milestones"), list[dict[str, Json]], "config.json's milestones")"""
    if _check(value, shape, where):
        return value
    fail(f"{where} isn't {shape}")


def _field[T](msg: dict[str, Json], key: str, shape: TypeForm[T]) -> T:
    """`msg[key]`, checked to be `shape`"""
    value: object = msg.get(key)
    if _check(value, shape, f"the message's {key!r}"):
        return value
    fail(f"the message's {key!r} isn't {shape}")


# --- makers ---------------------------------------------------------------


def once[R](method: Callable[..., Awaitable[R]]) -> Callable[..., Awaitable[R]]:
    """An async method of a maker, run once per instance: later calls, with
    the same arguments, get the first call's result (or its exception), and
    calls while it's running wait for it.

    Safe, as an instance answers one request, in one transaction: what the
    first call read is recorded for that transaction already, so the rest
    can read nothing new. (Across requests, nothing is shared: each is a
    transaction of its own, and records its own reads.)"""
    # (by instance, its calls: by their arguments, the first's)
    calls: weakref.WeakKeyDictionary[Maker, dict[tuple[Hashable, ...], asyncio.Future[R]]] = weakref.WeakKeyDictionary()

    @functools.wraps(method)
    async def first(self: Maker, *args: Hashable) -> R:
        done = calls.setdefault(self, {})
        if args not in done:
            done[args] = asyncio.ensure_future(method(self, *args))
        return await done[args]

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


# --- directories: a maker derived from its entries ----------------------


class Link:
    """an entry that's a symbolic link: where it points"""

    def __init__(self, target: str) -> None:
        self.target = target


class File:
    """an entry that's a file: its contents (text, as UTF-8)"""

    def __init__(self, data: str | bytes) -> None:
        self.data = data.encode() if isinstance(data, str) else data


# What an entry is: a File, a Link or a Directory, or what's taken as
# one: str and bytes, a File of it; int, float and bool, a File of it as
# text, a line; Path, a Directory the method wrote itself, at self.at(NAME).
type Entry = File | Link | Directory | str | bytes | int | float | bool | Path

# an entry's method's marking: its name
_ENTRY = "_makerfs_entry"

# what an entry's declared type (Directory's aside) makes it: a file (""),
# a link ("@"), or a directory ("/")
_KINDS: dict[type, str] = {File: "", str: "", bytes: "", int: "", float: "", bool: "", Link: "@", Path: "/"}

# a method an entry can be: one that returns an Entry, or an async one
type _EntryMethod = Callable[..., Entry] | Callable[..., Awaitable[Entry]]


@overload
def entry[F: _EntryMethod](method: F, /) -> F: ...
@overload
def entry[F: _EntryMethod](name: str | None = None, /) -> Callable[[F], F]: ...
def entry(arg: _EntryMethod | str | None = None, /) -> object:
    """Marks a Directory's method as one of its entries: @entry, named as
    the method is; @entry("members.txt"), for a name Python's aren't. What
    it is comes from the type the method's declared to return."""

    def mark[F: _EntryMethod](method: F, name: str | None) -> F:
        setattr(method, _ENTRY, name or method.__name__)
        return method

    if callable(arg):
        return mark(arg, None)
    name = arg

    def named[F: _EntryMethod](method: F) -> F:
        return mark(method, name)

    return named


class Directory(Maker):
    """A maker derived from its entries, as a serializer is derived from a
    type: each method marked @entry is a name it makes, and the type it's
    declared to return is what that name is:

        File                a file, the value's contents
        Link                a link, the value where it points
        a Directory         a directory, the value's entries in it, each
                            as its type says (a nested record)

    and what's taken as one of those (see Entry):

        str, bytes          a File of it
        int, float, bool    a File of it as text, a line ("4", "true")
        Path                a directory the method wrote at self.at(NAME),
                            the value that path

    So list() is its entries' names, in the order they're defined (NAME@
    for a link, NAME/ for a directory), producing NAME calls its method and writes what it
    returns, and what's listed and what's made can't disagree. An entry
    with no declared type, or one not above, fails the maker when it's
    loaded; a value that isn't its declared type, when it's made.

    A nested Directory is made with the request of the entry that returns
    it (Box(self.req), and whatever else its own __init__ takes), and
    written whole, as part of that entry: what its entries read is read
    by that production. It's in the same maker.py, which, with it, has
    more than one Directory: the maker is the one no other returns.

    The template variables it declares (team: MountPath) are set on it, as
    a dataclass's fields are; one not given (names(), asked a level up,
    with one fewer) isn't set at all."""

    # where its entries go, if it's nested (see at)
    _at: Path | None = None

    @classmethod
    def entries(cls) -> dict[str, _Entry]:
        """its entries: by name, its method's name, its declared type, and
        what it is ("", a file; "@", a link; "/", a directory). (Found when
        first asked, not when the class is defined: an entry's type may be
        a Directory defined below it. The maker's loader asks.)"""
        if cls in _entries:
            return _entries[cls]
        found: dict[str, _Entry] = {}
        # (in the order they're defined, a base class's first, as a
        # dataclass's fields: the order they're listed in)
        attrs = dict.fromkeys(a for c in reversed(cls.__mro__) for a in vars(c))
        for attr in attrs:
            method: object = getattr(cls, attr, None)
            name: object = getattr(method, _ENTRY, None)
            if not isinstance(name, str) or not callable(method):
                continue
            where = f"{cls.__name__}.{attr}"
            if not name or "/" in name or name in (".", ".."):
                fail(f"{where}: {name!r} isn't a name")
            if name in found:
                fail(f"{cls.__name__} has two entries named {name!r}: {found[name].attr} and {attr}")
            try:
                hints = typing.get_type_hints(method)
            except NameError as e:
                fail(f"{where}'s type isn't defined: {e}")
            if "return" not in hints:
                fail(f"{where} doesn't say what {name} is: declare the type it returns")
            t: object = hints["return"]
            if isinstance(t, type) and issubclass(t, Directory):
                kind = "/"
            elif isinstance(t, type) and t in _KINDS:
                kind = _KINDS[t]
            else:
                fail(
                    f"{where} returns {getattr(t, '__name__', t)}, which an entry can't be "
                    f"(one of {', '.join(k.__name__ for k in _KINDS)}, or a Directory)"
                )
            found[name] = _Entry(attr, t, kind)
        _entries[cls] = found
        return found

    def __init__(self, req: Request, **dirs: MountPath | None) -> None:
        super().__init__(req)
        declared = typing.get_type_hints(type(self))
        for k, v in dirs.items():
            if k in declared and v is not None:
                setattr(self, k, v)

    @classmethod
    def nested(cls) -> set[type[Directory]]:
        """the Directories its entries are"""
        return {e.type for e in cls.entries().values() if issubclass(e.type, Directory)}

    def at(self, name: str) -> Path:
        """where its entry `name` goes: req.out(name), or, if it's nested,
        in the directory it's written to"""
        return self._at / name if self._at is not None else self.req.out(name)

    async def list(self) -> Names:
        return [name + e.kind for name, e in self.entries().items()]

    async def produce(self, name: str) -> None:
        if name not in self.entries():
            fail(f"{type(self).__name__} has no entry {name!r}")
        await self._write(name)

    async def _write(self, name: str) -> None:
        e = self.entries()[name]
        method: object = getattr(self, e.attr)
        assert callable(method)
        value: object = method()
        if inspect.isawaitable(value):
            value = await value
        out = self.at(name)
        where = f"{type(self).__name__}.{e.attr}"
        # (exactly its type: a bool is an int, to Python, but not here)
        _check(value, e.type, f"what {where} returned")
        match value:
            case File():
                out.write_bytes(value.data)
            case bool():
                out.write_text("true\n" if value else "false\n")
            case str():
                out.write_text(value)
            case bytes():
                out.write_bytes(value)
            case int() | float():
                out.write_text(f"{value}\n")
            case Link():
                out.symlink_to(value.target)
            case Directory():
                out.mkdir()
                value._at = out
                for n in value.entries():
                    await value._write(n)
            case Path() if value == out and out.is_dir():
                pass
            case _:
                fail(f"{where} returned {value}, not the directory it wrote, {out}")


@dataclass(frozen=True)
class _Entry:
    """a Directory's entry: its method's name, its declared type, and what
    it is ("", a file; "@", a link; "/", a directory)"""

    attr: str
    type: type
    kind: str


# by Directory, its entries (see Directory.entries)
_entries: dict[type[Directory], dict[str, _Entry]] = {}


# by maker directory: its code's version (see _version), and its class
_loaded: dict[str, tuple[tuple[tuple[str, int, int, int], ...], type[Maker]]] = {}
_count = 0


def _version(d: Path) -> tuple[tuple[str, int, int, int], ...]:
    """what the maker's code is now: its .py files, as stat has them"""
    v: list[tuple[str, int, int, int]] = []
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
    found = [
        c
        for c in vars(module).values()
        if isinstance(c, type) and issubclass(c, Maker) and c is not Maker and c.__module__ == pkg
    ]
    # (a Directory another returns is part of it, not a maker; and each's
    # entries are found now, so a wrong one fails the maker)
    found = [c for c in found if not any(issubclass(o, Directory) and c in o.nested() for o in found)]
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


async def _answer(msg: dict[str, Json]) -> None:
    reply: dict[str, Json] = {"id": _field(msg, "id", int)}
    try:
        r = Request(
            id=_field(msg, "id", int),
            verb=_field(msg, "verb", str),
            name=_field(msg, "name", str | None),
            tx=_field(msg, "tx", int),
            dir=_field(msg, "dir", str),
            output=Path(_field(msg, "out", str)),
            mount=Path(_field(msg, "mount", str)),
            vars=_field(msg, "vars", dict[str, str]) if msg.get("vars") else {},
            dirs={
                k: MountPath("/", d)
                for k, d in (_field(msg, "dirs", dict[str, str]) if msg.get("dirs") else {}).items()
            },
        )
    except Failed as e:
        reply["error"] = f"makerfs sent what isn't a request: {e}"
        _send(reply)
        return
    try:
        cls = _maker(Path(_field(msg, "maker", str)))
        if r.verb == "version":
            # (the maker's: what it's declared to return, int | None, isn't
            # what Python checks, so it's checked here; exactly an int, as a
            # bool is one, to Python)
            v: object = cls.version()
            if v is not None and type(v) is not int:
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
_calls: dict[int, asyncio.Future[dict[str, Json]]] = {}
_next_call = 0


def _send(msg: dict[str, Json]) -> None:
    _out.write(json.dumps(msg).encode() + b"\n")
    _out.flush()


async def _call(msg: dict[str, Json]) -> dict[str, Json]:
    global _next_call
    _next_call += 1
    c = _next_call
    f: asyncio.Future[dict[str, Json]] = asyncio.get_running_loop().create_future()
    _calls[c] = f
    _send({"call": c, **msg})
    return await f


async def _serve() -> None:
    loop = asyncio.get_running_loop()
    reader = asyncio.StreamReader(limit=1 << 24)
    await loop.connect_read_pipe(lambda: asyncio.StreamReaderProtocol(reader), sys.stdin)
    tasks: set[asyncio.Task[None]] = set()
    while line := await reader.readline():
        msg: object = json.loads(line)
        if not _check(msg, dict[str, Json], "a message from makerfs"):
            continue
        if "reply" in msg:
            if f := _calls.pop(_field(msg, "reply", int), None):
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
