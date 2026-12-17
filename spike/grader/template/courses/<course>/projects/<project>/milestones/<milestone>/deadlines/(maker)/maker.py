# A file per student, their deadline for the milestone, in seconds since the
# epoch: the milestone's, plus their extension in days. (live has none.)
# Each is its own product: an extension changes only that student's.
import os
from datetime import datetime, timedelta
from pathlib import Path

from common import read_json


def names():
    return [] if os.environ["milestone"] == "live" else read_json("../../../../../enrollment.json")


def produce(csid: str, out: str) -> None:
    # (who's enrolled isn't read, only that they are: see prepared/)
    if os.environ["milestone"] == "live" or not Path("../../../submissions", csid).is_dir():
        raise SystemExit(2)
    m = read_json("../milestone.json")
    # (days on the calendar: the same time of day, whatever the clocks do)
    due = datetime.strptime(m["deadline"], "%Y:%m:%d:%H:%M:%S") + timedelta(days=m["extensions"].get(csid, 0))
    Path(out).write_text(f"{int(due.timestamp())}\n")
