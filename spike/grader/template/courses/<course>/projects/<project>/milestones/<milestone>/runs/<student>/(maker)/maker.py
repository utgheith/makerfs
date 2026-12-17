# What the milestone grades of a student's: anyone in prepared/commits.
#
#   latest/  a link per test to its runs among the project's, on the code
#            graded now, at the test's files' version: its run N is
#            latest/TEST/N/, made with mkdir -p by its real path (it may
#            point at what isn't made yet)
import os
from pathlib import Path

from common import read


def commits(milestone: str) -> dict[str, str]:
    return dict(map(str.split, read(f"{milestone}/prepared/commits").splitlines()))


def instances():
    return commits("..")


def names():
    return ["latest/"]


def produce(name: str, out: str) -> None:
    if name != "latest":
        raise SystemExit(2)
    student = os.environ["student"]
    commit = commits("../..")[student]
    override = read("../../../../override.head").strip() or "none"
    Path(out).mkdir()
    for line in read("../../test_ids").splitlines():
        test, hash = line.split()
        Path(out, test).symlink_to(f"../../../../../runs/{student}/{commit}/{override}/{test}/{hash}")
