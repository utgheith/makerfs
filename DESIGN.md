# makerfs

> **Out of date.** This describes the FUSE file system, as of the tag `fuse-final`. What
> replaced it is described in [README.md](README.md) and [src/main.rs](src/main.rs). The
> ideas (versions, read sets, early cutoff, the verified core) are the same.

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
- A template may say what its instances' names look like:
  `<NAME:PATTERN>`, as `<run:999>` (three digits) or `<team:c+>`
  (lowercase letters). It governs the names people make: `mkdir` of a
  name it doesn't fit is refused (`EINVAL`). What the maker's `names`
  gives, and what a lookup finds, are as they are. The pattern is as
  simple as a COBOL `PIC`, so it means the same in every language
  (regex dialects differ: `\d`, anchoring, ...). Each character stands
  for one of the name's:

  | | |
  |---|---|
  | `9` | a decimal digit |
  | `7` | an octal digit |
  | `f` / `F` | a lowercase / uppercase hex digit |
  | `c` / `C` | a lowercase / uppercase letter |
  | `\x` | the character x itself |
  | any other | itself |
  | `*` / `+` after one | it 0 / 1 or more times |

  Letters and digits are ASCII. The pattern fits the whole name:
  `<hw:hw9+>` takes `hw1` and `hw12`, not `hw` or `HW1`; a literal 9,
  7, f, F, c or C is escaped: `<lab:\case9>` takes `case3`. A
  directory named like a template whose pattern isn't one (`<run:*9>`,
  a `*` with nothing to repeat) is a plain directory, and makerfs says
  so.
