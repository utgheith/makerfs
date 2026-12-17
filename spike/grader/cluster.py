# cluster.py IMAGE [GRADER [SEED]]: schedulers and runners, on this machine,
# beside today's grader (GRADER, by default ~/src/grader: its makerfs built,
# in release), on the grader's made-up test data, its tests run in IMAGE (a
# class's). After each change (a push, a deadline crossed, ...) the list must
# be in today's order; then two schedulers and several runners, killed at
# random, and the database too, must come to the same results as today's
# runner, which isn't. The database is PostgreSQL, in a container of its own.
import os
import random
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from collections.abc import Callable
from datetime import datetime
from pathlib import Path

here = Path(__file__).resolve().parent
grader = Path(sys.argv[2] if sys.argv[2:] else Path.home() / "src/grader").resolve()
seed = int(sys.argv[3]) if sys.argv[3:] else random.randrange(1 << 30)
rnd = random.Random(seed)
IMAGE = sys.argv[1]
RUNNERS = 6
os.environ |= {"RUNNER_LEASE": "2", "RUNNER_AGAIN": "0.5"}
POSTGRES = "docker.io/library/postgres:18"
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    os.environ |= {
        "PGHOST": "127.0.0.1", "PGPORT": str(sock.getsockname()[1]),
        "PGUSER": "postgres", "PGDATABASE": "postgres", "PGPASSWORD": os.urandom(8).hex(),
    }  # fmt: skip
sys.path.insert(0, str(here))
from db import Database, Unreachable  # noqa: E402

base = Database("cluster")
server = f"cluster-{os.getpid()}"

top = Path(tempfile.mkdtemp(prefix="cluster-"))
data, remotes, box = top / "server/data", top / "old/remotes", top / "box"
mount, cache = top / "ws/mount", top / "cache"
trees, hubs = [top / "tree0", top / "tree1"], [top / "hub0", top / "hub1"]
failed = 0

# (today's rounds of a course, as of a time: the milestones, in order)
ROUNDS = """
import sys
from pathlib import Path
from types import ModuleType
here, now = Path(sys.argv[1]), float(sys.argv[2])
m = ModuleType("r"); m.__file__ = str(here / "runner.py")
exec((here / "runner.py").read_text(), m.__dict__)
for name, results in m.run(here, None, None, now=now, until=float("inf")):
    print(here.name + "/" + name)
    for e in m.errors(results): print(e, file=sys.stderr)
"""


def check(what: str, ok: bool, why: object = "") -> None:
    global failed
    failed += not ok
    print(f"{'ok  ' if ok else 'FAIL'} {what}{'' if ok else f': {why}'}", flush=True)


def push() -> None:
    subprocess.run([sys.executable, here / "remotes.py", data, remotes], check=True)


def edit(f: Path, a: str, b: str) -> None:
    text = f.read_text()
    assert a in text, (f, a)
    f.write_text(text.replace(a, b, 1))


def setup() -> None:
    shutil.copytree(grader / "test/remotes/(maker)", top / "server")
    for c in ("os101", "web201"):
        (box / c).mkdir(parents=True)
    for s in ("alice", "bob"):
        (box / f"os101/{s}.pub").write_text(f"ssh-ed25519 AAAA{s} {s}@laptop\n")
    courses = data / "courses_config/courses.json"
    edit(courses, '"os101": {', f'"os101": {{\n    "image": "{IMAGE}",')
    # (tests that take a while, to be killed in)
    edit(data / "os101_p1__override/Makefile", "%.test:\n", "%.test:\n\t@sleep 0.3\n")
    remotes.mkdir(parents=True)
    shutil.copytree(grader / "template", top / "old/grader", symlinks=True)
    (top / "old/grader/dropbox").write_text(f"{box}\n")
    (top / "old/grader/registry").write_text("remotes/courses_config\n")
    (top / "ws").mkdir()
    (top / "ws/tree").symlink_to(top / "old")
    for t in trees:
        shutil.copytree(here / "template", t, symlinks=True)
        (t / "clock").mkdir()
        for c in ("git", "dropbox", "toolchain"):
            (t / "clock" / c).touch()
        (t / "dropbox").write_text(f"{box}\n")
        (t / "registry").write_text(f"file://{remotes}/courses_config\n")
    push()


def podman(*args: str) -> str:
    return subprocess.run(["podman", *args], check=True, capture_output=True, text=True).stdout


