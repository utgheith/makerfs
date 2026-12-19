# makerfs: the design

A build system that looks like files. Some files are *sources*, which people
write; the others are *products*, which programs called *makers* write when
someone opens them. makerfs records what each production read, and never gives
out a product whose inputs have changed since: it makes it again first.
Dependencies are observed, not declared: what a maker reads, and the programs it
runs (git, a compiler), is recorded as it happens.

[README.md](README.md) says how to use it and how to write makers. This is how it
works, and why.

## The shape

```
makerfs TREE -- CMD
```

TREE is an ordinary directory, and products are ordinary files in it. CMD, and
everything it starts, runs with a seccomp filter that stops each call that names a
path (open, stat, exec, access, chdir, readlink: 16 of them) and asks a *supervisor*. The
supervisor makes what's asked for, if need be, and lets the call go on; the
kernel then opens the real file. So reading, mapping or running a product costs nothing
extra, only opening it does.

```
                     ┌─ a worker: CMD, and all it starts ────────┐
supervisor ◄─ calls ─┼─ a worker: one production (a shell maker) │ each with its filter
  │    │             └─ a worker: a maker.py's process ──────────┘
  │    └─ the verified core: what's fresh, what to make, what to wait for
  └─ TREE/.makerfs/deps: what each product read
```

| File | What it is |
|---|---|
| [src/main.rs](src/main.rs) | the supervisor: the filter, calls, paths, templates, running makers, the records |
| [src/verified_core.rs](src/verified_core.rs) | every decision. No I/O, and no dependencies |
| [src/fork.py](src/fork.py) | runs a `maker.py`: loads it once, forks a child per product |

It was a FUSE file system until the tag `fuse-final`. That could do more: a mount that any
process could read, live progress, history in ZFS snapshots. It also took a
store beside the tree, a protocol for makers to ask through, and a
view of the tree per transaction to tell whose read was whose. This one is about a third
of the code, for the sake of simplicity rather than speed. The ideas, the core and its proof are the same.

## Units and versions

The core knows nothing of files. It has *units*, each with a version and, for
what's made, a *read set*: which units its last production read, at which versions.

| Unit | What it is | Its version changes when |
|---|---|---|
| a source | a path as people left it | its inode, size or mtime does |
| `DIR/(listing)` | the names in a directory | a name comes or goes |
| `LINK/(link)` | where a link points | it points elsewhere |
| a product | what a maker makes at a path | it's made again, and differs |
| a list | what a maker's `names` or `instances` said | the same |
| an instance | whether DIR is one of its template's | it's listed, or no longer is |
| a loading | a `maker.py`, loaded | the maker's code, or all it read as it loaded, does |

- **Version 0 is absence.** That a name wasn't there is a read like any other: what
  looked for it is made again if it appears.
- **Every other version comes from one clock,** so two different contents never have the same one.
- **Early cutoff.** A product made again the same (contents and modes, not times) keeps its old file and its
  version, so what read it isn't made again.
- **That a path is a directory, and what's in it, are separate reads.** A
  shell stats `.` all the time. If that recorded the directory's names, or its mtime, everything
  would be out of date as soon as a product was made beside it.

## Freshness

A product is *fresh* if everything in its read set is fresh and still has the
version that was read. When one is asked for that isn't known to be fresh:

1. **What it read is checked in the order it was read.** Something stale is itself brought
   up to date first.
2. **At the first that has a new version, checking stops,** and the product is made again. What
   it read after that it may not read any more: a later read may only have been made because of an earlier one.
3. **If all are as they were, it's fresh.** Nothing is run.

The core remembers what it found fresh, against an *epoch*: the clock when a source last
changed or a product was forgotten. Nothing else can make a fresh product stale, so a
shared input is checked once, however many read it.

**A source is looked at once in a run.** CMD and all it has made see the world as it was when each
source was first read. A maker that reads a file and writes it too would otherwise be made
again for ever. The exception is a name that wasn't there, as `mkdir -p` looks before
it makes one.

## Transactions

