# Runs a Python maker, (maker)/maker.py: a process per product, forked from
# this one once it has the maker loaded. So each starts in no time, from
# the same state (nothing's kept from one product to the next), and what it
# reads, its threads and all it runs too, is its product's.
#
# The maker has a function, and reads with open, runs with subprocess, as
# any program would:
#
#   def produce(name: str, out: str) -> None: writes product NAME to file
#       OUT; sys.exit(2) if there's no such name; anything else it exits
#       with, or raises, is a failure
#
# and may have two more:
#
#   def names() -> Iterable[str]: what there is to make in this directory
#   def instances() -> Iterable[str]: of a template's maker, <NAME>'s, the
#       instances there are of it, in the directory it's in (where this is
#       run). In an instance, $NAME is its name
#
# Run by makerfs, in the maker's parent directory. A line on stdin, "TX WHAT
# DIR NAME OUT VAR=VALUE..." (tabs between), is a job: WHAT is make, names
# or instances. "TX CODE" on stdout says it's done ("-1 0": the maker's loaded). A child, before
# the maker's code runs, makes itself a process group and asks for
# MAKERFS_JOB/TX: makerfs takes what the group reads, from then on, as TX's.
import ctypes
import errno
import importlib.util
import os
import select
import signal
import sys
import traceback
from collections.abc import Iterable
from typing import NoReturn

# (Ubuntu's Python has apport's hook, which looks up sys.argv[0], "-c", here:
# a product of this maker, then, which can't be had while it loads)
sys.excepthook = traceback.print_exception
marks = os.environ.pop("MAKERFS_JOB")
prctl, PR_SET_CHILD_SUBREAPER = ctypes.CDLL(None).prctl, 36
# (stdin and stdout are ours: the maker's are /dev/null and stderr)
jobs, done = os.dup(0), os.dup(1)
null = os.open("/dev/null", os.O_RDONLY)
os.dup2(null, 0)
os.close(null)
os.dup2(2, 1)

here = os.path.abspath("(maker)")
# (what makers share is in TREE/lib: read as anything in the tree is)
sys.path[:0] = [here, os.path.abspath(f"{marks}/../../lib")]
spec = importlib.util.spec_from_file_location("maker", f"{here}/maker.py")
assert spec and spec.loader
maker = importlib.util.module_from_spec(spec)
sys.modules["maker"] = maker
spec.loader.exec_module(maker)
os.write(done, b"-1 0\n")


def nothing(name: str, out: str) -> None:
    sys.exit(2)


def child(tx: str, what: str, where: str, name: str, out: str, *env: str) -> NoReturn:
    code = 1
    try:
        os.close(jobs)
        os.close(done)
        os.setpgid(0, 0)
        # (what it runs stays below it, whatever group it's in)
        prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0)
        os.access(f"{marks}/{tx}", os.F_OK)
        os.environ.update((k, v) for k, _, v in (e.partition("=") for e in env))
        os.chdir(where)
        if what == "make":
            # (one without it makes nothing)
            getattr(maker, "produce", nothing)(name, out)
        else:
            # (a maker without the function doesn't say: none)
            listed: Iterable[str] = getattr(maker, what, tuple)()
            with open(out, "w") as o:
                o.writelines(f"{n}\n" for n in listed)
        code = 0
    except SystemExit as e:
        if e.code is None or isinstance(e.code, int):
            code = e.code or 0
        else:
            print(e.code, file=sys.stderr)
    except BaseException as e:
        # (something it read failed: that's been said, where it did)
        if isinstance(e, OSError) and e.errno == errno.EIO:
            print(f"{where}: {name or what}: {e.filename} failed", file=sys.stderr)
        else:
            traceback.print_exc()
    finally:
        try:
            sys.stdout.flush()
            sys.stderr.flush()
        finally:
            os._exit(code & 0xFF)


# (no threads here, and no signal handlers: a fork would copy them. A
# child's pidfd is readable once it has exited)
poll = select.poll()
poll.register(jobs, select.POLLIN)
running: dict[int, tuple[int, str]] = {}
asked = b""
more = True
while more or running:
    for fd, _ in poll.poll():
        if fd == jobs:
            got = os.read(jobs, 65536)
            if not got:
                more = False
                poll.unregister(jobs)
            *lines, asked = (asked + got).split(b"\n")
            for line in lines:
                tx, *job = os.fsdecode(line).split("\t")
                sys.stdout.flush()
                sys.stderr.flush()
                pid = os.fork()
                if pid == 0:
                    child(tx, *job)
                pidfd = os.pidfd_open(pid)
                running[pidfd] = (pid, tx)
                poll.register(pidfd, select.POLLIN)
        else:
            pid, tx = running.pop(fd)
            poll.unregister(fd)
            os.close(fd)
            # (what it left running, while its group can't be another's: it
            # isn't waited for yet)
            try:
                os.killpg(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            _, status = os.waitpid(pid, 0)
            os.write(done, f"{tx} {os.waitstatus_to_exitcode(status)}\n".encode())
