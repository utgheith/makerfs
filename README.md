# makerfs

[![check](https://github.com/utgheith/makerfs/actions/workflows/check.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/check.yml)
[![verify](https://github.com/utgheith/makerfs/actions/workflows/verify.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/verify.yml)
[![e2e](https://github.com/utgheith/makerfs/actions/workflows/e2e.yml/badge.svg)](https://github.com/utgheith/makerfs/actions/workflows/e2e.yml)

Files made on demand, and made again when what they were made from changes.

A directory with a `(maker)/` in it has files that a program of yours makes, when someone opens them. makerfs
records what that program reads, and what the programs it runs read. When any of it changes, the file is made again the next time
it's opened. Nothing is declared, and nothing is made that isn't asked for.

```
make                                          # needs Rust; Linux on x86_64
cp -r example /tmp/example && cd /tmp/example
~/makerfs/target/release/makerfs . -- cat count/names.txt
~/makerfs/tools/mdeps . count/names.txt       # what it was made from
```

`makerfs [--trace] TREE -- CMD [ARG...]` runs CMD, with TREE made as CMD, and everything it starts, reads it. `--trace` says what's
made. CMD can be a shell. Outside makerfs, the same files are there, as they were last made.

[demo/c](demo/c) builds and checks a C program: it finds the headers by itself.

[DESIGN.md](DESIGN.md) says how it works, and why. The [grader](https://github.com/utgheith/grader) is a program built on it.

A second makerfs on the same TREE waits till the first one ends, so a shell left open under makerfs holds up the rest.

> Don't delete `TREE/.makerfs` without the products: what's left would [never be made again](DESIGN.md#whats-kept).

## A maker in any language

`count/(maker)/make` makes everything in `count/`. It's run in `count/`, as `(maker)/make NAME`, and writes the file to `$OUT`:

```sh
#!/bin/sh
wc -l < "../inputs/$1" > "$OUT"
```

It exits with 0 if the file's made, 2 if there's no such name, and anything else if it failed: whoever
asked gets an I/O error. What it says on stdout or stderr is shown.

## A maker in Python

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

- **It's loaded once,** then forked for each product, so it starts in no time, and nothing is kept from one product to the next.
- **What it reads as it loads counts** for everything it makes.
- **What makers share goes in `TREE/lib`,** which they can import from. It's in the tree, so a change to it is a change to what
  they read.
- **`(maker)/version`, if there is one, stands for the maker's code.** What's made then depends on that file, not on the code: so a
  comment doesn't have everything made again. Change it when what's made would change.
- **Opens wait.** A product is made when it's opened, so a loop of opens makes one at a time. To have many made at once, open
  them from threads, as [example/total](example/total/(maker)/maker.py) does.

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
own path, and so is where the link points. A link can be in a product.

## Reads that aren't recorded

`TREE/.makerfs/unrecorded/PATH` is `TREE/PATH`, made if need be, but not recorded. It's
for what can't change the result: a commit, read from a clone, is the same whatever else the
clone gets later. Being a path, it works for any program,
but not from a directory changed into: that's known by its real path.

## The world outside

Only what's in TREE is watched. For what isn't (a server, the time), use a *clock*: a file that the maker reads, and that you touch when
it's time to look again.

```python
def produce(name: str, out: str) -> None:
    open("../clock/git").close()
    subprocess.run(["git", "ls-remote", URL], check=True, stdout=open(out, "w"))
```

If the answer's the same, nothing that read it is made again.

## Measured

`make bench` makes 100 products of `lines/` with a Python maker:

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

## Working on it

| Command | What it does |
|---|---|
| `make test` | the unit tests |
| `make e2e` | the end-to-end tests, then random ones ([fuzz.py](tests/fuzz.py)): `ROUNDS=1000` for more |
| `make verify` | the proof (needs [Verus](https://github.com/verus-lang/verus)) |
| `make bench` | how long things take |
| `make lint`, `make format` | clippy, ruff and mypy; the formatters |
| `make install` | puts `makerfs` and `mdeps` in `PREFIX/bin` |

Pull requests are welcome. One that changes what makerfs does should come with a test in `tests/run.sh`, and with whatever it changes in these
documents. Never commit secrets, or anything about real people: the repository is public.

## License

makerfs is licensed under either of the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), or the MIT license
([LICENSE-MIT](LICENSE-MIT)), at your option. Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion
in makerfs, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
