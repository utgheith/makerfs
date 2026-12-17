# code/: the student's at $commit, with the override's $override on top, less
# the tests. The repositories are read unrecorded: a commit's files are the
# same whatever's pushed later, so it stays, even if the commit goes.
import os
from pathlib import Path

from common import code, read, unrecorded

PROJECT = Path("../../../..")


def names():
    return ["code/"]


def produce(name: str, out: str) -> None:
    if name != "code":
        raise SystemExit(2)
    student, commit, override = map(os.environ.__getitem__, ("student", "commit", "override"))
    exts = read(PROJECT / "test_extensions").split()
    project = unrecorded(PROJECT)
    g = project / "submissions" / student / "git"
    code(g, commit, project / "override.git", "" if override == "none" else override, exts, Path(out))