A production runs in a transaction. If it succeeds, its output and its read set are
committed together. If it fails, its output is thrown away.

| A maker exits | What's asked for | Kept |
|---|---|---|
| 0, with the file written | is there | with its read set |
| 2 | isn't there (`ENOENT`) | as absent, with its read set |
| anything else | fails (`EIO`) | till the run ends: the next one tries again |

- **Readers share a production.** Whoever asks for a product that's being made waits for it.
- **A wait that would close a cycle fails** with `EDEADLK`. If what it waited for was only being
  *checked*, the reads are last time's and may not happen again, so it's made
  instead, and it's a cycle only if it still is one.
- **An `EDEADLK` isn't kept.** Who got it depends on the order of things, so
  whatever was made of that answer is dropped, not recorded.

### Whose call is it?

A read recorded for the wrong production is a bug nobody sees: something goes stale and isn't made again.
So this has to be exact.

- **A listener is a worker's.** Each worker thread installs a filter of its own, and
  whatever it forks and execs inherits it. A worker runs one job at a time, so a
  call that comes in on its listener is, nearly always, that job's.
- **Nearly, as a job may leave a process behind,** and the worker's next job would be credited with what it
  reads. So a job's first process, its *leader*, is made a child subreaper: an orphan below it
  becomes its child, whatever process group or session it's in. A call is
  the job's if the process that makes it is, or is below, the leader.
- **When the leader exits, what's left becomes the supervisor's child,** as the supervisor is a subreaper too. It's killed
  and waited for before the job is committed.
- **A `maker.py`'s jobs share a listener,** being forks of one process. Each child
  makes itself a process group, and says which job it is, by asking for the path `.makerfs/job/TX`, before
  any of the maker's code runs.
- **What can't be placed is refused** (`EPERM`), and said once per process. So is a
  call whose path can't be read. Letting one through would be a read that's not recorded.

### Why the answer is "go on"

`SECCOMP_USER_NOTIF_FLAG_CONTINUE` has the kernel make the call itself, reading the path again from the
caller's memory. A program that changed it in between would open something else, unrecorded.
So **this isn't a sandbox**: it's for makers that don't mean to get round it.
The grader runs students' code elsewhere, in containers.

## What a path means

The supervisor finds what each name on a path is, from TREE down:

1. anything in a `(maker)/`, or in a template as itself, is just a file;
2. what people put in a directory comes first;
3. then the instances of its template `<NAME>`;
4. then what its maker makes.

Links are followed by the supervisor, so a read through one is recorded at
the link and at what it leads to. Only then does the kernel follow it.

**A product is a file in the tree, not a view of one.** That has consequences:

- **One that isn't made yet needs something to be listed as:** a *placeholder*, empty, with no
  permissions. Under makerfs, opening it makes it. Outside, opening it is refused, so nobody takes it for an empty
  product.
- **A stat makes what it's of,** as the kernel answers it from the real file. `ls` doesn't; `ls -l` does.
- **Products are read-only to what runs under makerfs** (`EROFS`). Outside it, nothing stops a write. The
  file no longer matches what was recorded, so it's made again.

**An instance of a template is a real directory.** Its `(maker)`, files and inner templates are links to the template's;
its subdirectories are its own, as products are made in them. One that's no
longer listed is set aside in `.makerfs/aside`, with what people put in it, and put back if it's
listed again. Going through an instance records only that it *is* one, not the list: adding
a student makes again what listed the class, not what read another student's files.

## Running makers

**A shell maker** is a process per product. **A Python one** is loaded once, and
forked for each product. Starting Python makes about 260 calls that have to be answered, and takes
about 30 ms; a fork takes a few.

- Every child starts from the same state, the maker just loaded, so nothing one
  production does in memory can reach another. Long-lived processes that did many jobs were 1.5 ms a job
  faster, but each thread had to say whose job it was doing, and what they kept between jobs couldn't be checked.
- The loading is a production of a unit of its own, which every job reads. When the code changes,
  the process finishes the jobs it has and goes, and the maker is loaded again.
