# makerfs

[![check](https://github.com/utgheith/makerfs/actions/workflows/check.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/check.yml)
[![verify](https://github.com/utgheith/makerfs/actions/workflows/verify.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/verify.yml)
[![e2e](https://github.com/utgheith/makerfs/actions/workflows/e2e.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/e2e.yml)

Files made on demand, and made again when what they were made from changes.

`makerfs [--trace] TREE -- CMD [ARG...]` runs CMD with TREE made on demand. A supervisor
answers the file calls (open, stat, exec, access) of CMD and of everything CMD starts,
using seccomp user notification. The header of [main.rs](src/main.rs) gives the rules.

It was a FUSE file system, up to the tag `fuse-final`. [DESIGN.md](DESIGN.md) still
describes that one.

```
make                                          # needs Rust; Linux on x86_64
cp -r example /tmp/example && cd /tmp/example
~/makerfs/target/release/makerfs . -- cat count/names.txt
~/makerfs/tools/mdeps . count/names.txt       # what it was made from
```

`make e2e` runs the tests, random ones among them ([fuzz.py](tests/fuzz.py) makes random trees,
edits them, kills makerfs partway, and checks what's made), `make bench` the timings, and
`make verify` the proof.

## How it works

- **A pool of workers.** A worker is a thread that installs its own filter
  (no TSYNC) when it starts and keeps it for good. It runs one job at a time.
  Whatever a job forks and execs inherits the filter, so the job's calls
  arrive on the worker's listener. The supervisor maps each listener to its
  worker's current job, and that tells it which transaction a call belongs to.
- **A job ends with all it started.** Its first process is a child subreaper, so whatever
  it starts stays below it, in a process group or session of its own too. A call is the
  job's if the process that makes it is below the job's first. When that one exits, what's
  left becomes the supervisor's child, and is killed.
- **Calls of no job are refused** (EPERM, logged once per process).
- **The supervisor is a child subreaper too,** so it's always an ancestor of what calls, and
  can read its memory with `ptrace_scope=1`. If a path can't be read anyway, the call is
  refused.
- **Answers out of order.** A call that opens a product waits until the
  product is checked or made. Then the supervisor answers with
  `SECCOMP_USER_NOTIF_FLAG_CONTINUE` and the kernel opens the real file.
  Reads, mmap and exec of products run at native speed.
- **Products are plain files in TREE.** The read sets are in `TREE/.makerfs/deps`.
  A process started outside the supervisor sees each product as last made.
- **Reads are checked in order,** up to the first that changed. A later read may
  only have been made because of an earlier one.

## The verified core

What to make, and when, is decided by [verified_core.rs](src/verified_core.rs).

- **Its units here** are the files people write, products, instances, and loaded
  `maker.py`s. Their versions come from its clock. A file's inode, size and mtime only
  tell that it has changed.
- **A call that has to wait asks again** from the top once what it waited for is done.
- **`forget` makes a product again, whatever it read.** The supervisor calls it when a
  product's file is gone, or when a cycle exists only through what was read last time.
- **What's proved is the core's part:** a version is never used twice, and after a
  `forget` nothing is taken as fresh unchecked. That every read
  reaches the core, and that the files match what it says, is only tested.

## Python makers

A maker can be `(maker)/maker.py` instead of `(maker)/make`. It's one
function, which reads with `open` and runs programs with `subprocess`:

```python
def produce(name: str, out: str) -> None:
    Path(out).write_text(Path(f"../inputs/{name}").read_text().upper())
```

It calls `sys.exit(2)` if there's no such name. `MAKERFS_NO_FORK=1` uses `make`
instead.

It may have two more functions, described below:

```python
def names(): ...      # what there is to make here
def instances(): ...  # a template's: which instances there are
```

- **Loaded once, forked for each product.** [fork.py](src/fork.py) loads the maker,
  then forks a child for each job. Every job starts from the same state, so
  nothing one job does in memory can reach another.
- **A child is a process group.** The child makes its group, and names its job
  with `access(MAKERFS_JOB/TX)`, before any of the maker's code runs. From then
  on, what the group reads is that job's, whichever thread or program reads it.
  A program in a group of its own (GNU `timeout` makes one) is found through
  its parents.
- **Reads at load count for every job.** If any of them changes, the process is
  retired once it has no jobs left, and the maker is loaded again.
- **What makers share goes in `TREE/lib`,** which they can import from. It's in the
  tree, so a change to it is a change to what they read.
- **`(maker)/version`, if there is one, stands for the maker's code.** What's made then
  depends on that file, not on the code. Without it, a comment added to `lib`
  would run every test again.
- **Opens wait.** A product is made when it's opened, so a loop of opens makes
  one at a time. To have many made at once, open them from threads, as
  [example/total](example/total/(maker)/maker.py) does.

Forking replaced long-lived servers that did many jobs in one process. They were
about 1.5 ms a job faster, but each thread had to say which job it was doing,
and state kept from one job to the next couldn't be checked.

## Listings

- **`names()` says what a maker can make.** The directory then lists those
  names. A shell maker has an executable `(maker)/names` instead, which writes
  them to `$OUT`, a line each.
- **A product not made yet is a placeholder:** an empty file with no permissions.
  Opening it under the supervisor makes it. Outside, opening it is refused, so
  it can't be mistaken for an empty product.
- **Opening a directory is a read of its names.** What listed it is made again
  when a name comes or goes, not when a product in it is made.
- **Files people put in a maker's directory stay theirs,** and come first.

## Products that are directories

A maker can make a directory at `out`, such as a clone or a checkout. `names()`
lists it as `NAME/`.

- **It's one product.** Reading anything below it is a read of the whole
  directory. Nothing below it can be written under the supervisor.
- **Programs run in it** (`git --git-dir=submissions/ada/git log`), and it's made
  before they see it.
- **Made again the same, it's kept,** as a file is. Times aren't compared.
- **Replacing one takes two renames.** Killed between them, it's absent, and is
  made again.

## Templates

`class/<student>/` with a maker is a template. Its `instances()`, run in
`class/`, says which students there are.

- **An instance is a real directory,** `class/ada/`. Its `(maker)`, files and
  nested templates are links to the template's. Its subdirectories are its own,
  since products are made in them.
- **`$student` is the instance's name** in the maker and in what it runs. A nested
  template's maker has the outer names too.
- **Instances are made when a path first needs them,** by `cat class/ada/who` or
  `cd class/ada` as well as `ls class`.
- **Going through an instance doesn't record the others.** Adding a student makes
  again what listed `class/`, not what only read `class/ada/who`.
- **One process loads a template's maker** for all its instances.
- **An instance that's no longer listed is set aside,** in `.makerfs/aside`, with all
  that's in it, and is back if it's listed again.
- **With `(maker)/mkdir`, people make the instances.** A plain `mkdir` does it, in the
  supervisor or outside: the directory gets the template's links when something first
  goes through it. `rm -r` removes it; `rmdir` can't, as it isn't empty.

## Links

A link is followed by the supervisor, so what's read through it is recorded at its
own path, and so is where the link points. A link can be in a product: the grader's
`latest/TEST` points at the runs of TEST on the code that's graded now.

## Reads that aren't recorded

`TREE/.makerfs/unrecorded/PATH` is `TREE/PATH`, made if need be, but not recorded. It's
for what can't change the result: a run reads its commit from a clone, and must stay
when the clone changes, or loses the commit. Being a path, it works for any program,
but not from a directory changed into: that's known by its real path.

## Measured

`bench.sh` makes 100 products of `lines/` with a Python maker:

| | time |
|---|---|
| make, one at a time | 3.46 s (about 30 ms per job) |
| fork, one at a time | 0.65 s |
| make, 8 at a time | 0.56 s |
| fork, 8 at a time | 0.19 s |
| all 100 already fresh (checking only) | 0.40 s |
| 100 `cat`s without makerfs | 0.23 s |

A report over 200 students with 5 runs each (1,001 products, two levels of
templates), reading 8 at a time:

| | time |
|---|---|
| all made | 1.35 s |
| all fresh | 0.05 s |
| one student added (6 made) | 0.36 s |

Under the supervisor, Python startup alone makes about 260 intercepted calls,
each roughly 40 µs. Each call still opens `/proc/<pid>/mem` and reads the cwd
link, which could be cut.

## Lessons

- **A file should be looked at once in a run.** A maker that writes a file it has read
  was made again for ever, as each time the file had changed. The exception is a file
  that wasn't there: `mkdir -p` looks before it makes one.
- **Putting an instance aside breaks what's known about it.** Its products were taken
  for files of people's when loaded again, or made while the directory was still
  aside, and stale values were read. `fuzz.py` found both.
- **A process just started holds its parent's listeners,** until its exec. If the
  supervisor was killed right then, the child waited for ever for an answer that could
  only come through what it held itself. It now closes them before its first call.
- **A program that's killed leaves git's locks.** One left in the shared repository stopped
  every scheduler after it. Whoever holds our lock now removes git's, and git's processes
  inherit ours, so it's held until the last of them ends.
- **Names in the environment reach what's run.** `make` takes `$test` and `$n` as its
  own variables, so a test's run leaves them out of its environment.
- **A name that couldn't be made may be someone's by now.** A failed production removed
  what was at its path, which could be a directory just made there. Only a
  placeholder, or a product of ours, is removed.
- **A check of a name can be a read of everyone's.** `deadlines` looked its student
  up in the enrollment, so enrolling anyone made every deadline again. Asking if
  `submissions/ada` is a directory reads only that.
- **Caches are untracked reads.** Python writes `__pycache__` into `(maker)/`,
  which changes the tree. Moved out of the tree, it goes unrecorded, and Python
  takes a cache to be current if its source has the same size and the same
  mtime to the second. A module edited twice in a second was run as it had
  been. Python is now told to write none.
- **A wait can close a loop that isn't there.** If A once read B, and B's maker
  now reads A, checking A waits for B, which waits for A. The supervisor hung.
  Now A is made instead of checked, and it's a cycle only if A still reads B.
- **A directory's mtime is the wrong version for it.** It changes whenever a
  product is renamed into it, and shells stat `.`. A stat now records only that
  it's a directory, and an open records its names.
- **The order of reads matters.** They were kept sorted by path. When an input
  went, checking asked for a product of it before reaching the changed listing
  that says it's gone.

## Not covered

- **What CMD leaves running** once makerfs exits can open nothing more (ENOSYS).
- **Looking is making.** A stat needs the product's size, so `ls -l`, and `ls` with
  colours, make all they show. Plain `ls` doesn't.
- **A product whose name is no longer listed** is deleted.
- **A product its maker doesn't list** still shows once it's made.
- **What the FUSE one's templates had besides:** patterns (`<run:999>`), and several makers in
  a directory.
- **Progress.** What's being made, a test's description for mtop, its passes and
  failures, and a log per product. A maker only has stdout and stderr, shared.
- **Changes during a run.** What was up to date once is taken to be until the
  supervisor exits.
- **`..` after a symlink** is applied lexically.
- **Writes into the tree** other than products. One through an instance to a
  file of the template's changes the template.
- **Processes outside the supervisor,** such as an existing shell. Run
  `makerfs TREE -- bash` to enter the tree.
- **Architectures other than x86_64.** On another architecture, or for x32
  calls, the filter kills the process.
- **Nesting.** A process can have only one filter with a listener, so a maker
  can't use seccomp notification itself, and makerfs can't run under another
  supervisor (EBUSY).
