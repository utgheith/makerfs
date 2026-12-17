# runner.py CACHE [--idle SECS]: runs what's on the list, in the database
# (see db.py, and todo.py), a run at a time, for ever; with --idle, till
# there's been nothing to run for SECS. Start as many as there's work for,
# on any machine with the classes' images; stop any at any time (TERM: what
# it was running is free for another at once; killed: once it's not been
# renewed for a while).
#
# It takes the first run on the list that no one's on, and that this machine
# has the image and the threads for; of those that matter the same, one of
# the code it has just prepared, if there's one. While it's at it, it renews
# it; if it finds it isn't its own any more, it stops. If the database can't
# be reached, it waits, with its result if it has one.
#
#   CACHE/git/            this machine's mirrors: what's needed of the hubs
#   CACHE/code/           code prepared: COMMIT-OVERRIDE
#   CACHE/ccache/         what's been compiled: COMMIT-OVERRIDE-IMAGE, each
#                         gone once it hasn't been used for a day
#
# A test runs as `make -k TEST.test`, in a container of its class's image
# that sees its own directory and nothing else, no network either. But for
# one: every test compiles the code, so if the image has ccache, it's what
# runs as gcc, g++, cc and c++, with a cache that only runs of the same code
# share: a test can write what it likes there, as it can its own result, and
# no other student's would see it.
import fcntl
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import IO

here = Path(__file__).resolve().parent
sys.path[:0] = [str(here), str(here / "template/lib")]
import cpus  # noqa: E402
import db  # noqa: E402
from common import alone, checkout, code, copy, git  # noqa: E402

# (a run's longest: s. Tests have their own limits, far shorter)
LONGEST = 3600
KEPT = ("ok", "out", "err", "result", "time")
MAX_STD = 10 * 1024
DAY = 24 * 3600
COMPILERS = "gcc g++ cc c++"
# (what a container runs: $1 is the test. ccache, as g++ say, runs the next
# g++ on the PATH)
MAKE = f"""
if c=$(command -v ccache); then
    d=$(mktemp -d)
    for t in {COMPILERS}; do
        if command -v $t > /dev/null; then ln -s "$c" "$d/$t"; fi
    done
    export PATH="$d:$PATH"
fi
unset c d t
exec make -k "$1.test"
"""
MAX_KEPT = 1 << 20

cache = Path(sys.argv[1]).absolute()
idle = float(sys.argv[3]) if sys.argv[2:3] == ["--idle"] else None
me = f"{os.uname().nodename}-{os.getpid()}-{os.urandom(3).hex()}"


class Stopped(Exception):
    """TERM"""


class Lost(Exception):
    """the run isn't this runner's any more"""


def podman(*args: str) -> str:
    return subprocess.run(["podman", *args], check=True, text=True, stdout=subprocess.PIPE).stdout


def remove_container(name: str) -> None:
    quiet = subprocess.DEVNULL
    subprocess.run(["podman", "rm", "-f", "-t", "0", name], stdout=quiet, stderr=quiet)


class Machine:
    """what it can run"""

    def __init__(self) -> None:
        self.threads = len(cpus.Layout().pool)
        self.looked = float("-inf")
        self.ids: dict[str, str] = {}

    def images(self) -> dict[str, str]:
        """the images here, by name"""
        if time.monotonic() - self.looked > 60:
            self.looked = time.monotonic()
            self.ids = {}
            for x in json.loads(podman("images", "--format", "json")):
                for name in x.get("Names") or []:
                    self.ids[name] = self.ids[name.removesuffix(":latest")] = x["Id"]
        return self.ids


# ---- what a run needs


def coded(job: dict) -> str:
    return f"{job['commit']}-{job['override']}"


def mirror(job: dict) -> Path:
    """this machine's mirror of its project's repositories, with the commits
    it needs"""
    g = cache / "git" / f"{job['repo']}.git"
    with alone(cache / "git" / f"{job['repo']}.held", g) as lock:
        if not (g / "HEAD").exists():
            subprocess.run(["git", "init", "-q", "--bare", "--template=", g], check=True)
        missing = []
        for c in sorted({job["commit"], job["test_commit"], job["override"]} - {"none"}):
            ref = f"refs/pin/{c}"
            if subprocess.run(
                ["git", f"--git-dir={g}", "rev-parse", "-q", "--verify", ref], stdout=subprocess.DEVNULL
            ).returncode:
                missing.append(f"{ref}:{ref}")
        if missing:
            fetch = ["git", f"--git-dir={g}", "fetch", "-q", "--no-tags", job["git"], *missing]
            r = subprocess.run(fetch, stderr=subprocess.PIPE, text=True, pass_fds=[lock])
            if r.returncode:
                raise RuntimeError(" ".join(r.stderr.split()))
    return g


