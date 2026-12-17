"""Runs the tests of every milestone below a project: the work, for ./runner,
and the course's runner.py. Each milestone's is done by
milestones/<milestone>/runner.py, which this one loads, in turn.
"""

import os
from collections.abc import Iterator
from pathlib import Path
from types import ModuleType
from typing import Any


def load(path: Path) -> ModuleType:
    """the module at `path` (in the mount: a level's is its template's file)"""
    m = ModuleType(str(path))
    m.__file__ = str(path)
    exec(compile(path.read_text(), str(path), "exec"), m.__dict__)
    return m


milestone = load(Path(__file__).parent / "milestones" / "<milestone>" / "runner.py")


def run(here: Path, n: int) -> Iterator[tuple[str, list[Any]]]:
    """runs each test `n` times, in each milestone below: its name, from
    `here`, and its results, as they come"""
    for name in sorted(s for s in os.listdir(here / "milestones") if s[:1] not in "(<"):
        d = here / "milestones" / name
        if (d / "runner.py").exists():
            yield name, milestone.run(d, n)


# (a milestone's: its table, and its errors)
report, errors = milestone.report, milestone.errors
