# todo.py TREE HUB [--url URL] [--now T]: the scheduler. Makes the list of
# the runs wanted now, the most important first, puts it in the database in
# place of the one there, and exits. Run as ./schedule runs it: under
# makerfs, so all it reads in TREE is as the world is.
#
# It keeps nothing: the list is worked out from the world, the results
# there are, and the time. So it can be killed, or run twice at once (each
# with a TREE and a HUB of its own).
#
# HUB is where runners get the code: COURSE_PROJECT.git, with the commits
# that the list's runs need, each a ref, pin/COMMIT. Each job says where:
# under URL, what HUB is to the runners (by default, its path). If this
# scheduler's machine is gone, another's next list says its own.
#
# The order is today's: each course's first milestone with a run to make,
# a run more of each of its tests; then each course's next, and so on. A
# course's live projects (their last deadline is ahead) are first, then the
# rest, each the oldest first; in a live project, its milestone live first,
# in the rest, last. A live that has its project's min of runs is last of
# all.
import argparse
import itertools
import json
import os
import shutil
import subprocess
import sys
from collections.abc import Iterator
from datetime import datetime
from pathlib import Path

here = Path(__file__).resolve().parent
sys.path[:0] = [str(here), str(here / "template/lib")]
from common import alone  # noqa: E402
from db import Database, Unreachable, replace  # noqa: E402

# (more than the runners can do before the next list)
LIMIT = 10_000


class Milestone:
    """a milestone's jobs, (student, test) each, and which runs of them
    there are"""

    def __init__(self, path: Path, db: Database) -> None:
        self.name = path.name
        self.where = f"{path.parts[-5]}/{path.parts[-3]}/{path.name}"
        self.project = path.parents[1]
        self.repo = f"{path.parts[-5]}_{path.parts[-3]}"
        w = self.wanted = json.loads((path / "wanted").read_text())
        self.deadline = datetime.strptime(w["deadline"], "%Y:%m:%d:%H:%M:%S").timestamp() if w["deadline"] else None
        self.least = w["iterations"].get("min")
        self.most = w["iterations"].get("max") or 1
        # (a job's name, but for which run: all that decides what comes of it)
        self.jobs: list[tuple[str, str, str]] = []
        codes = [self.code(student) for student in w["students"]]
        with db() as c:
            c.execute("select name from results where code = any(%s)", (codes,))
            self.have = {r["name"] for r in c}
        for student in w["students"]:
            for test, t in w["tests"].items():
                self.jobs.append((f"{self.code(student)}/{test}-{t['ids']}-{w['image_version']}", student, test))

    def code(self, student: str) -> str:
        return f"{self.repo}/{student}/{self.wanted['students'][student]}-{self.wanted['override']}"

    def missing(self, have: set[str], n: int) -> list[tuple[str, str, str]]:
        """the first run of each job, of 0 to `n`-1, that there isn't"""
        out = []
        for job, student, test in self.jobs:
            run = next((r for i in range(n) if (r := f"{job}-{i}") not in have), None)
            if run:
                out.append((run, student, test))
        return out

    def entry(self, run: str, student: str, test: str, batch: int, url: str) -> dict:
        w, t = self.wanted, self.wanted["tests"][test]
        job = {
            "git": f"{url}/{self.repo}.git", "repo": self.repo, "student": student, "code": self.code(student),
            "commit": w["students"][student], "override": w["override"], "test": test, "files": t["files"],
            "test_commit": t["commit"], "exts": w["exts"],
        }  # fmt: skip
        return {
            "name": run, "place": self.where, "batch": batch, "image": w["image"], "cores": w["cores"], "job": job
        }  # fmt: skip


def below(d: Path) -> list[Path]:
    return [d / s for s in sorted(os.listdir(d)) if s[:1] not in "(<" and (d / s).is_dir()]


def order(projects: list[list[Milestone]], now: float) -> list[Milestone]:
    """a course's milestones, the first to look at first"""
    out = []
    for ms in projects:
        dated = sorted((m for m in ms if m.deadline), key=lambda m: (m.deadline, m.name))
        live = [m for m in ms if not m.deadline]
        final = dated[-1].deadline if dated else float("inf")
        ahead = now < final < float("inf")
        out.append((not ahead, final, ms[0].repo, live + dated if ahead else dated + live))
    return [m for *_, ms in sorted(out, key=lambda p: p[:3]) for m in ms]