- If the maker has a file `(maker)/version`, its products read that and not the loading. It's the
  author's word that nothing else in the code matters to what's made, and makerfs can't check it.

**Workers** run at once as many as there are jobs. A maker that should do less at a time takes a lock.

## What's kept

`TREE/.makerfs/deps` has every unit, with its version, its *stamp* (the inode, size and
mtime the file had), and its read set. Products are in their places in the tree.

- **During a run it's a log,** appended to at each commit: the unit, and what it read that isn't in
  the file yet. Each group ends with a line `.`. One without it wasn't all written, and isn't
  read. As in a log-structured file system, the last word on a unit is the one that counts.
- **At the end of a run it's written whole,** beside the old one, and renamed over it: the log, compacted.
- **A product is written elsewhere, then renamed into place:** shadow paging, a file at a time. Its record is
  written *first*. Killed in between, the file isn't the one recorded, so it's
  made again. The other way round, a new file with an old record would pass for someone's own.
- **At the start of a run, stamps are compared.** A source with another stamp has changed. A
  product with another is made again. A file where a maker makes things, that there's
  no record of, is a person's.

So a run can be killed at any point: [fuzz.py](tests/fuzz.py) does that, over and
over. Nothing is synced to the disk, so this is about processes dying, not the power
going. For a history of the tree, put it on ZFS and take snapshots.

The last rule has a trap, as a product whose record is lost is taken for a person's, and **never made again**:

- **Don't delete `.makerfs` alone.** Delete the products with it, or start from a fresh copy of the tree.
- **Two makerfs on one tree take turns.** Each writes all the records when it ends, as it has them, so
  if they overlapped, the last to end would drop what the other made. So one holds `.makerfs/lock` for as long as it runs, and a
  second says that it's waiting, and waits. It's a `flock`, so one that's killed lets go.

## The verified core

[verified_core.rs](src/verified_core.rs) decides what's fresh, what to bring up to date first, what to
make, what to wait for, and what's a cycle. The supervisor asks it, and tells it what happened:

| Call | Meaning |
|---|---|
| `demand(u, by)` | `by` reads `u`. The answer: it's ready, it failed, wait for this transaction, bring that unit up to date first, make it, or it's a deadlock |
| `refresh(u, by)` | the same, recording nothing |
| `commit`, `fail`, `abort` | a production ended: well, badly, or with nothing to keep |
| `source_changed(u)` | a file isn't as it was |
| `forget(u)` | make it again, whatever it read: its file is gone, say |

It's written in the subset of Rust that [Verus](https://github.com/verus-lang/verus) takes: vectors indexed by ids, `while`
loops, and fuel for the one recursive function. The proof is in the file,
in `verus! {}`. rustc leaves it out, so makerfs builds without Verus.

**Proved: a version is never reused.** Every version anywhere, a unit's or one a read recorded, is 0 or one
the clock has given out, and each new one is above all before it. So whatever read the old version of a thing
that changed is stale: a change is never taken for none. And after `forget`, nothing found fresh before is taken
as fresh unchecked. Two things are assumed: the clock doesn't
reach 2⁶⁴, and the records loaded hold no version above the clock it's given, which the supervisor takes to be the highest of them.

**Not proved,** and what to aim for next:

1. What's fresh matches the current versions of all it read, transitively.
2. Checks end, as read sets have no cycles. (Nor is it proved that the search for a deadlock ends.)
3. A product that keeps its version has the same contents.
4. Every deadlock is reported.

And outside the core altogether: that every read reaches it, and that the files are as it thinks. Those
are only tested, by [run.sh](tests/run.sh) and by `fuzz.py`, which makes random trees and
edits, kills makerfs partway, and compares what it made with a calculation of its own.

## The ideas

**A path is a lazy value.** The tree is an object graph: `class/ada/grade` is `class("ada").grade`, a file
people write is a field, a product a `lazy val`, a template a class, and `instances()` the keys of a map. But the world changes,
and a `lazy val` is evaluated once. What a path means is what a pure, lazy
program would compute from the sources *now*; tracking only avoids computing again what can't have
changed. Incremental computation (Adapton, Salsa) calls that *from-scratch consistency*.

