#!/usr/bin/env -S python3 -P
# The hardware threads tests run on, and who has which (for maker.py: each
# test waits in its own process).
#
# The threads are this process's: its affinity, which is whatever the
# machine gave it (all of them, or its cgroup's AllowedCPUs: see DESIGN.md,
# "Reserving the grader's threads"). They're grouped as the hardware is:
# threads of one core (siblings), cores sharing an L3 cache.
#
# Given only some of the machine's threads (a partition of its own), the
# grader keeps one core of them for itself (makerfs, git, preparing code),
# and tests share the rest. Given all of them, it shares them with whatever
# else runs, so it leaves as many as are busy (the grader's formula,
# (threads - 1) / cores, with the 1 replaced by that).
#
# Busy is measured, not the load average: the load counts processes waiting
# on a file system as running, so the tests waiting on makerfs (for their
# code, say, hundreds at once in a run) made the machine look full while
# nearly all of it was idle, and tests went one at a time.
#
# A test runs on threads it holds: a lock each (flock, so a test that dies
# lets go), in a directory every run on this machine shares, so the limit
# holds across all of them. A test is given whole cores where it can (a
# lone thread, a core to itself while there's one free), all in one L3
# group where they fit, and is pinned to them.
#
#   ./cpus.py     shows the layout
import fcntl
import math
import os
import re
import sys
import tempfile
import time
from collections.abc import Iterable, Iterator
from contextlib import contextmanager
from io import TextIOWrapper
from pathlib import Path

SYS = Path("/sys/devices/system/cpu")
LOCKS = Path(os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir()) / f"grader-cpus-{os.getuid()}"
# a core: its hardware threads (siblings), in order
type Core = tuple[int, ...]


def parse(text: str) -> set[int]:
    """a kernel CPU list ("0-2,12-14") as a set"""
    cpus: set[int] = set()
    for part in text.strip().split(","):
        if part:
            lo, _, hi = part.partition("-")
            cpus.update(range(int(lo), int(hi or lo) + 1))
    return cpus


def show(cpus: Iterable[int]) -> str:
    """a set as a kernel CPU list"""
    out: list[str] = []
    run: list[int] = []
    for c in sorted(cpus):
        if run and c == run[-1] + 1:
            run.append(c)
        else:
            if run:
                out.append(f"{run[0]}-{run[-1]}" if len(run) > 1 else f"{run[0]}")
            run = [c]
    if run:
        out.append(f"{run[0]}-{run[-1]}" if len(run) > 1 else f"{run[0]}")
    return ",".join(out)


def read(path: Path) -> str | None:
    try:
        return path.read_text()
    except OSError:
        return None


def l3_of(cpu: int) -> set[int] | None:
    for index in sorted((SYS / f"cpu{cpu}" / "cache").glob("index*")):
        if (read(index / "level") or "").strip() == "3":
            return parse(read(index / "shared_cpu_list") or "")
    return None


def times() -> dict[int, tuple[int, int]]:
    """by thread: the time it's been busy, and in all, since boot (in
    ticks, from /proc/stat)"""
    out = {}
    for line in (read(Path("/proc/stat")) or "").splitlines():
        if m := re.match(r"cpu(\d+) (.*)", line):
            t = [int(x) for x in m.group(2).split()]
            # (idle and iowait: not busy)
            idle = t[3] + (t[4] if len(t) > 4 else 0)
            # (guest time is in user time already)
            total = sum(t[:8])
            out[int(m.group(1))] = (total - idle, total)
    return out


class Busy:
    """how many of `cpus` are busy: what they did between one reading and
    the next (a quarter of a second, at least)"""

    def __init__(self, cpus: set[int]):
        self.cpus = cpus
        self.last = times()
        self.at = time.monotonic()

    def now(self) -> float:
        wait = 0.25 - (time.monotonic() - self.at)
        if wait > 0:
            time.sleep(wait)
        cur = times()
        busy = 0.0
        for c in self.cpus:
            if c in cur and c in self.last and cur[c][1] > self.last[c][1]:
                busy += (cur[c][0] - self.last[c][0]) / (cur[c][1] - self.last[c][1])
        self.last, self.at = cur, time.monotonic()
        return busy


