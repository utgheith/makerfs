# files/: test $test's files, at $hash: the object id of TEST.EXT for each
# of the project's test_extensions (its first 12 digits, x after an
# executable's), joined by -. From the student's repository, if the test's
# named by an alias, else the override's. Read unrecorded: the ids fix them.
import os
from pathlib import Path

from common import checkout, git, line, read, read_json, unrecorded

PROJECT = Path("../../../../../..")


def names():
    return ["files/"]


def produce(name: str, to: str) -> None:
    if name != "files":
        raise SystemExit(2)
    test = os.environ["test"]
    files = list(zip(read(PROJECT / "test_extensions").split(), os.environ["hash"].split("-"), strict=True))
    project = unrecorded(PROJECT)
    whose = {f"{alias:03d}": csid for csid, alias in read_json(project / "aliases.json").items()}
    g = project / "submissions" / whose[test] / "git" if test in whose else project / "override.git"
    out = Path(to)
    out.mkdir()
    for ext, oid in files:
        f = out / f"{test}.{ext}"
        executable, oid = oid.endswith("x"), oid.removesuffix("x")
        if line(g, "cat-file", "-t", oid) == "tree":
            checkout(g, oid, f)
        else:
            f.write_bytes(git(g, "cat-file", "blob", oid))
            f.chmod(0o755 if executable else 0o644)