**A maker is a monadic build task,** in the terms of *Build Systems à la Carte* (Mokhov,
Mitchell and Peyton Jones, 2018): what it reads next may depend on what it has read, as in
Shake or Excel, and unlike Make. A production is suspended while what it reads is made; versions
are compared, not contents (*verifying traces*); there's early cutoff. Where Shake has makers ask through a function, makerfs traces what they do, as
tup and Rattle do, so programs that know nothing of it are tracked too.

**A key that can't change needs no tracking.** Name what's made by what it's made from (a commit, a
hash), and it's never out of date. The grader's results are kept that way, in a database, and the
tree only says which are wanted.

Where it isn't from-scratch consistent, on purpose or not:

- **A maker that gives two answers.** The first is kept.
- **The world outside TREE** isn't watched: the network, the time, `/usr`. The way round is a *clock*, a file
  that's touched when it's time to look again, which the maker that looks reads.
- **`(maker)/version`,** if it's wrong.
- **`.makerfs/unrecorded/PATH`,** if what it's used for does change the result.

## Lessons

Each of these was a bug, or cost a rewrite.

- **The order of reads matters.** They were once kept sorted by path. When an input went, checking asked for a product of
  it before reaching the changed listing that says it's gone.
- **A wait can close a loop that isn't there.** If A once read B, and B's maker now
  reads A, checking A waits for B, which waits for A. The supervisor hung.
- **A process just started holds its parent's listeners** until its exec. If the supervisor was killed right then,
  the child waited for ever for an answer that could only come through what it
  held itself. It now closes them before its first call.
- **A process group doesn't hold a job together.** `setsid` leaves it, and GNU `timeout` makes one. Being below the
  leader does.
- **Putting an instance aside breaks what's known about it.** Its products were taken for people's files when loaded
  again, or made while the directory was still aside. `fuzz.py` found both.
- **A name that couldn't be made may be someone's by now.** A failed production removed what was at its
  path, which could be a directory just made there. Only a placeholder, or a product of ours, is removed.
- **Caches are untracked reads.** Python takes a `.pyc` to be current if its source has the same size and the same
  mtime, to the second. A module edited twice in a second was run as it had been. Python is now told to write none.
- **A check of a name can be a read of everyone's.** A maker looked its student up in the enrollment, so enrolling anyone
  made everyone's again. Asking whether `submissions/ada` is a directory reads only that.
- **Names in the environment reach what's run.** `$test`, from a template `<test>`, is a variable of `make`'s too.

## Limits

- **One at a time on a tree.** A second makerfs waits for the first, however long its CMD runs: a shell, say.
- **x86_64 Linux only.** On another architecture, or for x32 calls, the filter kills the process. `io_uring` is refused
  (`ENOSYS`), as its operations aren't calls that can be seen.
- **No nesting.** A process can have one filter with a listener, so makerfs refuses to run under makerfs, and can't run under
  anything else that uses one.
- **No new privileges.** The filter needs `no_new_privs`, so setuid programs don't work below
  it: no `sudo`. Rootless podman needs `newuidmap`, which is one, to set up its user namespace, so it fails, unless
  it's in one already: `podman unshare makerfs TREE -- CMD`.
- **A container's paths are its own.** What's read in one is recorded by the path it has there. So TREE is to be
  mounted at its own path (`-v $TREE:$TREE`): anywhere else, its files aren't known for TREE's, nothing's recorded,
  and what was made from them goes stale.
- **Only what's started by makerfs is under it.** To look around, start a shell: `makerfs TREE -- bash`.
- **What CMD leaves running** when it ends can open nothing more.
- **`..` after a link** is taken from the path as written, not from where the link leads.
- **Writes through an instance** to a file of its template's change the template.
- **A product whose name is no longer listed is deleted.** One that its maker makes but doesn't list shows once it's made.
- **No progress, and no log per product.** A maker has stdout and stderr, shared; `--trace` says what's being made.
