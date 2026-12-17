# manifest.py GRADER [runs]: all that's made above the runs (or the runs): each name, what it is,
# its x bits, its time where that's set (a checkout's), and a hash. A clone
# is its master's commit.
import hashlib
import os
import subprocess
import sys

top = sys.argv[1]
# (the settings, the server's address, what's theirs, and the runs)
skip = {
    "(maker)",
    "runs",
    "runner",
    "runner.py",
    "warm",
    "clock",
    "lib",
    ".makerfs",
    "base",
    "registry",
    "dropbox",
    ".gitignore",
    # (the scheduler's: today's has none)
    "image",
    "image_version",
    "wanted",
}


def dated(rel: str, name: str) -> bool:
    if name == "prepared_commit" or name.endswith(".t"):
        return False
    return "/checkout/" in rel or "/prepared/" in rel and rel.count("/") > 7


def walk(rel: str) -> None:
    for n in sorted(os.listdir(os.path.join(top, rel))):
        if n in skip or n.startswith("<"):
            continue
        r = os.path.join(rel, n)
        p = os.path.join(top, r)
        if os.path.islink(p):
            print(r, "link", os.readlink(p))
        elif os.path.isdir(p) and n in ("git", "override.git"):
            git = ["git", "-c", "safe.directory=*", f"--git-dir={p}", "rev-parse", "master"]
            h = subprocess.run(git, capture_output=True, text=True)
            print(r, "git", h.stdout.strip() if h.returncode == 0 else os.listdir(p))
        elif os.path.isdir(p):
            print(r, "dir")
            walk(r)
        else:
            st = os.stat(p)
            with open(p, "rb") as f:
                h = hashlib.sha256(f.read()).hexdigest()[:12]
            print(r, "file", oct(st.st_mode & 0o111), int(st.st_mtime) if dated(r, n) else "-", h)


def runs(rel: str) -> None:
    """the runs there are, less what's different each time: how long they
    took, and the threads they ran on (the tests' .err)"""
    for n in sorted(os.listdir(os.path.join(top, rel))):
        r = os.path.join(rel, n)
        p = os.path.join(top, r)
        if n.startswith(("<", "(", "runner")):
            continue
        if os.path.islink(p):
            print(r, "link", os.readlink(p))
        elif os.path.isdir(p):
            print(r, "dir")
            runs(r)
        else:
            with open(p, "rb") as f:
                made = f.read()
            if n == "outcome":
                made = made.split()[0]
            if not n.endswith(".err"):
                timed = "/code/" in r and n != "prepared_commit"
                print(r, "file", oct(os.stat(p).st_mode & 0o111), int(os.stat(p).st_mtime) if timed else "-", made[:40])


if sys.argv[2:] == ["runs"]:
    for c in ("os101", "web201"):
        for p in sorted(os.listdir(os.path.join(top, "courses", c, "projects"))):
            if not p.startswith("<"):
                runs(f"courses/{c}/projects/{p}/runs")
                for m in sorted(os.listdir(os.path.join(top, "courses", c, "projects", p, "milestones"))):
                    if not m.startswith("<"):
                        runs(f"courses/{c}/projects/{p}/milestones/{m}/runs")
else:
    walk("")
