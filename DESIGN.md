# makerfs

A file system that is also a build system. Files are either *sources*,
which people write, or *products*, which programs called *makers* write
when someone reads them. The file system records what each production
read, and never serves a product whose inputs have changed since: it
produces it again first. Dependency tracking is observed, not declared:
a maker's reads, and its programs' (git, a compiler, a test), are
recorded as they happen. Makers are Python classes, each in its own
directory, all answering in one process, many requests at once.

## The tree

The file system starts as an ordinary, partly filled tree.

- A directory that contains a directory named `(maker)` is a *maker
  directory*. Besides the files people put there, its names belong to
  the maker: the maker says which names exist and what they contain.
  Reaching any path below such a name means asking the maker.
- Everything inside `(maker)/` is the maker's own: its code,
  `(maker)/maker.py`, plus the modules it imports from beside it, its
  config and anything else it needs. People write it.
- A directory named `<NAME>` (NAME a lowercase identifier) is a
  *template*. The directory holding it has one directory per *instance*
  of it, and every instance looks like the template: its files, its
  subdirectories, its maker. The template's maker says what the
  instances are (`names`, below). An instance's makers are made with
  `NAME` set to the instance's directory (a keyword to their
  constructor, whose `.name` is the instance's name; and `$NAME`, the
  name, for the programs they run), and so are the makers below it:
  `courses/<course>/projects/<project>/` gives the makers in
  `courses/os101/projects/p1/` both `course` (`/courses/os101`) and
  `project` (`/courses/os101/projects/p1`).
  A directory has at most one template.
- A template whose maker has a file named `mkdir` also takes instances
  people make: `mkdir DIR/NAME` makes NAME an instance, and `rmdir`
  undoes it. That's how to ask for something that has no name until
  you give it one, such as a run of the tests (below). makerfs keeps
  these names in the store (`made`), so they last across runs; a
  maker's own `names` needn't list any.
- A directory with neither holds sources, which people write.

In a directory with a maker or a template, a name is looked up in this
order: the files people put there, then the template's instances, then
the maker's names. So a program lives where what it makes is, and the
fixed parts of a level (a course's `projects/`, say) are plain
directories beside its maker.

So who may write is a property of the path. Inside a `(maker)/`, or
anywhere not below a maker, people write. A template is written at its
own path (`courses/<course>/…`, which the mount shows like any other
directory, as itself: just its files). Through an instance it's
read-only, since every instance shares it. Everywhere else below a maker
directory, only productions write. In a directory with a maker or a
template, people may make a `(maker)` or a template, but no other new
name: that name would be the maker's (but for an instance of a template
that takes `mkdir`). Everything inside a `(maker)/` is just files: a
template there is one the maker copies somewhere.

A maker can also produce directories, and a produced directory can
contain its own `(maker)/` or template. Then that maker serves that
subtree.

## Versions

Every source and every product has a version.

- The version of a missing file is 0.
- Every change to a source gets a new version from a global clock.
- A production that changes its output gets a new version.
- A production that produces the same output as before keeps the old
  version (early cutoff). Nothing that depends on it needs to be
  produced again.
- A failed production gets a new version too. Failures are cached: a
  failed product isn't produced again until something it read changes.
