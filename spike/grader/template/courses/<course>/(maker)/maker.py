# A course, $course: one that's active in courses.json.
#
#   config.json      its entry there
#   enrollment.json  its students, {csid: key}: each CSID.pub in the
#                    course's directory in the dropbox, as of the last touch
#                    of clock/dropbox. A key must be owned by its student,
#                    or by whoever runs this (who copied it in).
#   image            the image its tests run in, its tools for the semester
#   image_version    a number: raised, every test runs again
import os
import pwd
from pathlib import Path

from common import as_json, read, read_json


def instances():
    return [name for name, c in read_json("../courses.json").items() if c.get("active")]


def names():
    return ["config.json", "enrollment.json", "image", "image_version"]


def user(uid: int) -> str:
    try:
        return pwd.getpwuid(uid).pw_name
    except KeyError:
        return str(uid)


def enrollment() -> dict[str, str]:
    read("../../clock/dropbox")
    d = Path(read("../../dropbox_path").strip(), os.environ["course"])
    if not d.is_dir():
        raise SystemExit(f"no dropbox directory ({d})")
    keys = {}
    for f in d.glob("*.pub"):
        if f.is_symlink() or not f.is_file():
            continue
        owner = user(f.stat().st_uid)
        if owner not in (f.stem, user(os.geteuid())):
            raise SystemExit(f"{f}: owned by {owner}")
        keys[f.stem] = f.read_text().strip()
    return keys


def produce(name: str, out: str) -> None:
    match name:
        case "config.json":
            made = read_json("../../courses.json")[os.environ["course"]]
        case "enrollment.json":
            made = enrollment()
        case "image" | "image_version":
            made = read_json("config.json").get(name, 0 if name == "image_version" else "")
        case _:
            raise SystemExit(2)
    Path(out).write_text(as_json(made))
