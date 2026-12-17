# A student's repository for the project: $student is anyone enrolled.
#
#   head   its master's commit (empty if there's none)
#   git/   a bare clone with it (empty if there's none)
import os
from pathlib import Path

from common import clone, read, read_json

TOP = "../../../../../.."


def instances():
    return read_json("../../../enrollment.json")


def names():
    return ["head", "git/"]


def produce(name: str, out: str) -> None:
    repo = "{course}_{project}_{student}".format_map(os.environ)
    match name:
        case "head":
            # (not asked for if the server hasn't it: that would make it)
            head = Path(TOP, "server/repos", repo, "head")
            Path(out).write_text(head.read_text() if head.exists() else "")
        case "git":
            clone(f"{read(f'{TOP}/base').strip()}/{repo}", out, read("head").strip())
        case _:
            raise SystemExit(2)
