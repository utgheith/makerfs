# The grader, on makerfs without FUSE

To move to the grader's own repository.

## Its makers

[template](template) has the grader's makers, rewritten with plain
`open` and `subprocess`. Its runners, `runner` and `runner.py`, are copies, unchanged.
[compare.sh](compare.sh) runs them beside today's on the grader's
made-up test data:

| | today | time | rewritten | time |
|---|---|---|---|---|
| all but the runs | 140 made | 1.9 s | 140 made | 5.2 s |
| nothing changed | 0 | 0.6 s | 0 | 0.3 s |
| its tests | 30 run | 1.3 s | 30 run | 3.0 s |
| again: nothing to run | 0 | 0.06 s | 0 | 0.1 s |
| a student pushed | 28 made | 1.0 s | 28 made | 2.8 s |
| their tests | 7 run | 0.5 s | 7 run | 1.3 s |
| a student enrolled | 19 made | 0.7 s | 19 made | 1.4 s |
| an extension for one | 37 made | 0.8 s | 37 made | 1.8 s |
| a file in the override | 27 made | 1.1 s | 27 made | 3.1 s |
| a student dropped | 19 made | 0.8 s | 19 made | 2.9 s |

- **What they make is the same** at every step: contents, modes, checkout times, the
  clones' commits, and the outcome of every run.
- **Lines of code** (no comments or blank lines, nor the runners): 1,230 today, 778
  rewritten. `cpus.py`, which hands out threads, is 166 of those, nearly unchanged. (Counted
  before `wanted` was added.)
  Some of the rest is from sharing code in `lib`, and from leaving out progress
  messages and the checks of JSON's types.
- **The time is mostly git's startup.** Each git makes about 240 file calls, most of
  them looking for libraries, and goes from 2 ms to 9 ms. Compiling a small C++
  program takes the same 0.45 s either way.

## Scheduling apart from running

What's to be run is worked out by schedulers, and run by runners, which share only a
PostgreSQL database. Neither needs the other to be there, and no directory is shared.

```
uv venv && uv pip install -r requirements.txt
export PGHOST=... PGUSER=... PGPASSWORD=... PGDATABASE=...
.venv/bin/python db.py                         # makes the tables, once
./schedule TREE HUB                            # makes the list, and exits
.venv/bin/python runner.py CACHE               # runs what's on it (--idle 60: till there's none)
.venv/bin/python status.py                     # how things are
```

- **Two tables matter,** `todo` and `results` ([schema.sql](schema.sql)); `files` has
  what each run left. All the SQL is in [db.py](db.py).
- **The list is replaced, not added to.** [todo.py](todo.py) works it out from the
  world, the results there are and the time, and keeps nothing itself. In one
  transaction it adds, reorders and removes rows, and doesn't touch who's on what. `list`,
  one row, says when the world was looked at and when the next deadline is.
- **Makers stop at `wanted`,** a product of each milestone's: the students' commits, the
  tests, the image. Only schedulers talk to the git server.
- **Any number of schedulers,** each with its own TREE and HUB. They can work at once: an
  older look at the world doesn't replace a newer one.
- **Runners don't register.** A runner takes the first row whose `available_at` has passed
  and that it has the image and threads for (`for update skip locked`, so no two get the
  same). Among runs of the same importance, it prefers the code it has just prepared.
- **`available_at` is all there is to a claim.** It's set a minute ahead, and renewed during the
  run. If the runner dies, the time passes. A run that can't be made sets it
  further ahead each time, up to 10 minutes, and `status.py` says why. Only the
  database's clock counts. A test that fails is a result, not one of these.
- **A result and its row's removal are one transaction.** A slow runner can have its run made
  twice: the first result is kept. A runner that finds its row gone, or another's, stops.
- **The code comes from git.** The scheduler pins what the list needs in its HUB, a
  repository per project, each commit a ref, and each job says where to fetch from
  (`--url`, if HUB's path isn't it: `ssh://...`). If a scheduler's machine is gone, another's
  next list says its own.
- **The image is the class's,** `image` in its entry in `courses.json`. Raising
  `image_version` there has every test run again; a new image alone doesn't.
- **A test's container** has no network, no capabilities, and sees only its own directory.
  The git work and the database are outside it.

- **A commit is compiled once on each machine,** if the class's image has `ccache` on its
  `PATH`: the runner puts it in front of `gcc` and `g++`. Only runs of the same code, in the
  same image, share a cache. One that hasn't been used for a day is removed. Runs
  that start together on a new commit each compile it.

[cluster.py](cluster.py) checks it beside today's grader on the made-up data: pushes,
a deadline crossed, an enrollment, the override changed. The list comes in the order of
today's rounds. Two schedulers, six runners and the database are killed, stopped or
paused over 200 times in each go, and the results are today's.

A list of 12,000 runs takes 0.35 s to replace. With 60 takers at once and the list being
replaced all the while, 3,000 runs were each taken once, 420 a second.

Not done, or not tried:

- **More than one machine.** It's been one, the database over TCP, the hubs by their paths.
- **The database is the one thing that has to be there.** Without it everything waits. It
  needs a backup: the results are only there.
- **Passwords and rights.** Runners and schedulers are the same user, who can do anything.
- **Starting and stopping runners.** `status.py` says how many threads the work free to take
  needs, by image; nothing acts on it. Each runner has one or two connections (PostgreSQL
  allows 100, unless told otherwise).
- **The table of results** that today's runners print.
- **The caches.** A runner's prepared code and mirrors are never removed. They can be, when
  no runner's there. Old results aren't either.
- **The old `runs/` makers** are still in `template`, for `compare.sh`: about 280 lines,
  with their runners, that this would replace.

## Lessons

- **A container outlives its runner.** Killing `podman run` leaves the container running, so
  a runner removes those of this machine's runners that are gone. It didn't, at first: the
  command that lists them failed, and the test started a new runner each time one ended
  without asking why. The test now does, and checks that the container's gone.
- **makerfs can't run rootless Podman,** as its filter needs `no_new_privs`, with which
  `newuidmap` fails. So tests run in the runners, not in makers.
