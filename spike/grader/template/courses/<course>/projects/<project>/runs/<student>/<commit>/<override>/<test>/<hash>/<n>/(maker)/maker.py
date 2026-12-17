# Run $n of test $test on the code in <override>/code/. Its inputs are fixed
# by the directories above, so once made it stays.
#
#   result/   what the test left: TEST.ok, .out, .err, .result, .time, and
#             make's TEST.stdout (if it didn't pass) and TEST.stderr, the
#             first 10K of each; and outcome
#   outcome   pass, fail, timeout or unknown, and how long it took (s)
#
# As the grader runs it: `make -k TEST.test` in a copy of the code, less
# what's named like the test, with the test's files (../files/) added; on the
# project's `cores` threads, held for it and pinned (see cpus.py); in the
# image of the project's docker_file (one of TREE/docker/), if it names one.
#
# ccache's compilers come first on the PATH, told the copy is where paths
# start, and not to tell copies apart: every test's compiles of the same code
# are one.
import hashlib
import os
import shutil
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import IO

import cpus
from common import copy, read

PROJECT = Path("../../../../../../..")
TREE = PROJECT / "../../../.."
# (the directories above's names, in the environment)
IDS = ("course", "project", "student", "commit", "override", "test", "hash", "n")
KEPT = ("ok", "out", "err", "result", "time")
CCACHE = "/usr/lib/ccache"
MAX_STD = 10 * 1024


def names():
    return ["result/", "outcome"]


def image(docker_file: str) -> str:
    """the image built from docker_file, built if need be"""
    text = (TREE / "docker" / docker_file).read_bytes()
    name = f"grader:{hashlib.md5(text).hexdigest()}"
    if not subprocess.run(["docker", "images", "-q", name], check=True, stdout=subprocess.PIPE).stdout.strip():
        with tempfile.TemporaryDirectory() as d:
            Path(d, "Dockerfile").write_bytes(text)
            subprocess.run(["docker", "build", "-t", name, "."], cwd=d, check=True)
    return name


def first(f: IO[bytes]) -> bytes:
    """the first of what's written to f: all of it's read, but not kept (a
    test can write without end)"""
    kept = f.read(MAX_STD)
    while f.read(1 << 16):
        pass
    return kept


def run(command: list[str], work: Path, env: dict[str, str]) -> tuple[bytes, bytes]:
    """its stdout and stderr, the first of each"""
    p = subprocess.Popen(command, cwd=work, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    with p, ThreadPoolExecutor(2) as pool:
        out, err = pool.map(first, (p.stdout, p.stderr))
    return out, err


def result(out: Path, work: Path) -> None:
    test = os.environ["test"]
    for f in Path("../../../code").iterdir():
        if f.name.rsplit(".", 1)[0] != test:
            copy(f, work / f.name)
    for f in Path("../files").iterdir():
        copy(f, work / f.name)
    docker_file = read(PROJECT / "docker_file").strip()
    # (a Makefile would take $test, $n, ... as its own)
    env = {k: v for k, v in os.environ.items() if k not in IDS}
    env |= {"CCACHE_BASEDIR": str(work), "CCACHE_NOHASHDIR": "1"}
    if os.path.isdir(CCACHE):
        env["PATH"] = f"{CCACHE}:{env['PATH']}"
    if docker_file:
        named = image(docker_file)
        parent = TREE / "cgroup_parent"
        cgroup = [f"--cgroup-parent={read(parent).strip()}"] if parent.exists() else []
    else:
        # (what it's built and run with)
        read(TREE / "toolchain")
    with cpus.held(int(read(PROJECT / "cores").strip() or 1)) as threads:
        pin = cpus.show(threads)
        docker = [
            "docker", "run", "--rm", "-v", f"{work}:/work", "-w", "/work", "-u", f"{os.getuid()}:{os.getgid()}",
            f"--cpuset-cpus={pin}", "-e", "CCACHE_BASEDIR=/work", "-e", "CCACHE_NOHASHDIR=1", *cgroup, "-t", named,
        ] if docker_file else []  # fmt: skip
        start = time.monotonic()
        stdout, stderr = run(["taskset", "-c", pin, *docker, "make", "-k", f"{test}.test"], work, env)
        took = time.monotonic() - start

    def said(ext: str) -> str:
        f = work / f"{test}.{ext}"
        return f.read_text(errors="replace").split("\n")[0].strip().lower() if f.is_file() else ""

    status = "timeout" if said("time") == "timeout" else said("result")
    if status not in ("pass", "fail", "timeout"):
        status = "unknown"
    out.mkdir()
    for data, ext in ((b"" if status == "pass" else stdout, "stdout"), (stderr, "stderr")):
        if data:
            (out / f"{test}.{ext}").write_bytes(data)
    for ext in KEPT:
        f = work / f"{test}.{ext}"
        if f.is_file() and not f.is_symlink():
            shutil.copyfile(f, out / f.name)
    (out / "outcome").write_text(f"{status} {took:.2f}\n")


def produce(name: str, out: str) -> None:
    match name:
        case "result":
            with tempfile.TemporaryDirectory() as tmp:
                result(Path(out), Path(tmp))
        case "outcome":
            Path(out).write_text(read("result/outcome"))
        case _:
            raise SystemExit(2)