class Layout:
    """the threads: `allowed` (this process's), grouped as `groups` (L3
    groups, of cores, of threads); `kept` (the grader's own core, if it has
    a partition), and `pool`, the rest, for tests"""

    def __init__(self, allowed: set[int] | None = None):
        self.allowed = set(allowed if allowed is not None else os.sched_getaffinity(0))
        self.partitioned = len(self.allowed) < (os.cpu_count() or len(self.allowed))
        groups: dict[tuple[int, ...], set[Core]] = {}
        for cpu in self.allowed:
            core = (parse(read(SYS / f"cpu{cpu}/topology/thread_siblings_list") or "") & self.allowed) or {cpu}
            l3 = (l3_of(cpu) or self.allowed) & self.allowed
            groups.setdefault(tuple(sorted(l3)), set()).add(tuple(sorted(core)))
        self.groups = [sorted(cores) for _, cores in sorted(groups.items())]
        self.kept: set[int] = set()
        if self.partitioned and sum(map(len, self.groups)) > 1:
            # the first core of the smallest group: a group too small for
            # most tests anyway
            self.kept = set(min(self.groups, key=len)[0])
        self.pool = self.allowed - self.kept

    def spare(self, held: int, busy: float) -> int:
        """how many threads tests may hold, `held` of them held now, `busy`
        of them busy (see Busy)"""
        if self.partitioned:
            return len(self.pool)
        # the busy threads count the tests running, which are held: leave
        # what the rest is using, and always a thread
        return len(self.pool) - max(1, math.ceil(busy - held))

    def jobs(self, cores: int) -> int:
        """how many tests of `cores` threads each go at once, as things are"""
        return max(1, self.spare(0, Busy(self.pool).now()) // cores)

    def place(self, free: set[int], n: int) -> list[int]:
        """`n` of the free threads, for one test: whole cores first; what's
        left over (a thread, of an odd `n`) from a free core if there is
        one (not sharing a core with another test), else from a core half
        taken; all in one L3 group if one has room, the one where they share
        cores with other tests least, and then the one that fits them most
        snugly; else across the fullest first"""

        def pick(cores: list[Core], want: int) -> list[int]:
            got: list[int] = []
            whole = [c for c in cores if set(c) <= free]
            partial = [c for c in cores if set(c) & free and not set(c) <= free]
            for c in whole:
                if len(c) <= want - len(got):
                    got += c
            for c in whole + partial:
                for t in c:
                    if len(got) < want and t in free and t not in got:
                        got.append(t)
            return got

        def free_in(cores: list[Core]) -> int:
            return sum(t in free for c in cores for t in c)

        def shared(got: list[int], cores: list[Core]) -> int:
            """how many of `got` share a core with another test"""
            return sum(1 for c in cores if set(c) & set(got) and set(c) - set(got) - free for _ in set(c) & set(got))

        fits = [(shared(got, g), free_in(g), got) for g in self.groups if free_in(g) >= n for got in [pick(g, n)]]
        if fits:
            return min(fits, key=lambda f: f[:2])[2]
        got: list[int] = []
        for g in sorted(self.groups, key=free_in, reverse=True):
            got += pick(g, n - len(got))
        return got


def take(n: int, layout: Layout) -> dict[int, TextIOWrapper]:
    """`n` threads, waited for if need be: each one's lock, held"""
    busy = Busy(layout.pool)
    while True:
        # (measured first: never waiting with the lock held)
        now = busy.now()
        # (one test at a time looks for threads)
        with open(LOCKS / "alloc", "w") as alloc:
            fcntl.flock(alloc, fcntl.LOCK_EX)
            free: dict[int, TextIOWrapper] = {}
            for c in sorted(layout.pool):
                f = open(LOCKS / str(c), "w")
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    free[c] = f
                except BlockingIOError:
                    f.close()
            taken = len(layout.pool) - len(free)
            mine: list[int] = []
            if len(free) >= n and (taken == 0 or taken + n <= layout.spare(taken, now)):
                mine = layout.place(set(free), n)
            for c in set(free) - set(mine):
                free.pop(c).close()
            if mine:
                return free
        time.sleep(0.5)


@contextmanager
def held(n: int) -> Iterator[list[int]]:
    """`n` threads for a test, held until the end of the with"""
    layout = Layout()
    if n > len(layout.pool):
        raise SystemExit(f"a test needs {n} threads; there are {len(layout.pool)} ({show(layout.pool)})")
    LOCKS.mkdir(mode=0o700, exist_ok=True)
    mine = take(n, layout)
    try:
        yield sorted(mine)
    finally:
        for f in mine.values():
            f.close()


if __name__ == "__main__":
    layout = Layout()
    print(f"threads   {show(layout.allowed)} ({len(layout.allowed)} of the machine's {os.cpu_count()})")
    for g in layout.groups:
        print(f"  L3 group  {'  '.join(show(c) for c in g)}")
    if layout.partitioned:
        print(
            f"a partition: the grader keeps {show(layout.kept) or 'nothing'}, tests share {show(layout.pool)}"
            f" ({len(layout.pool)})"
        )
    else:
        busy = Busy(layout.pool).now()
        print(
            f"the whole machine: tests share {show(layout.pool)}, less what's busy"
            f" ({busy:.2f}): {layout.spare(0, busy)} now"
        )
    if len(sys.argv) > 1:
        print(f"with cores={sys.argv[1]}: {layout.jobs(int(sys.argv[1]))} at a time")