- Unless the machine failed it, not the maker or what it read: the
  store's disk full, or a quota, memory or open files run out (`ENOSPC`,
  `EDQUOT`, `ENOMEM`, `EMFILE`, `ENFILE`, from the maker or from makerfs
  keeping what it made). Then it's *aborted*: the read that asked for it,
  and those waiting for it, get `EIO`, as for a failure, but it's kept as
  not made, so the next read tries again (not those waiting, at once: on
  a full disk, that's each of them filling it again). It gets a new
  version all the same, as what it makes next may be the same as what it
  made before, and whatever read a failure before it must still be
  stale. A production that read through an abort is aborted too, however
  it ends, as what it made may be what it made of the error. (A program
  a maker runs that fails for want of room, a `make` say, is only a
  failure, as nothing says why.)

## Transactions

A production runs in a *transaction*: the file system records every file
it reads, with that file's version, including names it looked up and
didn't find. When the production succeeds, its output and its read set
are committed together. When it fails, its output is discarded and the
failure is recorded with its read set.

A product is *fresh* if every entry in its read set is fresh and still
has the version that was read. The check is transitive, and memoized
against an *epoch*, the clock's value when a source last changed: no
check repeats a walk until a source changes. Nothing else can make a
fresh product stale. A new unit isn't in anyone's read set, and a
production only finishes a unit that was stale or missing, which nothing
found fresh can have read. (The clock itself ticks at every source first
seen and every production, which with many makers running is thousands
of times a second, so memoizing against it would mean checking again at
almost every read.)

Transactions are identified by *views*, not by processes. The mount has
a directory `.tx/<id>/` for each transaction, which mirrors the whole
tree. A read through it is recorded in transaction `<id>`. A program a
maker runs runs with its working directory in its transaction's view, so
it and every process it starts are attributed with no help from them,
provided they use relative paths. The maker itself, answering many
requests at once in one process, asks makerfs directly (see The maker
protocol): the same reads, recorded in the same way, for the request's
transaction.

Reads outside any view (people, top-level tools) are allowed but not
recorded: they're the demand that starts productions.

Where paths are, as seen from outside, is kept from one request to the
next (`Paths`): the kernel asks about every name on a path each time it's
walked, and finding each from the root, asking every directory above it
what it has, was nearly all that a round with nothing to make cost. All of
it is forgotten when a source changes, which is the only thing that makes
a product found fresh stale (so it can't be a product made again that a
kept path misses), when people change which files there are, and when a
burst of requests starts. What's absent, failed or not made yet isn't
kept, and neither is anything a transaction reads: its reads are recorded.
(So a file put in the tree directly, not through the mount, over a path
already found, is seen when the next burst starts.)

The kernel doesn't check permissions (`default_permissions`): it would ask
for the attributes of every directory on a path, half of all requests.
makerfs refuses writes itself: to a product or an instance's files, and to
anything in a view. Only who mounted it can get in.

`.status`, at the mount's root, says what's being made, for people to
watch (`tools/mtop`): a JSON line of how many products asked for were
found fresh and made (`hits` and `made` in this burst of work, `all_hits`
and `all_made` since it was mounted: see `Tally`), and what failed first
(`failed_first`: a failure's cause is the failure it read, if it read one,
and following causes ends at the root; each root with its why, its log,
and how many failures came of it, most first: see `Failed`), then one per
production in progress, with what it makes, for how long, whether it's working or blocked and how long
it's worked, the transactions its maker waits on, how many requests wait
on it, the last line its maker said, and what it's doing, as its maker
describes it (`req.describe`, empty if it hasn't). A production is blocked while a
request of its own waits on another production, or while its maker waits
for a turn at something and runs no program meanwhile: makerfs knows the
first, and the maker's library says the second (the programs it runs, and
the turns it waits for: `req.run`, `req.turn`, `req.waiting`). It's made when
it's opened, read directly (its size is only an upper bound), and isn't
seekable.

## Reading

Reading a product that is missing or stale makes the file system run its
maker, and the reader blocks until the production commits. Reading means
opening a file, or going through a directory: listing it, or naming
something in it.

A stat isn't a read: from outside, it never runs a maker, so `ls -l`,
`ls --color` and tab completion are quick wherever they're run (as quick
as the directory's list). A listed name stats as what it was last made
as, which may be out of date, or, if it's never been made, as what its
list says it is (a name ending in `/` a directory, the rest files),
empty, read-only and dated 1970. A name its list hasn't, or one last made
absent, isn't there. A maker's stat (through its transaction's view) is a
read like any other, made and recorded, so what it sees is always up to
date. Several
readers of the same product share one production: each file behaves as
if it had a readers–writer lock, held for writing while it's produced.

A product that is stale only because something it read is stale isn't
produced straight away. What it read is brought up to date first, in the
order it was read. If all of it comes out at the versions recorded, the
product is fresh as it is. Only when something it read has a new version
is it produced again, and checking stops there: what the product read
after that point it may not read any more. So early cutoff holds whatever
order things are read in. Reading a grade first, after a refresh, runs
only the probes when nothing changed.

- Only a name its directory's list has is made. Any other isn't there
  (`ENOENT`), and its maker isn't asked: a shell, or `mkdir -p`, looks
  names up that it never lists. Whether a name is listed isn't recorded
  as a read of the list: what reads the name depends on it, not on the
  rest of the list.
- If the maker says a listed name doesn't exist, the read fails with
  `ENOENT`. That's recorded too: the absence is a product, with a read
  set.
- Going through an instance (`runs/alice/1/...`) doesn't record which
  instances there are, only listing their directory does: making
  another, or removing one, leaves what was read inside it as it is.
- If the production failed, the read fails with `EIO`. What the maker
  said, and why it failed, is kept in the store: its production log, at
  its path under `production_logs/` (`greetings/alice.txt.log`;
  `greetings/(list).log` and `(instances).log` for a directory's listing
  and its template's instances; see `log_of`), its first line saying
  whose it is and when it started, each line after it when it was said
  (`HH:MM:SS.mmm`). A maker's `req.run(..., say=True)` says the command
  line it runs, and how it ended and how long it took. It's written only once something's said: a production
  that succeeds saying nothing keeps no log, so a log is no sign of a
  failure (the unit's status is). A directory whose name ends in `.log`
  (or `~`) is `NAME~` there, so a log's name is never a directory's. A
  store's logs as runs before named them (`e<hash>.err`, `u<N>.err`, in
  its top directory) are moved there at its next start, and the empty
  ones, and those of units gone, removed.
- If the production would wait on itself (a cycle in the data: producing
  x reads y, and producing y reads x), the read that closes the cycle
  fails with `EDEADLK`.

## The maker protocol

Every maker is a class in its directory's `(maker)/maker.py`, a subclass
of `makerfs.Maker` (the library, `py/makerfs.py`, which makerfs writes
into the store at every start):

```python
import makerfs

class Greetings(makerfs.Maker):
    def __init__(self, req, course, **_):  # the request, and its template
        super().__init__(req)              # variables: self.req
        self.course = course

    async def list(self):             # the names in the maker directory
        return ["alice.txt", "bob/"]  # (NAME/ a directory, NAME@ a link)

    async def produce(self, name):    # NAME, into req.out(NAME): a file,
        g = await self.req.read_text("../inputs/greeting.txt")  # or a
        self.req.out(name).write_text(f"{g}, {name[:-4]}\n")    # tree

    async def names(self):            # a template's maker only: its
        return ["os101", "web201"]    # instances
```

- One process runs them all (`python3 -c "import makerfs;
  makerfs.serve()" STORE`), started at the first production, each
  request a task on one event loop. makerfs and it speak JSON lines on
  its stdin and stdout: makerfs asks it to list, produce or give names,
  for a transaction; it says what the maker says as it goes (a log line,
  `req.say`, kept in the production's log and shown where makerfs runs;
  a description, `req.describe`, only for `.status`; and, if its maker has
  an opinion of what it made, `req.happy()` or `req.sad(why)`, which
  `.status` counts for mtop, the happy and the sad among what's made
  since the mount, with the latest sad ones and why: a test that passed,
  say, or failed. Only what's made counts, not a failure, and a maker
  that doesn't say has no opinion) and how the request ended; and it asks makerfs where a name is, or
  what's in a directory, for the request's transaction.
- A maker reads through its request (`self.req`): `read_text`,
  `read_bytes`, `read_json`, `path`, `exists`, `listdir`, each relative to the
  request's directory, which makerfs resolves as the request's view
  would: made first if need be (or waited for), recorded, and answered
  with where the bytes are, in the tree or the store, which the maker
  then reads directly. Never with `open()` on the mount: a read that
  waits for a production its own process makes would wait forever, and
  hold every other request with it. The process's directory is an empty
  one outside the mount, so a relative `open()` finds nothing rather
  than something unrecorded. `outside=True` reads from outside any view,
  unrecorded.
- A maker instance answers one request, as a maker's own process once
  did, made with the request and its template variables as keywords,
  each the instance's directory, a `makerfs.MountPath` (a path from the
  mount's root): `Project(req, course=MountPath("/grader/courses/os101"),
  project=MountPath("/grader/courses/os101/projects/p1"))`. Who needs the
  name takes its `.name`; who needs something in it, a path from it
  (`project / "config.json"`), the same however deep the maker is. A
  request's methods take a `MountPath` as a path from the root, and any
  other path as relative to the request's directory. Everything about a
  request is in `req`, and nothing reads, runs or says anything for one
  unless it's given it: a helper function takes `req` as its first
  argument. `names` is asked in the
  directory holding the template, with one variable fewer, so the
  instance's own defaults to `None`; and it takes any others it doesn't
  use (`**_`), so a level added above it, or one it stops caring about,
  changes nothing: `def __init__(self, course, project=None, **_)`. A
  maker that needs none leaves its constructor to `Maker`, which keeps
  `req` and takes any variables.
  `@makerfs.once` on a method runs it once per instance (so once per
  request: its reads are that request's transaction's already); nothing
  is shared across requests, each a transaction recording its own reads.
- `req` also says where the output goes (`req.out(NAME)`), where the
  production's scratch space is (`req.scratch()`), its transaction and
  directory, and takes what it says (`req.say(line)`).
- Programs (git, make, a test) run with `req.run`, in a directory
  relative to the request's: in a product, the store's copy of it (the
  product's read recorded once, and none of the program's reads seen,
  so git walking a clone is no work for makerfs); elsewhere, the
  request's view, where every read is recorded. A program blocks only
  itself. They run with the request's variables, and `MAKERFS_OUT`
  (what makerfs finds them by when it stops: see Persistence).
- Nothing blocks the event loop: what takes a while and isn't a program
  (dating a checkout's files, copying a tree) goes to a thread
  (`makerfs.blocking`). Limits shared by every maker are
  `makerfs.limit(name, n)`, taken with `async with req.turn(limit):` or
  `req.run(..., limit=...)`: the grader's ssh connections (8: sshd's
  `MaxStartups`), its git processes (16). `req.run(..., limit=...)` takes
  its turn only once its directory is ready, so no turn is held while
  what it needs is made.
- What `list` and `names` return are the names in the directory, so a
  name with a `/` inside, `(maker)` and template names are left out.
- Returning commits. An exception, or `makerfs.fail(why)`, discards the
  output, and the failure is kept, with why, until something it read
  changes (a read that found nothing, a name a list hasn't, counts: see
  `absent`), or makerfs starts with `--retry-failed`, which loads every
  failure not made: made again when it's next asked, and so, its version
  new, what read it. If the process dies, that's
  no request's failure: what it ran is killed, another is started, and
  every request it had is asked of it again, unless the process has died
  three times with a request in it. Then that request is aborted (see
  [Versions](#versions)), not failed: the read gets EIO, and the next
  one tries again. Which request ends the process can't be told, and the
  kernel, out of memory, kills it for what any of them ran.
- The makers' process, and all it runs, are in a systemd scope with a
  memory cap (`--memory`), so, out of memory, it's the biggest program
  in it the kernel kills, which fails what ran it, and not the process
  itself, or anything else that's running. (`OOMPolicy=continue`: not
  the whole scope either, as is systemd's default.)
- A maker's code is loaded when it's first asked, and again when its
  `.py` files change; requests already answering keep the one they
  started with. A `maker.py` imports what's beside it relatively
  (`from . import cpus`).
- A production is the unit of commit: a directory produced by one
  request commits atomically, with one read set.
- Every production implicitly depends on its maker's version: a unit of
  its own (`Key::Version`, the maker's directory; a product like a list,
  `lists/DIR/(version)`), which reads the maker's own files, its whole
  `(maker)/` tree, except an ignore list (`.gdb_history`, `core*`, swap
  and backup files, `README*`), and is made by asking the maker's class
  for `version()`: a number its author raises when a change changes what
  it makes, and only then. An edit makes the version unit stale; made
  again, it's the same number, and early cutoff stops there: a log line, a
  faster way to the same result, remakes nothing. A new number makes
  everything it produced stale, and early cutoff keeps the damage from
  spreading further. A maker with no `version()` (the base class's,
  None) has its files' hash for one, so any edit is a new version, as it
  was before versions. A template's maker is one set of files, and one
  version, for every instance (asked of the class: no instance is made),
  so a new one makes every instance's products stale. A version that
  isn't a whole number fails what the maker makes, with why in the
  version's log (`production_logs/DIR/(version).log`). What's made is
  only as right as its version: an edit that changes what's made, with
  the same number, leaves what was made as it was (mdeps shows the
  version each read).

## Persistence

The store outlives the mount. The next run over the same tree, with the
same store, starts from what the last one knew.

- **The snapshot.** The store's git repository (`STORE/git`: see "A git
  store") records every unit: what it is (a
  source's path, a maker directory and name, a list, a clock), its
  version, its status, its read set and where its product is. The global
  clock is saved too, so versions stay unique across runs. Transactions,
  inodes and open files aren't saved. A production that was running is
  saved as missing, with its old output and version, so producing it the
  same again is no change.
- **Sources edited between runs.** Each source's fingerprint is saved
  with its version: its type, plus, for a file, its size, mode, mtime,
  ctime, inode and a hash of its contents; for a link, where it points,
  and the size, times and inode of the file there, if it's a file. At
  mount, every source whose
  fingerprint no longer matches gets a new version, and what read it is
  stale. When only the cheap fields differ, the hash decides, so a
  checkout or a restore that writes the same bytes again isn't a change.
  A source edited behind the file system's back *during* a run is caught
  too, at the next mount: the snapshot records that it no longer matches.
- **Products.** A product lives at its path in the mount, under
  `STORE/products/` (`inner/` for one in another product, `lists/` for a
  directory's listing: see "Products at their paths"). One made again
  that changed is swapped in at once (`RENAME_EXCHANGE`), its swap in an
  intent log first, and the snapshot is saved at most a second after a
  change, and at unmount, as a batch for the committer: its commit,
  after syncfs, is the checkpoint, as LFS writes the data before the
  inode map that names it, and a swap no commit covered is put back as
  git has it at the next start. So a crash, of makerfs or of the machine,
  loses at most the last second's work, and never leaves the snapshot
  pointing at the wrong bytes, or at bytes that never reached the disk.
  (Before git, the snapshot was a state file, a checkpoint and a log, and
  each product a directory of its own, `STORE/u<unit>.<seq>/`, named
  afresh each time its output changed: a store from then is moved to git
  at its next start, its products to their paths at the one after.) `STORE/made` (the
  instances people made) gets a line per `mkdir` or `rmdir`, appended
  and synced before the change is seen (outside the lock: rewriting it
  whole held up every request, at every one of a runner's `mkdir`s), and
  is compacted at mount; a line a crash cut short is ignored. Directories that no
  unit refers to are removed at mount.
- **Makers don't outlive makerfs.** The makers' process runs in a
  process group of its own (a ^C where makerfs runs is makerfs's to
  handle), and ends when makerfs does, as its stdin closes (not by
  `PR_SET_PDEATHSIG`, which is sent when the thread that started it ends,
  and tokio's come and go). makerfs starts it
  by spawning itself (`makerfs --run-maker`), not by forking: the new
  process sets its group, and then runs Python. A fork's copy of makerfs would
  hold makerfs's end of the mount until it ran something else; caught
  waiting on the mount as makerfs stopped, it would wait forever, and the
  kernel with it, on every request still unanswered. What the makers run
  is found by its environment, which it inherits: every process of the user's whose
  `MAKERFS_OUT` is under `STORE/tmp/` is killed when makerfs stops (after
  the last snapshot, so they're kept as not made, not as failed), and
  when it starts (what a crash left). Those also keep a crashed mount
  busy (their working directory is in it), so the start then unmounts
  it. Missed: a process that clears its environment, or one something
  else starts for a maker, such as a docker container (its daemon starts
  it). Under systemd, stopping the service kills its whole cgroup too.
- **Stopping when what's being made is made** (SIGUSR1, as
  `tools/mstop` sends it): a request from outside is refused
  (`ENOTCONN`), unless it's a stat, which makes nothing (and which the
  kernel asks of a file opened before, for its size), or about what's
  already open. A maker's requests, in its transaction's view, are
  answered, and what they need made, so what's being made finishes, and
  is kept. A request from outside already in may go on to make more,
  so makerfs stops once nothing's been made for two seconds running, as
  ^C stops it.
- **Failures persist too**, with why, until something they read
  changes. An abort is saved as not made.
- **makerfs's own log** (stderr) is written a line at a time, and a line
  it can't write is dropped: on a full disk, `eprintln!` panics, and a
  request that panics leaves what it was making unfinished, and
  whatever waits for it waiting forever.
- **One store, one makerfs.** Two at once would undo each other: a
  start sets aside the product directories its snapshot doesn't name
  (the other's newest), kills what's running in the store's scratch
  space (the other's makers), and each writes its snapshot over the
  other's. So makerfs holds `WORKSPACE/lock` (a `flock`, which the kernel
  lets go of however makerfs ends, a crash too) from before it looks at
  the workspace until it exits, and a second is refused, with the first's
  pid. It's beside the store, not in it, so `--clean` leaves it.
- **Pruning** (`--prune`, at the start; a tracing collector's mark and
  sweep, `src/prune.rs`). Otherwise nothing is ever dropped: every name
  ever made keeps its unit and its product. Marked, from the top, as
  the mount would find them, but from what's recorded (nothing's made,
  no list brought up to date): a name in a directory is reached as
  `child_as` finds it, a real entry first, then one of the template's
  instances (its last list, or mkdir), then one its maker last listed;
  where what a directory has can't be told (a list that failed, or isn't
  made), all below it is kept. Then the clocks, and all a marked unit
  read, transitively, so no read set names a unit that's gone (a source
  is kept only so). The rest is dropped, and the units numbered anew,
  and the next commit is the pruned state; a dropped unit's production log is
  gone, and the products nothing names are set aside with the rest.
  It drops what listings drop: a tree whose listings keep everything
  (every commit a student pushed) keeps everything.
- **Starting over.** `--clean` empties the store first. So does a snapshot
  that can't be used: one from another version of the format, or of
  another tree.

## The store as files, history as snapshots

makerfs is given a workspace, and all else is implicit: `WORKSPACE/tree`
(the tree, or a link to it, put there by hand), `WORKSPACE/mount`,
`WORKSPACE/store`, `WORKSPACE/log`, `WORKSPACE/lock` and
`WORKSPACE/store.json`, so a tool's given the workspace alone, and finds
the mount and the store in it (a superblock's role: one place says where
everything is). The store is a directory of files, and that's all makerfs
keeps: `src/filestore.rs`. What the git store (below) built in git, a tree
a directory and its units a blob, is written as files at their paths,
beside the products and lists, which were at theirs already:

- `WORKSPACE/store.json`: the workspace's superblock, `{"mount_path": PATH,
  "version": [MAJOR, MINOR]}`, its format a Scala case class
  (`schema/formats.scala`, `Store`) that derives `Generator`, the type
  class that writes its bindings, Rust's (`src/formats.rs`) and Python's
  (`tools/mformats.py`): one description, as an IDL is a protocol's
  (protobuf's, Thrift's), its bindings generated from it directly, with
  no format between (`schema/generate.scala`). `version`, its format's (semantic
  versioning's major and minor; 1.1 added `mount_path`, 2.0 moved it from
  the store, `s/`, to the workspace, beside `store/`): a makerfs writes the newer of its
  own and the store's minor, and keeps the fields it doesn't know, so an
  older makerfs of the major loses nothing a newer one wrote.
  `mount_path`, the absolute mount point while it's mounted, else `null`:
  set once it's mounted, `null` once it's unmounted and saved, so a path
  at the start is a run that didn't end cleanly (a file system's dirty
  bit, as ext4's superblock keeps one). A makerfs uses
  a store of its own major, whatever the minor (a minor's change is one an
  older makerfs of that major can read); one of another major, or with no
  `store.json`, it refuses, and `--clean` starts it over. It's also what
  says a directory is a workspace, so `--clean` empties no other store.
- `units/DIR/(units)`: DIR's units' lines (the git store's format: a line a
  unit, its name first); `units/(state)`: the clock, seq and tree.
- Each save's batch rewrites the files it changes (written beside, renamed
  over), then syncs the store: the state on disk is a save's, all of it.
- A product's swap holds the one it replaced in `held/N` till a save covers
  it; a start undoes each swap no save covered, the latest first (shadow
  paging), so each product is as the state on disk has it.
- No cache: the store's all on disk (ZFS compresses; a sparse file's holes
  cost nothing). `--cache`, and the cache, went with the git store.
- A git store, or one before it (a single state file), isn't read: it has
  no `store.json`. Moving one to files was makerfs's once (gitstore.rs,
  gone, with the gix crates: in the repository's history); now it's started
  over.

**History is the file system's, not makerfs's.** On ZFS, a snapshot of the
store's dataset is instant, costs nothing till what it has changes (the
blocks it shares with the live store), and is the store at one instant:
what a crash then would leave, which makerfs starts from (the swaps
above). So snapshots are the store's history: browsed as files
(`STORE/.zfs/snapshot/NAME/`), compared (`zfs diff A B`), archived or moved
(`zfs send`), or made an SCM's history offline. When to take one, how many
to keep, and what becomes of them is a policy, outside makerfs. For
example, a snapshot every 5 minutes, kept a week (as root, or as a user
`zfs allow`ed `snapshot,destroy` on the dataset):

```sh
# a systemd timer's, or cron's, every 5 minutes
zfs snapshot "pool/makerfs/workspace@makerfs-$(date -u +%Y%m%dT%H%M%SZ)"
# and daily: those over a week old, destroyed
zfs list -H -t snapshot -o name -s creation pool/makerfs/workspace |
  grep '@makerfs-' | head -n -2016 | xargs -r -n1 zfs destroy
```

(or a tool made for it: sanoid, zfs-auto-snapshot). The store needs a
dataset of its own (snapshots are a dataset's). Off ZFS (CI, a laptop),
it's the same store, without history; btrfs's snapshots would do as ZFS's.
ZFS's dedup (identical products stored once, as git's store did) costs
memory, its table, and is worth measuring before it's on; compression and
snapshots get most of it.

**Why not an SCM inside makerfs** (measured, in the experiment that led
here, on a grader's store: 61,649 directories, 248,702 units, 890,133
files). The store as a Sapling checkout, makerfs committing it:

| how | a commit of a few paths |
|---|---|
| `sl commit -A`, all of it | 22 to 30s (sl's status crawls its dirstate, all 890,133 entries: 9s, 4 cores, 1G; its revlog store opened and flushed: about 6s) |
| `sl commit -I listfile:...`, the paths makerfs knows | 7 to 13s (the crawl isn't pruned by the patterns) |
| `sl debugimportstack`, no status | 6.7s (the revlog store's open and flush) |
| `sl init --git` | 15s |
| in one process, the repository open (`sl debugshell`) | 12s each, after the first |
| Watchman, so status needn't crawl | can't watch it: 497,899 directories, past inotify's 65,536 |

A commit cost the store's size, not what changed, by its CLI or (the last
but one) as a library; and sl read the tree while makerfs changed it, so a
commit wasn't a snapshot. A ZFS snapshot is both: instant, and of one
instant.

## A git store

(The store as it was before files, above. Removed: a store of its, with
no `store.json`, is refused, and started over with `--clean`.)

Built, and the only store now (what follows is the plan, then how it was
built: a prototype, `--git`, beside the state file, then the state, then
the only one, `--git` gone). The store, before, was a directory per
product and a snapshot naming them. The plan keeps what that gets right (a crash loses
at most the last batch, and never points at bytes that aren't on disk)
and makes the store a git repository: content-addressed, so a product
made again the same, or the same under many names, is stored once; with
history; and readable with git's own tools. Each piece is an old idea,
and is named for it here, and in the code:

- **A content-addressed, copy-on-write tree** (git's Merkle DAG). The
  repository's tree is the mount's: a directory is a tree, a product a
  blob or a tree, each named by its hash, so identical ones are one.
  Nothing's written over: a change writes new objects, and new trees up
  to the root.
- **`(maker)/` in every directory**, makerfs's by its name already, so
  always a special case, with two directories:
  - `user/`: what's in the `(maker)/` the mount shows, if anything (a
    tree's maker, or one in a product's contents);
  - `makerfs/`: makerfs's data for the directory, and what git can't
    hold: a `.git/` (git refuses the name inside a tree), as
    `makerfs/dot-git/`; a mode that isn't 644 or 755 (a key, 600);
    FIFOs and the like; the product's time.

  So no directory is empty (git can't hold one), and content never
  meets makerfs's names. What git does keep is what makerfs compares to
  tell a production changed (types, the executable bit, links' targets,
  bytes, names: `same_tree`), so nothing a product is, to makerfs, is
  lost; times aren't kept (a product's files get its time), nor hard
  links (copies), nor owners.
- **Big files outside the object database, sparse** (git LFS's pointers,
  with holes kept). git reads a blob whole into memory, but for a loose
  one (libgit2; gix, none), and packs any over `core.bigFileThreshold`:
  a test's 5G sparse file would be 5G of memory a read. So a file over a
  limit (64M, say) is a file of its own, named by its hash, written
  sparse (blocks of zeros skipped, `set_len` at the end), with a pointer
  in git, as LFS's; checked out by a sparse copy, or a reflink. (Measured:
  a packed 1G blob, 16K of data, read whole by either library, 1G of
  memory; written sparse, 16K on disk, the same bytes.)
- **An append-only log** (Rosenblum and Ousterhout's LFS, 1991): a
  batch's objects are a pack of their own, appended, never changed;
  libgit2 writes one directly, so it's a file a batch, not a file an
  object.
- **Packs merged** (git repack --geometric=2's policy; an LSM tree's
  compaction). A pack a batch, never merged, is a pack a second: a
  night's run made 33,413, and gix opens at most 2^15-1, so the store
  couldn't be read; and every lookup asks each pack's index. So after a
  commit the smallest packs are merged into one where they break a
  geometric progression (each at least twice the one below), which keeps
  about log2 of the store's size of them, and copies an object about that
  many times in all. A start with more than 1,000 (a store from before)
  merges them all first, a thousand at a time (each pack is two maps, and
  a process has at most 65,530), reading each with its own index, as
  gix's object database won't open them: that night's, 529M, in 39s.
  And gix writes a `.keep` with each pack, for its writer to remove once
  a ref names it, which makerfs didn't: every pack was kept, and `git gc`
  and `git repack` leave kept packs alone. It's removed after the ref
  now, and a start removes what's left.
- **A cache on disk** (LFS's segment buffer and cache): what's made is
  served from its files, as now, and goes into git behind, off the path
  of a read; the snapshot says what's in git yet. What's not been read
  in a while is evicted, and made from git again when it is (`cat-file`,
  written sparse).
- **Commits in batches** (ZFS's transaction groups; WAFL, 1994): one
  commit a batch (a second, as the snapshot now), not a production,
  because of **the wandering tree**: a change rewrites every tree on its
  path to the root, and some are wide (a course's 5,000 students: 200K
  a rewrite). A batch writes each dirty tree once, however many changes
  are below it.
- **The ref, last, as the root pointer** (ZFS's uberblock): objects
  written without fsync, then `syncfs`, then the ref, atomically. A crash
  leaves the old commit or the new, never one naming what isn't on disk;
  and what's past the last ref, in packs, could be rolled forward (LFS's
  roll-forward), not lost.
- **Full history.** A batch's commit's parent is the last one, so every
  state is kept, and `git log` and `git diff` show what changed when.
  The plan was little history: every kept root keeps its trees, and a
  commit each second, kept, was guessed to be a new 200K tree each
  second, gigabytes a day. Measured, it isn't: a grader's store, 13,606
  batches, had 124M of old states of 347M of packs, 9K a batch, as a
  batch rewrites only the trees on its changes' paths, and an unchanged
  wide tree is shared. (The old states were on disk anyway, unreachable,
  with no cleaner.) What history costs instead: nothing kept is garbage,
  so `git gc` frees only what no commit names; and data dropped from the
  state (a student's) stays in the history, till it's rewritten.
- **A virtual checkout, with no index** (Sapling's EdenFS; and
  Jujutsu's, jj's, working-copy commit). `STORE/products/` is a sparse
  working tree of the last commit, behind a FUSE mount, as EdenFS's
  checkout is: a file's contents are fetched from the object store when
  first read (here, a product the cache evicted, checked out from git),
  trees are loaded when used (here, units: loaded when touched, below),
  and what changed is known without a scan, because every change goes
  through the file system (EdenFS's journal and overlay; here,
  `STORE/swaps`, and the units). So git's index, a stat a file, hundreds
  of thousands, isn't needed: what `sl status` gets from EdenFS. As in
  jj, nothing is staged: what's there is what the next commit is, ahead
  of git by at most a batch. Where it stops: EdenFS's writes are a
  user's, kept in its overlay till they commit; here they're makers',
  committed by makerfs, a batch at a time. And history: kept, as both
  keep it (jj's operation log, Sapling's commits), a commit a batch
  (above).
- **A cleaner** (LFS's; `git gc`, repack): what nothing reaches is
  removed, and packs are merged. With full history, that's what no
  commit names: what `--prune` drops stays in the history, so the store
  grows without end unless history is cut, or rewritten. Not built:
  `git gc` is it, but for two things. A pack's written before the ref
  names it, so run live it needs a grace period (`--prune=1.hour.ago`;
  `--prune=now` only with makerfs stopped). And the big files are
  outside git's objects: a sweep of its own removes those no pointer in
  a commit names (as `git lfs prune` does).

Where the analogy stops: LFS logged everything for the disk's sake, to
write in order; here it's for sharing, history and git's tools. And on
ZFS it's a log on a log: ZFS is already a copy-on-write tree committed in
transaction groups, so some of the work is done twice, as a database's
log is on a journaling file system. (It was a reason to leave history
to ZFS's snapshots; git's history, as measured, costs little more, and
git's tools can read it.)

Done, a first step: the snapshot is a checkpoint and a log (see
Persistence), not the whole state written every second.

- **Loaded when touched, not at mount** (a file system's inodes: a
  mount reads the superblock, ZFS's the uberblock, and an inode is read
  from disk when it's first used, and cached). The state is checked out:
  each directory's units, versions and read sets in its
  `(maker)/makerfs/`. A mount reads the root's, and the log's tail; a
  directory's are read the first time something touches it. So a mount
  takes the same time however big the store is, and memory holds what's
  been touched, not all of it (a grader's 525k units, now: 870M).
  It works because freshness is **pulled**: checking a product follows
  its own read set down, so what a check touches is loaded, transitively,
  and nothing else; no unit needs to know what read it (a build system
  that pushed changes up, to what read them, would need every unit, from
  the start). What that changes:
  - a read names what it read by its path (relative to the directory),
    not by a number: units get their numbers as they're loaded;
  - a source is checked against its fingerprint the first time a check
    reaches it, not all at mount; edited between runs, it's found then,
    and bumps the epoch, as one changed during a run does;
  - the core takes units a directory at a time: a `load`, with
    `restore`'s precondition (a version no newer than the clock), proved
    as it is;
  - no garbage scan at mount: what's unreachable is the cleaner's, in its
    own time.
- **After a crash, the log says what to repair** (LFS's roll-forward).
  What counts is the last commit and the log; the checkout is ahead of
  the commit, and a crash may leave a directory's files half written.
  Comparing the whole checkout with the commit (`git status`) would walk
  the whole store, what loading when touched saves; but the log names
  the directories changed since the commit, and only those are
  reconciled: a crash costs a mount what the last batches touched.

Done, a second: pruning (see Persistence), the cleaner's input: what's
unreachable is known.

A prototype (`--git`, `src/gitstore.rs`), first as a mirror (then the
state, below: its writer is the committer, a thread of its own, LFS's log
writer, whose commit is the checkpoint), measured so: makerfs serves
from the store as ever, and keeps beside it a git repository with the
same products and units, committed after each save, a batch at a time,
as above (objects only if new; `(maker)/makerfs/` and `user/`; big files
outside, sparse, as LFS's pointers; a pack a batch, then syncfs, then
the ref; no parent). Fed by the saver, on a thread of its own: a save
never waits on it. git takes what it writes (`git fsck`). On a grader's
store (526,852 units; 1.3 million files, 6.6G on disk, with ZFS's lz4),
the first batch, all of it: 198,581 products, 753,081 new objects (blobs
and trees: fewer than the files, as the same file is one object), 10.8G
of them, packed in 1.5G; 935,055 trees written; 2 big files; 585s, on one
thread, 3.2G of memory at most. A batch after, of a few units: a few
trees, a few objects, hundredths of a second (on the tests' store).

A start, then, is from the last commit: the index (each of the mount's
directories, its units and products, and the directories below it, its
`(maker)/makerfs/dirs`) is read from the ref's trees, not the products'
(a product's tree isn't read); the first batch, every unit, is held up
against it, and a unit whose line is git's is as it was (a product made
again is in a directory named afresh, which its line names; and as reads
name what they read by path, renumbering, as pruning does, changes no
line), so only what isn't is read; what git has that's gone is removed.
On the grader's: the index, 128,435 directories and 526,852 units, in
1.7s; the first batch, all of them as git had them, nothing read, in
1.8s (a start that ingests all of it: 552s).

Then git as the store, in three steps, each one leaving makerfs as it
works: the products from git (done, below), the state from git (no
`state` and log, the units read from their lines), and loaded when
touched. The first: with `--cache SIZE`, the store's products are a cache
of git's, LFS's segment cache in a way, at most SIZE. Each product's
directory is counted, its size and when it was last read (one made or
checked out, as it is; those at the start, measured meanwhile, before any
go); once a second, past the cap, those read longest ago go (set aside),
but only one git has (its batch committed: the committer says which, after
its ref is written) and none read in the last half minute (in use). One
that's needed again is checked out from git first, before it's served,
and before what's made again is held up against it, so a product made
the same, once it's gone, is still unchanged: its blobs, its big files
as sparse copies of their LFS objects, its `(maker)/user` back as
`(maker)`, its `dot-git` as `.git`, its odd modes and FIFOs, into the
scratch space, then moved where it was, at once. A list isn't in git:
it's never one that goes. What goes is deleted at once, by the thread
that empties the trash (one at a time), not at the next start. On the
grader's store, with `--cache 2G`: the products there, 365,062
directories, measured in 17s; at 40s (the first moment one may go: those
there at the start count as read at it), 147,268 set aside at once, to
2.1G (the rest is lists, failures and the like: git hasn't those), and
deleted in 32s; the store, 6.6G on disk, then 2.4G, and git's 1.5G
(peak memory: 2.6G). A file linked into several products counts a share in each (its size
over its links), so they add up to it once: a directory at a time,
counting it in each, was 7.7G where du counted 6.6G.

The second: git is the state. There's no `state` and no
log: a save is a batch for the committer, and its commit is the checkpoint
(a crash loses what isn't committed yet). The lines have all a unit is:
its kind, version, status, product directory, a source's fingerprint, and
what it read, by name (escaped: a name may have a tab, a read's name a
`,` or an `@`); the root's `(maker)/makerfs/state` has the clock, the seq
and the tree. A start reads the index from the last commit and makes the
units of it, their keys from where they are, their reads numbered as
they're read, and restores the core as from a snapshot. A product
replaced is the committer's to delete, once a commit no longer names it. A
store moves over at its first start: from its state file, which is gone,
with its log, once there's a commit. (While `--git` chose git, a store
whose state was git's wasn't opened without it.) One whose state can't
be read from git isn't started over: it's said. On the grader's store, from git: its
528,468 units, all of them as git had them at the first batch (the state
whole, there and back); serving at 14s (from the state file: 6s), the
index read once, for makerfs's state, and the committer's start from it;
loaded when touched, a start would read the root. mdeps and mtree read
git's state as they read the state file: each directory's units, with
`git ls-tree` and `git cat-file --batch`, as the state file's lines.

The third, loaded when touched, in four: (a) a unit's log named by its
key (`e<hash>.err`, a 64-bit FNV of it), not its number, which, loaded
when touched, is only as units happen to be touched, a run at a time (a
store's `u<N>.err`, renamed so at its next start, while its state file's
numbers still say whose they are; pruning renames none now; since, at
its path under `production_logs/`); (b) the
core's `load`: a unit as a store had it, its version and what it read
given by the clock already (restore's precondition, for one), proved as
the rest are; (c) fs.rs loading a directory's units when something first
asks for one of them, and, transitively, what they read (a check needs
their versions), from the committer's index; (d) the committer loading a
directory when it's touched, too, and removing garbage and counting the
cache from git, meanwhile: then a start reads the root. Done: (a), (b),
(c). In (c), a unit's directory is loaded when its key's first asked for
(fs.rs's load_dirs): what its units read, transitively, with them, what's
read loaded first, each through the core's load; a source's fingerprint
held up against what's there as it's loaded, as a mount held them all;
the committer, sent each loaded unit once, leaves one whose line is git's as
it is; garbage, and the cache, counted from the lines not loaded too.
`--prune` loads them all, as ever. The core's units are those loaded, so
far: none goes (unloading would be a step of its own: a unit could go once
nothing loaded reads it, and the core's numbers would have to stay put).
On the grader's store: serving at 5.4s (loading them all, from git: 14s),
1.7G of memory idle (2.5G); a first look loaded 1,025 units of 8
directories, in 0.01s, all of them, at the next batch, as git had them.
What's left of the 1.7G is the index, twice (the committer's, and the lines
not loaded): (d)'s. A store's first start renaming its logs by key
(365,062 of them): 21s, once.

### Products at their paths: the plan

A product's directory, `u<unit>.<seq>`, a new one for each version, the
old one kept till no saved state names it, was the store's way to be
safe from crashes with only a state file to name what's what (shadow
paging: a new version somewhere new, the pointer to it moved, the old
freed after). With git the state, the versions are git's: what's on disk
needn't be a version, only the products as they are now, where they are
in the mount, as a working tree is of a commit, but for what's made
since. So:

- **Where:** `STORE/products/PATH` (not the store's top, where a path
  like `git` or `tmp` would be the store's own); a directory's list, what
  its maker or its template's instances last listed, in
  `STORE/lists/DIR` (not in a `(maker)/` beside the products, as a
  product may have a `(maker)` of its own). A unit's line has no product
  directory: where it is follows from its path.
- **Made again:** what's made is held up against what's there, as now
  (the same: unchanged, and nothing moves); else it's swapped in, at
  once (`renameat2`, `RENAME_EXCHANGE`: the new where the old was, the old
  in the scratch space), and the old deleted. A reader is safe: a read is
  recorded, with its version, as its path is looked up, then opened; one
  that, between the two, opens the new under the old's version reads
  what's then stale, and what read it is made again (more work, never
  fresh wrongly); one that looks it up while it's being made waits, and
  gets the new; a file open already is the old, under the old's version.
- **A crash** (LFS's roll-forward, at last): what's swapped in before
  its batch is committed is newer than git's state. So before a swap, its
  path is appended to an intent log (`STORE/swaps`, synced), with the
  seq of the batch it'll be in; a commit says which it's covered. At a
  start, a path in it a commit didn't cover is checked out again from
  git (or removed, if git hasn't it): the store's as its state is.
- **A product in a product** (a maker in a product): swapping the outer
  one takes the inner ones' files with it; they're gone from the cache,
  then, and checked out again (or made again, if what they read
  changed) when they're needed.
- **The cache:** what goes is the product at its path; what comes back
  comes back there. No garbage: an old version is deleted at once, and a
  crash before its commit is repaired from git.
- **Only with git the state:** the repair needs git. A store moves over
  at its first start with this: each product's directory moved to its
  path (a rename each: a grader's, 200k), its line without its directory,
  then committed.

What it simplifies: no `u…` names, nor a product's directory in its
line, nor garbage; the cache's deleting and checking out at a path; and
the store, on disk, is its tree, as git has it (`git status` against it
says what's not committed).

Done, so: `keep_at_path` (fs.rs) swaps a changed product in at
`products/` or `inner/` (a maker in a product: no product's files are
another's), its swap in `STORE/swaps` first; the committer marks the
swaps its commit covers; a start repairs the rest from git
(`repair_swaps`). A line has its product's root (`products`, `inner`,
`lists`), not a directory; the cache, and what git has, are by a
product's place, its path in the store. A store moves over at a start:
its `u…` products moved to their paths by the committer, their lines with
them, what git has of them as it was (no product read again). On the
tests' store: 54 moved, none left; a swap no commit covered, at the next
start, its product as git has it.

What it shows comes next:
- a whole store on one thread: hashing products is independent, so done
  on all of them;
- a pack a batch is a pack a second while busy: packs merged now and
  then (the cleaner's other half), or lookups get slower with each;
- the steady state on a real store, busy (how wide trees rewrite, a
  second at a time), isn't measured yet;
- a product with a maker in it (its directory both a product and a
  directory of the mount's) loses its own `(maker)/makerfs/` to its
  directory's.

Open: how big the wide directories and a busy hour's products really are
(to size batches and the cache).

## The outside world: clocks

A production that looks outside the tree (`git ls-remote`, a web API, a
compiler installed on the machine) reads something the file system
can't see. It says so by reading a *clock*.

- **Clocks.** The mount has a directory `.clock/` at its root, and so does
  every view. Each name in it is a clock: a source that changes only when
  someone refreshes it. Naming a clock makes it. Its file says when it
  was last refreshed, and reading it records it like any other source.
  A maker reads one with `await req.clock("git")` (from any depth: it's
  `/.clock/git`), which returns when it was last refreshed.
- **Only people and tools refresh.** The library has no way to: a
  maker that refreshed a clock would make stale what read it, its own
  production, and whatever waits on that, included.
- **Refreshing.** Any write through the mount refreshes a clock (`touch
  m/.clock/git`). So does starting makerfs with `--refresh git`, or with
  `--refresh-all` for every clock. Clocks persist with the store.
- **Probes.** What reads a clock should be small: a *probe*, whose output
  captures the outside state, such as the commit a branch points to.
  Everything heavy reads the probe, not the clock, and fetches exactly
  what the probe saw: the commit, not whatever the branch points to by
  then. After a refresh every probe runs again, but one that outputs the
  same keeps its version, so nothing below it is produced again. Only
  what really changed outside is recomputed.

## Example: the grader

The course grader built on makerfs, makerfs's first use, is a repository
of its own, [grader](https://github.com/utgheith/grader/blob/makerfs)
(branch `makerfs`): its tree is `template/`, and its design, the tree's
levels and what each reads, is its
[DESIGN.md](https://github.com/utgheith/grader/blob/makerfs/DESIGN.md).
`model/grader.scala` models its rules (what a push, a test changed, or
more runs make again) on the core's model.

## Prototype limits (v0)

These are deliberate, so the prototype stays small:

- **One makers' process, on one thread.** Every maker's Python runs on
  one event loop (programs they run, and what they hand to threads, run
  beside it), so Python work in makers is one core's worth at most, and
  a maker that blocks the loop holds every request up. Makers in other
  languages, as processes of their own speaking the same protocol, come
  later.
- **Reads aren't locked.** A read doesn't lock what it reads: a source
  edited during a production makes the product stale as soon as it
  commits, and the next read produces it again. Strict two-phase locking
  (read locks held until commit) comes later.
- **Directory listings of source directories aren't tracked.** A maker's
  `list` and a template's `names` are products and are tracked, but a
  template or a `(maker)` made by hand while mounted is only seen by
  what looks the directory up afterwards.
- **Sources edited behind the file system's back during a run** aren't
  noticed until the next mount. Edits made between runs are (see
  Persistence).
- **The outside world is seen only through clocks.** A production that
  looks outside the tree without reading a clock isn't produced again
  when what it saw changes. That includes the machine's own tools: a
  compiler upgrade is a clock to refresh (`.clock/toolchain`). Clocks are
  refreshed by hand, at mount, or by a write; refreshing on a timer comes
  later.
- **No scheduling.** There's no limit on concurrent productions, and no
  priorities.
- **No schema checks** on products.

## Structure, and verification

The code is split so that the part that decides things can be verified
with Verus, incrementally:

- **`src/verified_core.rs`** is the decision logic: units, versions, read sets,
  freshness, transactions, waits and deadlock detection. It's
  deterministic, does no I/O and has no dependencies. Its state is
  `Vec`s indexed by `usize` ids (no hash maps), loops are `while` loops,
  and the one recursive function takes an explicit fuel bound. It's
  written in the subset Verus accepts, so it can go inside `verus! {}`
  and grow specs and proofs a function at a time. `tools/verus-subset.sh`
  checks that it still fits. The model: a pure transition function as the spec, executable code proved
  to compute it, then theorems about whole traces.
- **`src/fs.rs`** is the unverified shell: FUSE (through `fuser`),
  inodes, paths, running makers, and moving bytes to and from the store.
  It calls the core for every decision and holds no policy of its own.
  Each request is a task (tokio), on a fixed set of threads, one per
  core. A request that needs what's being produced awaits that
  production's end, holding no thread, so the threads go on answering
  others, the maker's own among them, however many wait. A thread per
  request instead made thousands of threads under load, and a fixed set
  of them deadlocked: all of them waiting on makers whose requests none
  were left to answer. Makers' output is read the same way, with no
  thread each.
- **`src/persist.rs`** reads and writes the snapshot, and fingerprints
  sources. Restoring needs only `Core::restore`: the core's state is
  plain data.

Proved so far (`tools/verus-prove.sh`): **a version is never reused.**
Every version anywhere, a unit's or one a read recorded, is `ABSENT` or
one the clock has given out, and every version a change gets is one more
than the clock was. So a unit that changes gets a version no read has
recorded, and whatever read the old one is stale: a change is never
mistaken for none. Every function that changes the core keeps the
invariant (`Core::inv`), and each one that gives out a version
(`add_source`, `source_changed`, `commit`, `fail`) ensures it's newer
than everything before. `ABSENT` is reused on purpose: absent then and
absent now is no change. Two things are taken as given, as
preconditions: a snapshot's clock is at least every version in it
(`restore`), and the clock doesn't reach `u64::MAX` (2^64 changes).
`reaches`'s termination isn't proved.

The proof is in `src/verified_core.rs` itself, in `verus! {}`, from vstd, Verus's
library: rustc builds what's in it with its specs and proofs left out,
so the crate builds without Verus, and `make verify` runs Verus on the
file alone. vstd's version in Cargo.toml is pinned to the Verus release
that checks it (they come out together, dated); rustfmt leaves what's in
the macro as it is.

The theorems to aim for next:

1. A fresh product's recorded read set matches the current versions of
   the files it read, transitively.
2. Freshness checks terminate. This depends on the read sets being
   acyclic, which deadlock detection guarantees.
3. Early cutoff is sound: a product that keeps its version has the same
   content.
4. No deadlock goes unreported: a production waiting on itself,
   transitively, gets `EDEADLK`.
