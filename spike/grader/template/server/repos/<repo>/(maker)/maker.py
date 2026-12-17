# A repository on the server, $repo: one its info lists.
#
#   state  its master's commit, in the server's history; or unlisted (not
#          pushed to since there's a history, so it hasn't changed); or
#          unknown, if there's none
#   head   its master's commit, empty if it has none: the server's asked
#          only if state doesn't say
import os
from pathlib import Path

from common import git, read, turn


def instances():
    return [n for n in read("../info").splitlines() if "/" not in n]


def names():
    return ["state", "head"]


def produce(name: str, out: str) -> None:
    repo = os.environ["repo"]
    match name:
        case "state":
            history = dict(map(str.split, read("../../history").splitlines()))
            made = history.get(repo, "unlisted" if history else "unknown") + "\n"
        case "head":
            made = read("state")
            if made in ("unlisted\n", "unknown\n"):
                if made == "unknown\n":
                    read("../../../clock/git")
                with turn("ssh", 8):
                    made = git(
                        ".", "ls-remote", f"{read('../../../base').strip()}/{repo}", "refs/heads/master"
                    ).decode()
                made = made.split("\t")[0] + "\n" if made else ""
        case _:
            raise SystemExit(2)
    Path(out).write_text(made)
