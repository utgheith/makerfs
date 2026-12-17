# A project, $project: one that's active in the course's config.json. From
# its repository, COURSE_PROJECT, and its override repository (the staff's
# tests and Makefiles), COURSE_PROJECT__override.
#
#   head, git/       the repository's commit, and a bare clone with it
#   checkout/        its files then
#   override.head, override.git/  the override's (empty if there's none)
#   config.json      its entry in the course's
#   test_extensions, docker_file, cores  settings in that, each its own
#                    product: what reads only one isn't made again when
#                    another changes
#   aliases.json     {csid: alias}, the names students' tests go by: the old
#                    grader's, in COURSE_PROJECT__aliases, if any; then
#                    everyone else with a submission, numbered on from those
import json
import os
import tempfile
from pathlib import Path

from common import as_json, checkout, clone, git, read, read_json

TOP = "../../../.."


def instances():
    return [p for p, c in read_json("../config.json")["projects"].items() if c.get("active")]


def names():
    return ["head", "git/", "checkout/", "override.head", "override.git/", "config.json", "test_extensions",
            "docker_file", "cores", "aliases.json"]  # fmt: skip


def head(repo: str) -> str:
    """`repo`'s commit: empty if the server hasn't it"""
    f = Path(TOP, "server/repos", repo, "head")
    return f.read_text() if f.exists() else ""


def published(repo: str) -> dict[str, int]:
    """the old grader's aliases, a list of [csid, alias] pairs"""
    at = head(repo).strip()
    if not at:
        return {}
    with tempfile.TemporaryDirectory() as tmp:
        clone(f"{read(f'{TOP}/base').strip()}/{repo}", f"{tmp}/git", at)
        if not git(f"{tmp}/git", "ls-tree", at, "--", "aliases.json"):
            return {}
        pairs = json.loads(git(f"{tmp}/git", "show", f"{at}:aliases.json"))
    # (read as no aliases, the chosen tests would be other students')
    if not all([type(x) for x in pair] == [str, int] for pair in pairs):
        raise SystemExit(f"{repo}: not a list of [csid, alias] pairs")
    aliases = dict(pairs)
    if not len(pairs) == len(aliases) == len(set(aliases.values())):
        raise SystemExit(f"{repo}: a student, or an alias, twice")
    return aliases


def aliases(repo: str) -> dict[str, int]:
    found = published(f"{repo}__aliases")
    n = max(found.values(), default=0)
    for line in sorted(read("milestones/live/prepared/commits").splitlines()):
        csid = line.split()[0]
        if csid not in found:
            n += 1
            found[csid] = n
    return found


def produce(name: str, to: str) -> None:
    out = Path(to)
    repo = "{course}_{project}".format_map(os.environ)
    match name:
        case "head":
            if not (at := head(repo)):
                raise SystemExit(f"{repo} has no master")
            out.write_text(at)
        case "override.head":
            out.write_text(head(f"{repo}__override"))
        case "git":
            clone(f"{read(f'{TOP}/base').strip()}/{repo}", out, read("head").strip())
        case "override.git":
            clone(f"{read(f'{TOP}/base').strip()}/{repo}__override", out, read("override.head").strip())
        case "checkout":
            checkout("git", read("head").strip(), out)
        case "config.json":
            out.write_text(as_json(read_json("../../config.json")["projects"][os.environ["project"]]))
        case "test_extensions":
            out.write_text("".join(f"{e}\n" for e in read_json("config.json").get(name) or []))
        case "docker_file" | "cores":
            value = read_json("config.json").get(name)
            out.write_text(f"{value}\n" if value else "")
        case "aliases.json":
            out.write_text(as_json(aliases(repo)))
        case _:
            raise SystemExit(2)