def rows(sql: str) -> list[dict]:
    with base() as c:
        return c.execute(sql).fetchall()


def database() -> None:
    e = os.environ
    podman("run", "-d", "--name", server, "-e", f"POSTGRES_PASSWORD={e['PGPASSWORD']}",
           "-p", f"127.0.0.1:{e['PGPORT']}:5432", POSTGRES)  # fmt: skip
    for _ in range(100):
        try:
            rows("select 1")
            break
        except Unreachable:
            time.sleep(0.2)
    # (twice: the second finds it done)
    subprocess.run([sys.executable, here / "db.py"], check=True)
    subprocess.run([sys.executable, here / "db.py"], check=True)


def schedule(i: int, now: float) -> subprocess.Popen:
    return subprocess.Popen(
        [here / "schedule", trees[i], hubs[i], "--now", str(now)],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True,
    )  # fmt: skip


def todo() -> tuple[dict, list[dict]]:
    return rows("select at, next from list")[0], rows("select * from todo order by position")


def runner() -> subprocess.Popen:
    log = open(top / "runners.log", "a")
    return subprocess.Popen([sys.executable, here / "runner.py", cache], stdout=log, stderr=log)


def files(d: Path) -> dict[str, bytes]:
    """a run's, less what's different each time: how long it took"""
    return {f.name: f.read_bytes() for f in d.iterdir() if f.name != "outcome" and not f.name.endswith(".err")}


def todays() -> dict[str, dict[str, bytes]]:
    """what today's has run, by the names the runners give them"""
    out = {}
    for o in (mount / "grader").glob("courses/*/projects/*/runs/*/*/*/*/*/*/outcome"):
        n = o.parent
        *_, course, _, project, _, student, commit, override, test, ids, i = n.parts
        if "<" not in str(n.relative_to(mount)):
            made = {**files(n / "result"), "outcome": o.read_bytes().split()[0]}
            out[f"{course}_{project}/{student}/{commit}-{override}/{test}-{ids}-0-{i}"] = made
    return out


def ours() -> dict[str, dict[str, bytes]]:
    out: dict[str, dict[str, bytes]] = {}
    for r in rows("select name, outcome, file, data from results left join files using (name)"):
        run = out.setdefault(r["name"], {"outcome": r["outcome"].encode()})
        if r["file"] and not r["file"].endswith(".err"):
            run[r["file"]] = r["data"]
    return out


class Cluster:
    """schedulers and runners, some killed every so often"""

    def __init__(self) -> None:
        self.runners: list[subprocess.Popen] = []
        self.schedulers: list[subprocess.Popen | None] = [None, None]
        self.killed = {"runners": 0, "runners stopped": 0, "runners paused": 0, "schedulers": 0, "the database": 0}
        self.back: threading.Timer | None = None

    def start(self) -> None:
        self.runners = [runner() for _ in range(RUNNERS)]

    def step(self, now: float, kill: bool) -> None:
        if kill and rnd.random() < 0.02 and not (self.back and self.back.is_alive()):
            podman("kill", server)
            self.back = threading.Timer(2, podman, ("start", server))
            self.back.start()
            self.killed["the database"] += 1
        for i, s in enumerate(self.schedulers):
            if s is None or s.poll() is not None:
                # (75: the database wasn't there)
                if s and s.returncode not in (0, -9, 75):
                    check("a scheduler", False, s.stdout.read())
                self.schedulers[i] = schedule(i, now)
            elif kill and rnd.random() < 0.15:
                os.killpg(s.pid, signal.SIGKILL)
                s.wait()
                self.killed["schedulers"] += 1
        for i, r in enumerate(self.runners):
            if r.poll() is not None:
                # (-15: told to stop before it had begun)
                if r.returncode not in (0, -9, -15):
                    check("a runner", False, r.returncode)
                self.runners[i] = runner()
            elif kill and rnd.random() < 0.04:
                how = rnd.choice(("runners", "runners stopped", "runners paused"))
                if how == "runners paused":
                    # (longer than a run's its own for: another takes it)
                    r.send_signal(signal.SIGSTOP)
                    threading.Timer(4, r.send_signal, (signal.SIGCONT,)).start()
                else:
                    r.send_signal(signal.SIGKILL if how == "runners" else signal.SIGTERM)
                self.killed[how] += 1

    def settle(self, now: float, kill: bool = True) -> bool:
        """till there's nothing to run"""
        begun = time.time()
        while time.time() < begun + 180:
            self.step(now, kill and time.time() < begun + 25)
            time.sleep(0.2)
            try:
                head, entries = todo()
            except Unreachable:
                continue
            if head["at"] > begun and not entries:
                return True
        return False

    def stop(self) -> None:
        for r in self.runners:
            r.terminate()
        for r in self.runners:
            r.wait()
        for s in self.schedulers:
            if s:
                s.wait()