def prepared(job: dict, g: Path) -> Path:
    """its student's code, less the tests: made once on this machine"""
    d = cache / "code" / coded(job)
    if not d.exists():
        new = Path(tempfile.mkdtemp(dir=cache / "tmp"))
        code(g, job["commit"], g, job["override"].replace("none", ""), job["exts"], new)
        try:
            new.rename(d)
        except OSError:
            # (another runner's was first)
            shutil.rmtree(new)
    return d


def fill(job: dict, work: Path) -> None:
    g = mirror(job)
    test = job["test"]
    for f in prepared(job, g).iterdir():
        if f.name.rsplit(".", 1)[0] != test:
            copy(f, work / f.name)
    for t in job["files"]:
        f = work / f"{test}.{t['ext']}"
        if t["mode"] == "040000":
            checkout(g, t["oid"], f)
        else:
            f.write_bytes(git(g, "cat-file", "blob", t["oid"]))
            f.chmod(0o755 if t["mode"] == "100755" else 0o644)


# ---- a run


def first(f: IO[bytes]) -> bytes:
    """the first of what's written to f (all of it's read)"""
    kept = f.read(MAX_STD)
    while f.read(1 << 16):
        pass
    return kept


def contained(job: dict, image: str, work: Path, threads: list[int]) -> tuple[bytes, bytes, int]:
    compiled = cache / "ccache" / f"{coded(job)}-{image[:12]}"
    compiled.mkdir(exist_ok=True)
    os.utime(compiled)
    command = [
        "taskset", "-c", cpus.show(threads), "podman", "run", "--rm", "--pull=never", f"--name=run-{me}",
        f"--label=runner={me}", "--network=none", "--cap-drop=all", "--security-opt=no-new-privileges",
        f"--timeout={LONGEST}", "-v", f"{work}:/work", "-w", "/work", "-v", f"{compiled}:/ccache",
        "-e", "CCACHE_DIR=/ccache", "-e", "CCACHE_MAXSIZE=1G", image, "sh", "-c", MAKE, "sh", job["test"],
    ]  # fmt: skip
    p = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    with ThreadPoolExecutor(2) as pool:
        try:
            out, err = pool.map(first, (p.stdout, p.stderr))
            return out, err, p.wait()
        except Stopped:
            # (and so what reads its output ends)
            remove_container(f"run-{me}")
            p.kill()
            raise


