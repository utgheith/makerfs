# remotes.py DATA INTO: the made-up git server, from the grader's
# test/remotes/(maker)/data: a bare repository per directory of it, a commit
# for each @DATE in that, if there are any; and info and history, which the
# real one's asked for.
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

data, into = map(Path, sys.argv[1:])
who = {f"GIT_{w}_{k}": v for w in ("AUTHOR", "COMMITTER") for k, v in (("NAME", "r"), ("EMAIL", "r@example.invalid"))}


def git(*args: str | Path, **env: str) -> str:
    env = {**os.environ, **who, **env}
    return subprocess.run(["git", *args], check=True, text=True, stdout=subprocess.PIPE, env=env).stdout.strip()


into.mkdir(exist_ok=True)
history = {}
for src in sorted(data.iterdir()):
    repo = into / src.name
    shutil.rmtree(repo, ignore_errors=True)
    git("-c", "init.defaultBranch=master", "init", "-q", "--bare", "--template=", repo)
    for d in sorted(src.glob("@*")) or [src]:
        at = d.name[1:] if d != src else "2026-01-01T00:00:00Z"
        with tempfile.TemporaryDirectory() as tmp:
            env = {"GIT_INDEX_FILE": f"{tmp}/i", "GIT_AUTHOR_DATE": at, "GIT_COMMITTER_DATE": at}
            where = (f"--git-dir={repo}", f"--work-tree={d.absolute()}")
            git(*where, "add", "-A", **env)
            git(*where, "commit", "-q", "-m", at, **env)
    history[src.name] = git(f"--git-dir={repo}", "rev-parse", "master")
unlisted = data.parent / "unlisted"
skip = unlisted.read_text().split() if unlisted.exists() else []
(into / "info").write_text("hello you\n\n R W C\t[a-z]*[0-9].*\n" + "".join(f" R W  \t{r}\n" for r in history))
(into / "history").write_text("".join(f"{r} {h}\n" for r, h in history.items() if r not in skip))