def rounds(ms: list[Milestone]) -> Iterator[tuple[Milestone, list[tuple[str, str, str]]]]:
    """a course's runs to make, a round at a time: a milestone, and a run
    more of each of its tests"""
    # (a run that two milestones want is made once)
    have = set().union(*(m.have for m in ms))
    enough = [m for m in ms if m.name == "live" and m.least and not m.missing(have, m.least)]
    while True:
        for m in [m for m in ms if m not in enough] + enough:
            if m.name == "live" and m.least and m not in enough and not m.missing(have, m.least):
                # (now it has its min)
                enough.append(m)
                break
            if todo := m.missing(have, m.most):
                have.update(run for run, _, _ in todo)
                yield m, todo
                break
        else:
            return


def git(lock: int, g: Path, *args: str) -> str:
    command = ["git", f"--git-dir={g}", *args]
    return subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE, pass_fds=[lock]).stdout


def pin(lock: int, hub: Path, repo: str, commits: dict[str, Path]) -> None:
    """`commits` (and the clones they're in) in the hub's `repo`"""
    g = hub / f"{repo}.git"
    if not g.exists():
        new = g.with_name(f"{g.name}.new")
        shutil.rmtree(new, ignore_errors=True)
        subprocess.run(["git", "init", "-q", "--bare", "--template=", new], check=True)
        new.rename(g)
    there = {r.rsplit("/", 1)[1] for r in git(lock, g, "for-each-ref", "--format=%(refname)", "refs/pin").split()}
    new_in: dict[Path, list[str]] = {}
    for c in commits.keys() - there:
        new_in.setdefault(commits[c], []).append(f"{c}:refs/pin/{c}")
    for clone, refs in sorted(new_in.items()):
        git(lock, clone, "push", "-q", str(g.absolute()), *refs)


def unpin(lock: int, hub: Path, wanted: dict[str, set[str]]) -> None:
    for g in hub.glob("*.git"):
        for ref in git(lock, g, "for-each-ref", "--format=%(refname)", "refs/pin").split():
            if ref.rsplit("/", 1)[1] not in wanted.get(g.name.removesuffix(".git"), ()):
                git(lock, g, "update-ref", "-d", ref)


def needed(jobs: list[dict]) -> dict[str, set[str]]:
    """the commits they need, by repository"""
    out: dict[str, set[str]] = {}
    for j in jobs:
        out.setdefault(j["repo"], set()).update({j["commit"], j["test_commit"], j["override"]} - {"none"})
    return out


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("tree", type=Path)
    parser.add_argument("hub", type=Path)
    parser.add_argument("--url")
    parser.add_argument("--now", type=float)
    args = parser.parse_args()
    tree, hub = args.tree, args.hub.absolute()
    hub.mkdir(parents=True, exist_ok=True)
    db = Database("scheduler")
    # (before anything's looked at)
    with db() as c:
        at = c.execute("select extract(epoch from now())::float8 as at").fetchone()["at"]
    now = at if args.now is None else args.now
    wrong: list[str] = []
    courses: list[list[Milestone]] = []
    for course in below(tree / "courses"):
        projects = []
        for project in below(course / "projects"):
            found = []
            try:
                for m in below(project / "milestones"):
                    try:
                        found.append(Milestone(m, db))
                    except OSError as e:
                        wrong.append(f"{course.name}/{project.name}/{m.name}")
                        print(f"todo: {wrong[-1]}: {e}", file=sys.stderr)
            except OSError as e:
                wrong.append(f"{course.name}/{project.name}/")
                print(f"todo: {wrong[-1]}: {e}", file=sys.stderr)
            if found:
                projects.append(found)
        courses.append(order(projects, now))
    milestones = [m for ms in courses for m in ms]

    entries: list[dict] = []
    each = [rounds(ms) for ms in courses]
    turns = (r for step in itertools.zip_longest(*each) for r in step if r)
    for batch, (m, todo) in enumerate(turns):
        entries += [m.entry(*job, batch, args.url or str(hub)) for job in todo]
        if len(entries) >= LIMIT:
            break
    ahead = [m.deadline for m in milestones if m.deadline and m.deadline > now]
    clones = {(m.repo, c): m.project / g for m in milestones for c, g in m.wanted["commits"].items()}

    wanted = needed([e["job"] for e in entries])
    with alone(hub / "lock", hub) as lock:
        for repo, commits in wanted.items():
            pin(lock, hub, repo, {c: clones[repo, c] for c in commits})
        before = replace(db, at, min(ahead, default=None), entries, wrong)
        if before is None:
            print("todo: there's a newer list already")
            return 0
        # (a runner may still be at one of the list before's; and what
        # couldn't be read is still on it)
        for repo, commits in needed(before).items():
            wanted.setdefault(repo, set()).update(commits)
        unpin(lock, hub, wanted)
    print(f"todo: {len(entries)} runs wanted")
    return 1 if wrong else 0


try:
    sys.exit(main())
except Unreachable as e:
    print(f"todo: the database: {e}", file=sys.stderr)
    sys.exit(75)
