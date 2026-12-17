# A milestone, $milestone, of the project's: one in its config.json, or live,
# the work pushed after the final one, with every milestone's tests.
#
#   milestone.json   its settings (live's: just its name)
#   deadline, weight, extensions  (a line per student), each from that
#   test_names       its tests, one per line
#   tests/           their files, TEST.EXT for each of the project's
#                    test_extensions: the override's, and the students' own,
#                    each as its alias
#   test_ids         a line per test: its name, and its files' object ids
#                    (12 digits each, x after an executable's, joined by -)
#   wanted           all there is to know to run its tests on what it
#                    grades, but for which runs there are: see todo.py, which makes the list of them
import json
import os
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

from common import as_json, checkout, git, line, read, read_json

PROJECT = Path("../..")


def milestones(config: Path) -> list[dict]:
    c = read_json(config)
    ms = c.get("milestones")
    if ms is None:
        # (the format before milestones: two phases)
        ms = [{"name": f"phase{i}", "deadline": c.get(cutoff), "tests": c.get(f"phase{i}_tests"),
               "weight": c.get(f"phase{i}_weight"), "extensions": c.get("extensions", {}).get(f"phase{i}")}
              for i, cutoff in ((1, "test_cutoff"), (2, "code_cutoff"))]  # fmt: skip
    if any(m["name"] == "live" for m in ms):
        raise SystemExit("a milestone is called live")
    return [{**m, "extensions": m.get("extensions") or {}} for m in ms]


def instances():
    return [m["name"] for m in milestones(Path("../config.json"))] + ["live"]


def names():
    own = [] if os.environ["milestone"] == "live" else ["deadline", "weight", "extensions"]
    return ["milestone.json", "test_names", "tests/", "test_ids", "wanted", *own]


def text(v: object) -> str:
    """`v` as a line: a string as itself, else JSON"""
    return (v if isinstance(v, str) else json.dumps(v)) + "\n"


def lookup(g: Path, commit: str, path: str, hops: int = 40) -> tuple[str, str, str] | None:
    """`path` at `commit`, links in the tree followed: its mode, its path,
    its object id; None if it's not there"""
    found = line(g, "ls-tree", commit, "--", path).split()
    if not found or hops == 0:
        return None
    mode, _, oid = found[:3]
    if mode != "120000":
        return mode, path, oid
    target = line(g, "cat-file", "blob", oid)
    to = os.path.normpath(os.path.join(os.path.dirname(path), target))
    return None if to.startswith(("/", "../")) else lookup(g, commit, to, hops - 1)


def all_tests(exts: list[str]) -> dict[str, tuple[str, Path, str]]:
    """every test, by the name it runs as: the name its files have, the
    repository they're in, the commit. A student's are as of the milestone's
    deadline (live's: the final one's), with no extension: those are for
    code. The override's win."""
    if os.environ["milestone"] == "live":
        due = milestones(PROJECT / "config.json")[-1]["deadline"]
    else:
        due = read_json("milestone.json")["deadline"]
    by = datetime.strptime(due, "%Y:%m:%d:%H:%M:%S").timestamp()
    aliases = read_json(PROJECT / "aliases.json")
    found = {}

    def student(csid: str) -> None:
        g = PROJECT / "submissions" / csid / "git"
        head = read(PROJECT / "submissions" / csid / "head").strip()
        for commit in line(g, "log", "--first-parent", "--format=%H %ct", head).splitlines():
            sha, at = commit.split()
            if int(at) <= by:
                if all(lookup(g, sha, f"{csid}.{e}") for e in exts):
                    found[f"{aliases[csid]:03d}"] = csid, g, sha
                return

    commits = read(PROJECT / "milestones/live/prepared/commits").splitlines()
    with ThreadPoolExecutor(8) as pool:
        list(pool.map(student, [c.split()[0] for c in commits]))
    if head := read(PROJECT / "override.head").strip():
        g = PROJECT / "override.git"
        files = set(line(g, "ls-tree", "--name-only", head).splitlines())
        for base in {f.rsplit(".", 1)[0] for f in files if "." in f[1:]}:
            if all(f"{base}.{e}" in files for e in exts):
                found[base] = base, g, head
    return found


def tests():
    """the milestone's: for each, the name it runs as, the repository it's
    in, the commit, and for each of its files the extension, where it is, its mode, its path there, its object id"""
    exts = read(PROJECT / "test_extensions").split()
    wanted = set(read("test_names").splitlines())
    for test, (inside, g, commit) in sorted(all_tests(exts).items()):
        # (named by either name)
        if test in wanted or inside in wanted:
            files = []
            for e in exts:
                found = lookup(g, commit, f"{inside}.{e}")
                if not found:
                    raise SystemExit(f"{inside}.{e} isn't at {commit}")
                files.append((e, g, *found))
            yield test, g, commit, files


def ids(files) -> str:
    return "-".join(oid[:12] + "x" * (mode == "100755") for _, _, mode, _, oid in files)


def wanted() -> dict:
    students = dict(map(str.split, read("prepared/commits").splitlines()))
    override = read(PROJECT / "override.head").strip()
    config = read_json(PROJECT / "config.json")
    # (where each commit is, in the project)
    commits = {commit: f"submissions/{csid}/git" for csid, commit in students.items()}
    if override:
        commits[override] = "override.git"
    found = {}
    for test, g, commit, files in tests():
        commits[commit] = str(g.relative_to(PROJECT))
        found[test] = {
            "ids": ids(files),
            "commit": commit,
            "files": [{"ext": ext, "mode": mode, "oid": oid} for ext, _, mode, _, oid in files],
        }
    return {
        "deadline": read_json("milestone.json").get("deadline"),
        "iterations": config.get("iterations") or {},
        "image": read_json(PROJECT / "../../image"),
        "image_version": read_json(PROJECT / "../../image_version"),
        "cores": int(read(PROJECT / "cores").strip() or 1),
        "exts": read(PROJECT / "test_extensions").split(),
        "override": override or "none",
        "students": students,
        "tests": found,
        "commits": commits,
    }


def produce(name: str, to: str) -> None:
    out = Path(to)
    match name:
        case "milestone.json":
            every = [{"name": "live"}, *milestones(PROJECT / "config.json")]
            out.write_text(as_json(next(m for m in every if m["name"] == os.environ["milestone"])))
        case "test_names":
            live = os.environ["milestone"] == "live"
            ms = milestones(PROJECT / "config.json") if live else [read_json("milestone.json")]
            out.write_text("".join(map(text, dict.fromkeys(t for m in ms for t in m["tests"] or []))))
        case "tests":
            out.mkdir()
            for test, _, _, files in tests():
                for ext, g, mode, _, oid in files:
                    f = out / f"{test}.{ext}"
                    if mode == "040000":
                        checkout(g, oid, f)
                    else:
                        f.write_bytes(git(g, "cat-file", "blob", oid))
                        f.chmod(0o755 if mode == "100755" else 0o644)
        case "test_ids":
            out.write_text("".join(
                f"{test} {ids(files)}\n" for test, _, _, files in tests()))  # fmt: skip
        case "wanted":
            out.write_text(as_json(wanted()))
        case "deadline" | "weight":
            out.write_text(text(read_json("milestone.json")[name]))
        case "extensions":
            out.write_text("".join(f"{k} {text(v)}" for k, v in read_json("milestone.json")[name].items()))
        case _:
            raise SystemExit(2)
