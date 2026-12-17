# A file per student enrolled in the course, their ssh key: each its own
# product, so one's new key leaves the others' as they are.
from pathlib import Path

from common import read_json


def names():
    return read_json("../enrollment.json")


def produce(csid: str, out: str) -> None:
    key = read_json("../enrollment.json").get(csid)
    if key is None:
        raise SystemExit(2)
    Path(out).write_text(key + "\n")