- A directory may have several makers, each with the same kind of
  pattern: `(maker:ccc)` makes the names of three lowercase letters,
  `(maker:99)` those of two digits, and `(maker)`, if there is one, the
  rest. Each has its own code and its own version, so an edit to one
  remakes only what it makes. The directory's names are all their lists
  together, and a lookup asks only the maker its name goes to.
  - Two patterns that could fit one name are an error, found when the
    directory is read: which maker makes a name never depends on an
    order. A template's pattern counts too; a `(maker)` and a template
    with no pattern take what's left, as always, and may share a
    directory.
  - A maker lists only what it makes: a name its pattern doesn't fit,
    or that another maker's does, fails its list, and its log says
    which.
  - What `(maker)` makes depends on which makers there are, so it reads
    them (`DIR/(makers)`, a source that's no file): a `(maker:PATTERN)`
    added takes its names, and they're made again by it.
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

- One process runs them all (`PYTHON -P -c "import makerfs;
  makerfs.serve()" STORE`), started at the first production, each
  request a task on one event loop. PYTHON is the `python` setting:
  `python3` on the PATH unless it's set, to a venv's `bin/python`, say,
  so the makers' Python, and what they import, needn't be the machine's
  (or an image's: the grader's makers run on one of its own, which its
  container sees where the host does). makerfs runs it once at the start
  (`--version`, in its log), and won't start if it can't. The library
  itself runs on Python 3.12 and later (tools/typecheck.sh checks it as
  3.12). makerfs and it speak JSON lines on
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
  hold every other request with it. (`read_json(rel)` is `Json`, a
  union the maker narrows; `read_json(rel, dict[str, int])`, or a
  `TypedDict`, is that type, checked as it's read, so a file of the wrong
  shape fails there, saying where. The library has no `Any`: what comes
  from outside, JSON and makerfs's messages, is checked as it runs.)
  The process's directory is an empty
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
- **A Directory** (`makerfs.Directory`) is a maker derived from its
  entries, as a serializer is derived from a type (circe's `derives`,
  serde's `#[derive]`): each method marked `@entry` is a name it makes,
  and the type it's declared to return is what that name is: a `File`
  (its contents), a `Link` or a `Directory`, or what's taken as one:
  `str` or `bytes`, a `File` of it; `int`, `float` or `bool`, a `File` of
  it as text (`def cores(self) -> int`, a file `cores` holding `4`);
  `Path`, a directory the method wrote itself, at `self.at(NAME)`. That's
  `makerfs.Entry`, and `@entry` takes only a method that returns one, so
  the type checker catches `-> list[int]`. A `Directory` entry is a
  directory of its entries, written whole as part of this one (a nested
  record: `def stats(self) -> Stats`, made with `Stats(self.req, ...)`,
  in the same `maker.py`, where the maker is the Directory no other
  returns). So `list()` is
  its entries (`NAME@`, `NAME/`), `produce(NAME)` calls one and writes
  what it returns, and what's listed and what's made can't disagree. An
  entry with no declared type, or one not these, fails the maker when
  it's loaded (in its version's log); a value not its type fails that
  production. The template variables it declares (`team: MountPath`)
  are set on it, as a dataclass's fields; one not given (`names()`,
  asked a level up) isn't set. The teams example's makers are
  Directories (see The mental model, for why).

## The mental model

### What a path means: a lazy program

The tree is an object graph, read lazily:

| makerfs | in a program |
|---|---|
| a path, `teams/red/runs/000/outcome` | field access, `teams("red").runs("000").outcome` |
| a file people write | a stored field |
| a made file | a `lazy val` (Python's `@cached_property`) |
| a template, `<team>` | a class; its instances, a `Map[String, Team]` |
| a template's variables (`team`, `n`) | constructor parameters, the outer ones in scope, as in an inner class |
| `names()` | the map's keys |
| `mkdir runs/007` | a key put in, by a constructor that checks it (`<run:999>`, a key's type) |
| `(maker:ccc)`, `(maker:99)`, `(maker)` | a `match` on the name, `(maker)` its `case _` |
| a link (`first@`) | a reference to another object |
| `version()` | Java's `serialVersionUID`: a new one, and what's kept is stale |

Its types are algebraic data types. A directory is a collection of
entries, and each entry is a value of a sum type: its name says which
variant (which maker, or template, makes it), and its contents are the
variant's constructor's arguments, its fields (as a case class's
constructor parameters are its fields), lazy ones.

```scala
enum Entry:                   // an entry of runs/
  case Ccc(...)               // (maker:ccc)
  case TwoDigits(...)         // (maker:99)
  case Other(...)             // (maker): the rest
type Dir = Map[Name, Entry]
```

Overlapping patterns being an error is what makes it a sum: a name is
one variant, never two, and never by an order. A pattern is its key's
type, and makes the collection what it is:

| pattern | key | collection |
|---|---|---|
| `<run:999>` | a bounded index | a sparse vector (`mkdir 000`, `007`) |
| `<run:9+>` | an index | a list, filled densely |
| `<team:c+>`, `<commit:f+>` | a string of one shape | a map |
| none | any string | a map |

JSON Schema says the same of an object: `patternProperties`, a schema
per pattern of its keys, and `additionalProperties`, one for the rest,
as `(maker:PATTERN)` and `(maker)`. There, a key two patterns match
must meet both schemas (their intersection); here it's an error, so
the variants stay apart.

The model shows a limit: a directory has many makers but one template,
so its instances are one variant. Templates with disjoint patterns,
several to a directory (`runs/<run:999>/`, a numbered run, beside
`runs/<tag:c+>/`, a named one), each its own fields and `names()`,
`mkdir` picking by the name, would be the sum the model says it is. An
open question.

But the world changes, and a `lazy val` is evaluated once. So:

- **The meaning.** A path's value is what a lazy, pure program would
  compute from the tree and the clocks, now: call-by-need over a world
  that changes. In functional reactive programming's terms, a source is
  a *behavior* (a value over time) and a clock an *event stream*; a
  product is a behavior derived from them, pulled when it's read.
- **The implementation.** Dependency tracking only avoids evaluating
  again what can't have changed. Its contract is *from-scratch
  consistency*, as in incremental computation (Adapton, Salsa): what
  the store holds is what a fresh evaluation, from an empty store,
  would give.

A tree that names its inputs needs little tracking. The grader's runs
are at `runs/<student>/<commit>/<override>/<test>/<hash>`: a commit and
a hash never change, so what's below them is a pure function of its
path, made once and never stale. What changes there over time is little:
which courses, projects and students there are, which commits a student
has (the server, through clocks), and the makers' code. That's what
tracking is for. So the rule for makers: key what's made by what it's
made from (a commit, a content hash), and its subtree never changes.

Where makerfs isn't from-scratch consistent, on purpose:

- **Nondeterminism.** A flaky test gives two answers to one question.
  The first one made is the one kept, as a `lazy val` is evaluated once:
  the store is the record, not just a cache. For a grader that's what's
  wanted: a run of a commit doesn't change by itself.
- **Versions.** A maker edited with its version kept asserts that it
  computes the same function; makerfs can't check that, and keeps what
  the old code made. Consistent, then, up to what the versions assert.
- **The outside world, without a clock** (see Prototype limits): a read
  makerfs doesn't see, as `unsafePerformIO` is to a monad.

Pruning (`--prune`) is garbage collection: what no path reaches goes.

### What a maker is: a monadic build task

*Build Systems à la Carte* (Mokhov, Mitchell and Peyton Jones, ICFP
2018) models a build task as code that gets its inputs only through a
`fetch :: k -> f v`, for some context `f`: an *Applicative* if a task's
inputs are known before it runs (Make), a *Monad* if what it reads next
may depend on what it read (Shake, Excel). A maker is monadic: its
`list()` decides what names there are, and its `produce()` reads what
its reads point it to. `req` is its `fetch`, the makerfs monad (Shake's
`Action`):

- a *Reader* of a consistent snapshot (the request's transaction, its
  view);
- a *Writer* of what it reads (its read set: its dependencies);
- *failure* (and an opinion, happy or sad, which is a result, not one);
- controlled *IO*: programs (`req.run`), a scratch space, what it says.

Python enforces no monad, so makerfs keeps a maker in it two ways:

- **`req` as a capability**, passed explicitly: nothing reads, runs or
  says anything for a request unless it's given `req` (see The maker
  protocol). The process's directory is an empty one outside the
  mount, so a relative `open()` finds nothing rather than something
  unrecorded.
- **Tracing.** A program `req.run` starts in a view is in the monad
  without knowing it: every read it makes through FUSE is recorded.
  That's the other family of build systems, which trace what a command
  touches instead of being told: tup (with FUSE too) and Mitchell's
  Rattle. makerfs has both: a monad for makers' code, tracing for the
  programs they run. (One run in a product reads the product, once: its
  own reads aren't traced.)

In the paper's terms, makerfs is:

| | makerfs | as |
|---|---|---|
| dependencies | dynamic (monadic) | Shake, Excel |
| scheduler | suspending: a production waits on what it reads, made on demand | Shake |
| rebuilder | verifying traces: each read's version, not its value | Shake |
| early cutoff | yes: the same bytes again change nothing | Shake |

Shake, then, plus what a file system brings: transactions (each request
reads one consistent snapshot), tracing for free, a tree anyone can
browse, and history (see The store as files, history as snapshots).

## Persistence

The store outlives the mount. The next run over the same tree, with the
same store, starts from what the last one knew.

- **The state.** The store's files (see "The store as files, history as
  snapshots") record every unit: what it is (a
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
  too, at the next mount: the state records that it no longer matches.
- **Products.** A product lives at its path in the mount, under
  `STORE/products/` (`inner/` for one in another product, so no product's
  files are another's; `lists/` for a directory's listing, what its maker
  or its template's instances last listed). One made again that changed
  is swapped in at once (`renameat2`, `RENAME_EXCHANGE`), the one it
  replaced held in `STORE/held/`, and its swap in an intent log
  (`STORE/swaps`) first. The state is saved at most a second after a
  change, and at unmount, as a batch: its files written anew, renamed
  over the old, then the store synced. That save is the checkpoint, as
  LFS writes the data before the inode map that names it, and a start
  undoes each swap no save covered, the latest first (shadow paging: the
  old page freed once the new one's pointer is on disk). So a crash, of
  makerfs or of the machine, loses at most the last second's work, and
  never leaves the state pointing at the wrong bytes, or at bytes that
  never reached the disk. `STORE/made` (the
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
  and the next save is the pruned state; a dropped unit's production log is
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
keeps: `src/filestore.rs`. Each directory's units are written as files
at their paths, beside the products and lists:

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
- `units/DIR/(units)`: DIR's units' lines (a line a unit, its name
  first); `units/(state)`: the clock, seq and tree.
- Each save's batch rewrites the files it changes (written beside, renamed
  over), then syncs the store: the state on disk is a save's, all of it.
- A product's swap holds the one it replaced in `held/N` till a save covers
  it; a start undoes each swap no save covered, the latest first (shadow
  paging), so each product is as the state on disk has it.
- No cache: the store's all on disk (ZFS compresses; a sparse file's holes
  cost nothing).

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
ZFS's dedup (identical products stored once) costs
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
  template or a maker made by hand while mounted, not through the
  mount, is only seen by what looks the directory up afterwards (and
  by `(maker)`'s productions at the next mount: see `DIR/(makers)`).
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
- **`src/persist.rs`** reads and writes the state, and fingerprints
  sources. Restoring needs only `Core::restore`: the core's state is
  plain data.

Proved so far (`tools/verus-prove.sh`): **a version is never reused.**
Every version anywhere, a unit's or one a read recorded, is `ABSENT` or
one the clock has given out, and every version a change gets is one more
than the clock was. So a unit that changes gets a version no read has
recorded, and whatever read the old one is stale: a change is never
mistaken for none. Every function that changes the core keeps the
invariant (`Core::inv`), and each one that gives out a version
(`add_source`, `source_changed`, `commit`, `fail`, `abort`, `forget`)
ensures it's newer than everything before. `forget` has a product made
again whatever it read, as `--retry-failed` does with each failure kept.
After it, it's proved, nothing found fresh before is taken as fresh
without being checked again; and a failure forgotten gets a new version, so
what read the failure is made again even if the product comes out as it
was before it failed. `ABSENT` is reused on purpose: absent then and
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
