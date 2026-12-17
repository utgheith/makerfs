"""Runs a milestone's tests on what it grades of a student's: the work, for
./runner, and for the milestone's runner.py, which loads this one.

Each submission is advanced by at most one run a time: of each test's runs
0 to N-1, only the first that isn't there is made, and those that are are
read. So -n 3 makes run 0 of each test, then, run again, run 1, then run
2, and then nothing; and a run removed (rmdir) is the next one made.

For a run, it makes the run's directory, below where the
test's link in latest/ points (its runs, among the project's, on the code
graded):
  mkdir -p "$(realpath -m latest/TEST)/N"
(by its real path, as the link may point at directories not made yet), and
reads latest/TEST/N/outcome, which runs the test if it hasn't run there.
Runs already made aren't run again, and every milestone grading the same
code and tests shares them.

Each is named from the directory it's in, open (dir_fd), not by its whole
path: the mount is asked about every name on a path each time, and with
nothing to run, that's nearly all there is to do. A student's latest/ is
open throughout, and a test's directory while one of its runs is read: what
the process has open is by its threads, however many tests there are.
"""

import os
from concurrent.futures import Executor
from pathlib import Path

DIR = os.O_PATH | os.O_DIRECTORY


class Result:
    """what came of a student's tests: by test and run, the outcome's first
    word, or "error (...)". `error`: why there's none"""

    def __init__(self, student: str, n: int) -> None:
        self.student, self.n = student, n
        self.tests: list[str] = []
        self.outcomes: dict[tuple[str, int], str] = {}
        self.error: str | None = None


def width(r: Result) -> int:
    """(one every student's line shares, so they stack)"""
    return max(len(r.student), 12)


def heading(r: Result) -> str:
    runs = "  ".join(f"run {i}" for i in range(r.n))
    return f"{'student':<{width(r)}}  {runs}   ({len(r.tests)} tests)"


def line(r: Result) -> str:
    """how many tests passed in each run, of those that have it (-: none
    has it yet)"""
    def passed(i: int) -> str:
        have = [t for t in r.tests if (t, i) in r.outcomes]
        return f"{sum(r.outcomes[t, i] == 'pass' for t in have)}/{len(have)}" if have else "-"
    return f"{r.student:<{width(r)}}  " + "  ".join(f"{passed(i):>5}" for i in range(r.n))


def errors(r: Result) -> list[str]:
    if r.error:
        return [f"{r.student}: {r.error}"]
    return [f"{r.student} {t} run {i}: {o}" for (t, i), o in sorted(r.outcomes.items()) if o.startswith("error")]


def runs_of(here: Path, latest: int, test: str) -> int:
    """where `test`'s link points (its runs), open: made if it isn't there"""
    try:
        return os.open(test, DIR, dir_fd=latest)
    except FileNotFoundError:
        link = os.readlink(test, dir_fd=latest)
        os.makedirs(os.path.normpath(here / "latest" / link), exist_ok=True)
        return os.open(test, DIR, dir_fd=latest)


def outcome(here: Path, latest: int, test: str, i: int) -> str:
    """what came of run `i` of `test`: its directory's made, if it isn't
    there, and the test runs, if it hasn't"""
    try:
        # (open only for this run: many students' tests at once, each
        # holding a directory, would be more than a process may have open)
        runs = runs_of(here, latest, test)
        try:
            try:
                os.mkdir(str(i), dir_fd=runs)
            except FileExistsError:
                pass
            f = os.open(f"{i}/outcome", os.O_RDONLY, dir_fd=runs)
            try:
                words = os.read(f, 4096).decode(errors="replace").split()
            finally:
                os.close(f)
        finally:
            os.close(runs)
    except OSError as e:
        return f"error ({e.strerror})"
    return words[0] if words else "error (an empty outcome)"


def made(here: Path, latest: int, test: str) -> set[int]:
    """the runs of `test` there are (their directories)"""
    runs = runs_of(here, latest, test)
    try:
        # (open to be read: what runs_of opens is only a path)
        listed = os.open(".", os.O_RDONLY | os.O_DIRECTORY, dir_fd=runs)
        try:
            return {int(name) for name in os.listdir(listed) if name.isdigit()}
        finally:
            os.close(listed)
    finally:
        os.close(runs)


def outcomes(here: Path, latest: int, test: str, n: int) -> dict[int, str]:
    """`test`'s runs 0 to `n`-1 there are, read, and the first that isn't,
    made: run `i`'s outcome, by `i`"""
    try:
        there = made(here, latest, test)
    except OSError as e:
        return {0: f"error ({e.strerror})"}
    wanted = [i for i in range(n) if i in there]
    wanted += [i for i in range(n) if i not in there][:1]
    return {i: outcome(here, latest, test, i) for i in sorted(wanted)}


def todo(here: Path, n: int) -> bool:
    """whether a run of 0 to `n`-1 of one of the tests isn't there, for
    the student whose directory is `here` (not if it can't be told: as
    then it can't be run either)"""
    try:
        latest = os.open(here / "latest", os.O_RDONLY | os.O_DIRECTORY)
    except OSError:
        return False
    try:
        return any(not set(range(n)) <= made(here, latest, t) for t in sorted(os.listdir(latest)))
    except OSError:
        return False
    finally:
        os.close(latest)


def run(here: Path, n: int, pool: Executor) -> Result:
    """advances each test by a run, of runs 0 to `n`-1 (see above), for the
    student whose directory is `here`, on `pool`: a test on each of its
    threads at once"""
    r = Result(here.name, n)
    try:
        latest = os.open(here / "latest", os.O_RDONLY | os.O_DIRECTORY)
    except OSError as e:
        r.error = str(e)
        return r
    try:
        r.tests = sorted(os.listdir(latest))
        for test, got in zip(r.tests, pool.map(lambda t: outcomes(here, latest, t, n), r.tests)):
            for i, o in got.items():
                r.outcomes[test, i] = o
    except OSError as e:
        r.error = str(e)
    finally:
        os.close(latest)
    return r
