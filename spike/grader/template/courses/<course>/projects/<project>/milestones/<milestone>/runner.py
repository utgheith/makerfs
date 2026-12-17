"""Runs a milestone's tests for every student with something to grade: the
work, for ./runner, and for the project's runner.py, which loads this one.
Each student's is done by runs/<student>/runner.py, which this one loads,
several at once.
"""

import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import ModuleType
from typing import Any


def load(path: Path) -> ModuleType:
    """the module at `path` (in the mount: a level's is its template's file)"""
    m = ModuleType(str(path))
    m.__file__ = str(path)
    exec(compile(path.read_text(), str(path), "exec"), m.__dict__)
    return m


student = load(Path(__file__).parent / "runs" / "<student>" / "runner.py")


def run(here: Path, n: int) -> list[Any]:
    """runs each test `n` times, for each student: their results (see the
    student's runner.py)"""
    names = sorted(s for s in os.listdir(here / "runs") if s[:1] not in "(<")
    # (several students at once, and several reads: the tests share the
    # hardware threads, each held by the test that runs on it, so this only
    # keeps them busy. A student's thread waits only on reads, never the
    # other way, so neither pool waits on itself.)
    threads = max(1, len(os.sched_getaffinity(0)))
    with ThreadPoolExecutor(threads) as students, ThreadPoolExecutor(4 * threads) as reads:
        return list(students.map(lambda s: student.run(here / "runs" / s, n, reads), names))


def todo(here: Path, n: int) -> bool:
    """whether there's a run to make, of 0 to `n`-1, for a student: they're
    looked at several at once, and no more once one has"""
    names = sorted(s for s in os.listdir(here / "runs") if s[:1] not in "(<")
    threads = max(1, len(os.sched_getaffinity(0)))
    pool = ThreadPoolExecutor(threads)
    try:
        return any(pool.map(lambda s: student.todo(here / "runs" / s, n), names))
    finally:
        pool.shutdown(cancel_futures=True)


def report(results: list[Any]) -> list[str]:
    """a table: a line per student"""
    done = [r for r in results if not r.error]
    if not done:
        return ["no students"] if not results else []
    return [student.heading(done[0])] + [student.line(r) for r in done]


def errors(results: list[Any]) -> list[str]:
    return [e for r in results for e in student.errors(r)]