def compare(what: str, now: float, cluster: Cluster, mid: bool = False) -> None:
    for t in trees:
        (t / "clock/git").touch()
    for c in ("git", "dropbox"):
        (mount / ".clock" / c).touch()
    # (the order, before any of it's run)
    s = schedule(0, now)
    said, _ = s.communicate()
    check(f"{what}: scheduled", s.returncode == 0, said)
    head, entries = todo()
    batches = {e["batch"]: e["place"] for e in entries if e["place"].startswith("os101/")}
    course = mount / "grader/courses/os101"
    old = subprocess.run(
        [sys.executable, "-P", "-c", ROUNDS, course, str(now)], capture_output=True, text=True, check=True
    )
    check("  today's runs", not old.stderr, old.stderr)
    check(
        f"  in today's order, {len(entries)} runs", list(batches.values()) == old.stdout.split(), (batches, old.stdout)
    )
    cluster.start()
    check("  all run", cluster.settle(now))
    cluster.stop()
    was, is_ = todays(), ours()
    check(
        f"  with today's results, all {len(was)}",
        was == is_,
        [k for k in was.keys() | is_.keys() if was.get(k) != is_.get(k)][:5],
    )


def main() -> None:
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    print(f"seed {seed}")
    setup()
    fs_env = {**os.environ, "MAKERFS_LOG": str(top / "log")}
    python = grader / ".venv/bin/python"
    with open(top / "err", "w") as err:
        fs = subprocess.Popen(
            [grader / "makerfs/target/release/makerfs", "--python", python if python.exists() else "python3", top / "ws"],
            env=fs_env, stderr=err, stdout=err,
        )  # fmt: skip
    cluster = Cluster()
    try:
        database()
        for _ in range(50):
            if mount.is_mount():
                break
            time.sleep(0.1)
        before = datetime(2026, 9, 10).timestamp()
        after = time.time()
        compare("p1's last deadline ahead", before, cluster)
        head, _ = todo()
        check("  the next deadline's said", head["next"] == datetime(2026, 9, 15, 23, 59, 59).timestamp(), head)

        d = data / "os101_p1_alice"
        shutil.copytree(d / "@2026-09-20T12:00:00Z", d / "@2026-09-21T12:00:00Z")
        (d / "@2026-09-21T12:00:00Z/code.c").write_text("alice v4\n")
        push()
        compare("p1's last deadline crossed, and alice pushed", after, cluster)

        (box / "os101/carol.pub").write_text("ssh-ed25519 AAAAcarol carol@laptop\n")
        (data / "os101_p1__override/t9.t").write_text("t9's\n")
        edit(data / "courses_config/courses.json", '"alice": 2', '"alice": 2, "bob": 3')
        push()
        compare("carol enrolled, an extension for bob, the override changed", after, cluster)

        # (a push while what was there before it is being run)
        edit(data / "os101_p1__override/Makefile", "sleep 0.3", "sleep 0.4")
        push()
        for t in trees:
            (t / "clock/git").touch()
        cluster.start()
        old = ours().keys()
        mine = subprocess.run(
            ["git", f"--git-dir={remotes}/os101_p1_alice", "rev-parse", "master"], capture_output=True, text=True
        ).stdout.strip()
        while not [k for k in ours().keys() - old if k.startswith(f"os101_p1/alice/{mine}-")]:
            cluster.step(after, False)
            time.sleep(0.1)
        shutil.copytree(d / "@2026-09-21T12:00:00Z", d / "@2026-09-22T12:00:00Z")
        (d / "@2026-09-22T12:00:00Z/code.c").write_text("alice v5\n")
        push()
        check("alice pushed while runs were made: all run", cluster.settle(after))
        cluster.stop()
        (mount / ".clock/git").touch()
        subprocess.run(
            [sys.executable, "-P", "-c", ROUNDS, mount / "grader/courses/os101", str(after)],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        was, is_ = todays(), ours()
        check("  nothing that's wanted is missing", was.keys() <= is_.keys(), was.keys() - is_.keys())
        check("  with today's results", all(was[k] == is_[k] for k in was))
        print(f"     ({len(is_) - len(was)} more: of what was wanted before her push)")
        for i in (0, 1, 0, 1):
            schedule(i, after).wait()
        pins = [
            subprocess.run(
                ["git", f"--git-dir={h}/os101_p1.git", "for-each-ref"], capture_output=True, text=True, check=True
            ).stdout
            for h in hubs
        ]
        check("no commit's kept that nothing wants", not any(pins), pins)
        print(f"     (killed: {cluster.killed})")

        # (runs that can't be made for now: their commits aren't there)
        edit(data / "os101_p1__override/Makefile", "sleep 0.4", "sleep 1.5")
        push()
        # (a lock of git's, left by a scheduler that was killed)
        hub = hubs[0] / "os101_p1.git"
        new = subprocess.run(
            ["git", f"--git-dir={remotes}/os101_p1__override", "rev-parse", "master"], capture_output=True, text=True
        ).stdout.strip()
        (hub / "refs/pin").mkdir(parents=True, exist_ok=True)
        (hub / f"refs/pin/{new}.lock").touch()
        (hub / "packed-refs.lock").touch()
        s = schedule(0, after)
        said, _ = s.communicate()
        check("a lock left by a scheduler that was killed isn't in the way", s.returncode == 0, said)
        hubs[0].rename(top / "away")
        cluster.runners = [runner()]
        time.sleep(6)
        status = subprocess.run([sys.executable, here / "status.py"], capture_output=True, text=True, check=True).stdout
        check(
            "what can't be run is said, and isn't tried for ever", "tried " in status and "repository" in status, status
        )
        s = schedule(1, after)
        said, _ = s.communicate()

        def within(secs: float, what: Callable[[], object]) -> bool:
            for _ in range(int(secs * 10)):
                if what():
                    return True
                time.sleep(0.1)
            return False

        # (what a runner that was killed leaves: a container, and its file)
        podman("run", "-d", "--rm", "--name", f"{server}-left", "--label", f"runner={server}", IMAGE, "sleep", "300")
        (cache / "runners" / server).touch()
        cluster.start()
        gone = within(20, lambda: not podman("ps", "-q", "--filter", f"name={server}-left"))
        check("a container whose runner was killed is removed", gone)
        # (a run that's no longer wanted, while it's being made)
        containers = lambda: podman("ps", "--format", "{{.Names}}").split()  # noqa: E731
        stopped = False
        for _ in range(100):
            busy = {
                f"run-{r['worker']}": r["name"] for r in rows("select name, worker from todo where worker is not null")
            }
            if on := [c for c in containers() if c in busy]:
                rows(f"delete from todo where name = '{busy[on[0]]}' returning name")
                stopped = within(5, lambda: f"{busy[on[0]]}: stopped: " in (top / "runners.log").read_text())
                break
        check("a run that's no longer wanted is stopped", stopped)
        schedule(1, after).wait()
        check("all run, once another scheduler has made its list", within(120, lambda: not todo()[1]), said)
        cluster.stop()
        check("  with a result for each", todays().keys() <= ours().keys())
        bad = (top / "runners.log").read_text().count("couldn't be run")
        tries = (top / "runners.log").read_text().count("there was a result already")
        stopped = (top / "runners.log").read_text().count("stopped: another's")
        print(
            f"     ({len(ours())} runs; {stopped} stopped, as they were another's by then; {bad} tries failed; {tries} run twice)"
        )
    finally:
        for r in cluster.runners:
            if r.poll() is None:
                r.kill()
        if cluster.back:
            cluster.back.join()
        base.close()
        subprocess.run(["podman", "rm", "-f", "-v", "-t", "0", server], stdout=subprocess.DEVNULL)
        subprocess.run(["fusermount3", "-u", "-q", mount])
        fs.wait()
        for name in subprocess.run(
            ["podman", "ps", "-a", "--filter", "label=runner", "--format", '{{.ID}} {{.Label "runner"}}'],
            capture_output=True, text=True,
        ).stdout.splitlines():  # fmt: skip
            container, whose = name.split()
            if (cache / "runners" / whose).exists():
                subprocess.run(["podman", "rm", "-f", "-t", "0", container], stdout=subprocess.DEVNULL)
        if failed:
            print(f"(kept: {top})")
        else:
            shutil.rmtree(top)
    sys.exit(bool(failed))


main()
