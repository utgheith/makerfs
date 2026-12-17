# What several of the makers use: git, and JSON.
import fcntl
import json
import os
import random
import shutil
import subprocess
import tempfile
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

# (git never prompts, and gives up on a server that doesn't answer)
os.environ["GIT_SSH_COMMAND"] = "ssh -o BatchMode=yes -o ConnectTimeout=20 -o LogLevel=ERROR"
os.environ["GIT_TERMINAL_PROMPT"] = "0"


def read(path: str | Path) -> str:
    return Path(path).read_text()


def read_json(path: str | Path):
    return json.loads(read(path))


def as_json(value: object) -> str:
    """`value` as JSON, its keys sorted: the same value, the same bytes"""
    return json.dumps(value, indent=2, sort_keys=True, ensure_ascii=False) + "\n"


@contextmanager
def turn(what: str, n: int) -> Iterator[None]:
    """one of `n` turns at `what`, among every maker's processes"""
    with open(f"{tempfile.gettempdir()}/grader-{os.getuid()}-{what}.{random.randrange(n)}", "w") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        yield


def git(g: str | Path, *args: str | Path, **env: str) -> bytes:
    """git's output, in repository `g`"""
    return subprocess.run(
        ["git", f"--git-dir={g}", *args], check=True, stdout=subprocess.PIPE, env={**os.environ, **env}
    ).stdout


def line(g: str | Path, *args: str) -> str:
    return git(g, *args).decode().strip()


def clone(url: str, into: str | Path, head: str) -> None:
    """a bare clone of `url`, with commit `head` (an empty directory if
    there's none)"""
    if not head:
        return Path(into).mkdir()
    # (sshd refuses some past 10 connections starting at once)
    with turn("ssh", 8):
        subprocess.run(["git", "clone", "-q", "--bare", "--single-branch", "--branch", "master", url, into], check=True)
    git(into, "cat-file", "-e", f"{head}^{{commit}}")


def checkout(g: str | Path, rev: str, into: Path) -> None:
    """`rev`'s files written into `into`, over what's there, as git checks
    them out (nothing's written through a link); dated, if it's a commit,
    when it was committed"""
    into.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        git(g, "read-tree", rev, GIT_INDEX_FILE=f"{tmp}/index")
        git(g, f"--work-tree={into.absolute()}", "checkout-index", "-a", "-f", GIT_INDEX_FILE=f"{tmp}/index")
    if line(g, "cat-file", "-t", rev) != "commit":
        return
    when = int(line(g, "show", "-s", "--format=%ct", rev))
    for entry in git(g, "ls-tree", "-r", "-z", rev).split(b"\0")[:-1]:
        what, name = entry.split(b"\t", 1)
        mode, kind, _ = what.split()
        # (not links; nor a submodule, which isn't there)
        if kind == b"blob" and mode != b"120000":
            os.utime(into / os.fsdecode(name), (when, when))


@contextmanager
def alone(lock: Path, *repos: Path) -> Iterator[int]:
    """`lock` held, by whoever writes to `repos`: so the locks git has in
    them are those of one that was killed, and are removed. What's yielded
    is to be passed to each git run in it (pass_fds): if this process is
    killed, the lock's held till its git ends too"""
    with open(lock, "w") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        for g in repos:
            for left in g.glob("**/*.lock"):
                left.unlink(missing_ok=True)
        yield f.fileno()


def remove(f: Path) -> None:
    if f.is_dir() and not f.is_symlink():
        shutil.rmtree(f)
    else:
        f.unlink()


def copy(f: Path, to: Path) -> None:
    if f.is_dir() and not f.is_symlink():
        shutil.copytree(f, to, symlinks=True)
    else:
        shutil.copy2(f, to, follow_symlinks=False)


def code(g: Path, commit: str, override_git: Path, override: str, exts: list[str], out: Path) -> None:
    """a student's code at `commit` (in `g`) as it's graded: the override's
    files on top (at commit `override`, if any), less what's a test's, theirs or the
    override's; and prepared_commit, which commit it is, and when it was
    committed"""
    checkout(g, commit, out)
    if override:
        checkout(override_git, override, out)
    for f in out.iterdir():
        if "." in f.name and f.name.rsplit(".", 1)[1] in exts:
            remove(f)
    when = line(g, "log", "-1", "--format=%cI", commit)
    # (as the grader writes it: an offset, never Z)
    (out / "prepared_commit").write_text(f"{commit}\n{when.replace('Z', '+00:00')}\n")


def unrecorded(path: Path) -> Path:
    """`path`, read without its being recorded: for what can't change what's
    made, whatever becomes of it"""
    # (this is TREE/lib)
    tree = Path(__file__).parents[1]
    return tree / ".makerfs/unrecorded" / path.absolute().resolve().relative_to(tree)
