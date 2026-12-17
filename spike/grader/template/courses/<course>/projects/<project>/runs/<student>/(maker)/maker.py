# Every run of the project's tests on a student's code, kept until someone
# removes it: anyone enrolled. Each level below is named by what it is, so a
# run's inputs are fixed, and it's never out of date:
#
#   <commit>/<override>/   the code: their commit, and the override's on
#                          top (none, if there's none)
#     <test>/<hash>/       a test, at its files' object ids
#       <n>/               a run of it: 0, 1, ...
#
# Each is a directory someone (or the runner) makes, with mkdir -p.
from common import read_json


def instances():
    return read_json("../../../enrollment.json")