def left(work: Path, name: str) -> bytes | None:
    """a file the test left, the first of it (not through a link: it's the
    test's, and this isn't in the container)"""
    try:
        fd = os.open(work / name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError:
        return None
    with open(fd, "rb") as f:
        try:
            return f.read(MAX_KEPT) if os.path.isfile(f"/proc/self/fd/{fd}") else None
        except OSError:
            return None


def run(job: dict, image: str, threads: list[int], lost: threading.Event) -> tuple[str, float, dict[str, bytes]]:
    """its outcome, how long it took, and the files it left"""
    test = job["test"]
    with tempfile.TemporaryDirectory(dir=cache / "tmp", ignore_cleanup_errors=True) as tmp:
        work = Path(tmp)
        fill(job, work)
        if lost.is_set():
            raise Lost
        start = time.monotonic()
        stdout, stderr, status = contained(job, image, work, threads)
        took = time.monotonic() - start
        if lost.is_set():
            raise Lost
        # (podman's own: the container didn't run)
        if status in (125, 126, 127):
            raise RuntimeError(f"podman: {stderr.decode(errors='replace').strip()[:500]}")
        files = {ext: data for ext in KEPT if (data := left(work, f"{test}.{ext}")) is not None}

    def said(ext: str) -> str:
        return files.get(ext, b"").decode(errors="replace").split("\n")[0].strip().lower()

    outcome = "timeout" if said("time") == "timeout" or took >= LONGEST else said("result")
    if outcome not in ("pass", "fail", "timeout"):
        outcome = "unknown"
    files |= {ext: d for ext, d in (("stdout", b"" if outcome == "pass" else stdout), ("stderr", stderr)) if d}
    return outcome, took, {f"{test}.{ext}": data for ext, data in files.items()}


def machine() -> str:
    for line in Path("/proc/cpuinfo").read_text().splitlines():
        if line.startswith("model name"):
            return line.split(":", 1)[1].strip()
    return "unknown"


def patiently[T](what: Callable[[], T]) -> T:
    """`what`, once the database can be reached"""
    while True:
        try:
            return what()
        except db.Unreachable as e:
            print(f"the database: {' '.join(str(e).split())}", file=sys.stderr, flush=True)
            time.sleep(1)


def attempt(base: db.Database, row: dict, image: str, threads: list[int]) -> None:
    name, job = row["name"], row["job"]
    ended, lost = threading.Event(), threading.Event()

    def renew() -> None:
        mine = db.Database("renewer")
        while not ended.wait(db.LEASE / 4):
            try:
                if not db.renew(mine, me, name):
                    lost.set()
                    remove_container(f"run-{me}")
                    break
            except db.Unreachable:
                # (its own for now, for all that's known)
                pass
        mine.close()

    renewer = threading.Thread(target=renew)
    renewer.start()
    try:
        outcome, took, files = run(job, image, threads, lost)
        ran = {"image": image, "threads": cpus.show(threads), "machine": machine(), "job": job}
        kept = patiently(lambda: db.finish(base, me, row, outcome, took, ran, files))
        print(f"{name}: {outcome} {took:.2f}s{'' if kept else ' (there was a result already)'}", flush=True)
    except Stopped:
        try:
            db.give_back(base, me, name)
        except db.Unreachable:
            # (it'll be free in a while)
            pass
        raise
    except Lost:
        print(f"{name}: stopped: another's, or no longer wanted", flush=True)
    except Exception as e:
        why = str(e)
        # (no longer wanted, its commits may be gone: no failure)
        if patiently(lambda: db.failed(base, me, name, why)):
            print(f"{name}: couldn't be run: {why}", file=sys.stderr, flush=True)
    finally:
        ended.set()
        renewer.join()


# ---- for ever


def orphans() -> None:
    """removes the containers of this machine's runners that were killed: a
    container outlives them"""
    for line in podman("ps", "--filter", "label=runner", "--format", '{{.ID}} {{.Label "runner"}}').splitlines():
        container, whose = line.split()
        try:
            with open(cache / "runners" / whose) as f:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            continue
        except FileNotFoundError:
            # (of another CACHE)
            continue
        remove_container(container)


def unused() -> None:
    """removes what was compiled, but not used for a day"""
    for d in (cache / "ccache").iterdir():
        try:
            if d.stat().st_mtime < time.time() - DAY:
                # (aside first: whoever comes for it now makes a new one)
                d = d.rename(cache / "tmp" / f"{d.name}-{me}")
                shutil.rmtree(d, ignore_errors=True)
        except FileNotFoundError:
            pass


def stop(*_: object) -> None:
    raise Stopped


def main() -> None:
    for d in ("git", "code", "ccache", "tmp", "runners"):
        (cache / d).mkdir(parents=True, exist_ok=True)
    # (held while this runner's there)
    alive = open(cache / "runners" / me, "w")
    fcntl.flock(alive, fcntl.LOCK_EX)
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    try:
        this, base, last = Machine(), db.Database("runner"), ""
        busy = time.monotonic()
        swept = float("-inf")
        while idle is None or time.monotonic() - busy < idle:
            if time.monotonic() - swept > 60:
                orphans()
                unused()
                swept = time.monotonic()
            images = this.images()
            if not (found := patiently(lambda: db.look(base, list(images), this.threads, last))):
                time.sleep(1)
                continue
            # (its threads first, waited for: then what's to be done by then)
            cores = found["cores"]
            with cpus.held(cores) as threads:
                if row := patiently(lambda: db.take(base, me, list(images), cores, last)):
                    last = row["job"]["code"]
                    attempt(base, row, images[row["image"]], threads)
            busy = time.monotonic()
    except Stopped:
        pass
    finally:
        (cache / "runners" / me).unlink(missing_ok=True)


main()
