# A directory per student with something to grade for the milestone: all it
# takes to build and test their work, so a copy can be taken anywhere. And
# commits, a line each: their CSID and the commit graded.
#
# - The commit graded is the one commit_id_MILESTONE names, at their
#   master, if it does; else the last on master, along first parents, by
#   their deadline. live's is master.
# - Only a submission counts: their master's files differ from the
#   project's.
# - On top go the override's files; then what's a test's, the student's or
#   the override's, is removed, and the milestone's tests are copied in,
#   in place of what's named like one.
# - prepared_commit says which commit it is, and when it was committed.
#
# What one student's reads is only theirs and the project's (not the
# milestone's settings, nor who's enrolled): an extension, or a student
# enrolled, makes only that student's again.
import functools
import os
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from common import code, copy, git, line, read, read_json, remove

PROJECT = Path("../../..")


@functools.cache
def base() -> str:
    """the project's files (what isn't a submission)"""
    return line(PROJECT / "git", "rev-parse", read(PROJECT / "head").strip() + "^{tree}")


def graded(csid: str) -> str | None:
    """the student's commit to grade, if any"""
    milestone = os.environ["milestone"]
    g = PROJECT / "submissions" / csid / "git"
    head = read(g.parent / "head").strip()
    if not head or line(g, "rev-parse", f"{head}^{{tree}}") == base():
        return None
    if milestone == "live":
        return head
    if git(g, "ls-tree", head, "--", f"commit_id_{milestone}"):
        named = line(g, "show", f"{head}:commit_id_{milestone}").split("\n")[0].strip()
        try:
            return line(g, "rev-parse", "-q", "--verify", f"{named}^{{commit}}")
        except subprocess.CalledProcessError:
            print(f"{csid}: commit_id_{milestone} names no commit ('{named}'): ignored")
    by = int(read(f"../deadlines/{csid}"))
    for commit in line(g, "log", "--first-parent", "--format=%H %ct", head).splitlines():
        sha, at = commit.split()
        if int(at) <= by:
            return sha
    return None


def every() -> list[tuple[str, str]]:
    """each student with something to grade, and the commit. All at once:
    finding one may mean cloning their repository"""
    csids = sorted(read_json(PROJECT / "../../enrollment.json"))
    with ThreadPoolExecutor(16) as pool:
        return [(c, commit) for c, commit in zip(csids, pool.map(graded, csids)) if commit]


def names():
    return [f"{csid}/" for csid, _ in every()] + ["commits"]


def prepare(csid: str, commit: str, out: Path) -> None:
    exts = read(PROJECT / "test_extensions").split()
    override = read(PROJECT / "override.head").strip()
    code(PROJECT / "submissions" / csid / "git", commit, PROJECT / "override.git", override, exts, out)
    tests = list(Path("../tests").iterdir())
    named = {t.name.rsplit(".", 1)[0] for t in tests}
    for f in out.iterdir():
        if f.name.rsplit(".", 1)[0] in named:
            remove(f)
    for t in tests:
        copy(t, out / t.name)


def produce(name: str, out: str) -> None:
    if name == "commits":
        Path(out).write_text("".join(f"{csid} {commit}\n" for csid, commit in every()))
    elif (PROJECT / "submissions" / name).is_dir() and (commit := graded(name)):
        prepare(name, commit, Path(out))
    else:
        raise SystemExit(2)
