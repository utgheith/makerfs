# What the git server has, as of the last touch of clock/git, in two calls.
# (Gitolite makes a missing repository that's read: so nothing here reads
# one that info doesn't list.)
#
#   info      the repositories, a name per line
#   history   `repo sha` per line, each repository's master; empty if the
#             server doesn't say
import re
import subprocess
from pathlib import Path

from common import read, turn

REPO_NAME = re.compile(r"^@?[0-9a-zA-Z][-0-9a-zA-Z._@/+]*$")


def names():
    return ["info", "history"]


def ask(cmd: str) -> list[list[str]]:
    """the server's answer to `cmd`: each line's fields"""
    url = read("../base").strip()
    if url.startswith("ssh://"):
        addr, _, port = url.removeprefix("ssh://").split("/", 1)[0].partition(":")
        ssh = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=20", "-o", "LogLevel=ERROR"]
        with turn("ssh", 8):
            r = subprocess.run([*ssh, "-p", port or "22", addr, cmd], check=True, stdout=subprocess.PIPE)
        text = r.stdout.decode(errors="replace")
    else:
        # (the tests' stand-in: files)
        text = read(f"{url.removeprefix('file://')}/{cmd}")
    return [f for f in map(str.split, text.splitlines()) if f]


def produce(name: str, out: str) -> None:
    read("../clock/git")
    match name:
        case "info":
            # (it lists patterns too, e.g. cs[0-9].*)
            lines = {f[-1] for f in ask("info") if f[0] != "hello" and REPO_NAME.match(f[-1])}
            if not lines:
                raise SystemExit("the server's info lists no repositories")
        case "history":
            try:
                lines = {" ".join(f) for f in ask("history") if len(f) == 2}
            except (OSError, subprocess.CalledProcessError) as e:
                print(f"the server's history failed ({e}): asking every repository")
                lines = set()
        case _:
            raise SystemExit(2)
    Path(out).write_text("".join(f"{x}\n" for x in sorted(lines)))
