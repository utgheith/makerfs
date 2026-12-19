# A C program, built by makerfs

People write `src/`, `cases/`, `version` and `flags`. The rest
is made from them, each by a few lines of shell:

| | is made from | by |
|---|---|---|
| `gen/version.h` | `version` | [gen/(maker)/make](<gen/(maker)/make>) |
| `obj/X.o` | `src/X.c`, what it includes, and `flags` | [obj/(maker)/make](<obj/(maker)/make>) |
| `bin/hello` | all of `obj/` | [bin/(maker)/make](<bin/(maker)/make>) |
| `check/CASE` | `bin/hello`, `cases/CASE.in` and `cases/CASE.out` | [check/(maker)/make](<check/(maker)/make>) |

Nothing says which headers a source includes, or that `gen/version.h` has to be there first: gcc opens
them, and makerfs sees it.

## Try it

It needs gcc, and makerfs built (`cargo build --release`). From the top of makerfs's checkout, on a copy:

```
PATH=$PWD/target/release:$PWD/tools:$PATH
cp -r demo/c /tmp/c-demo && cd /tmp/c-demo
makerfs --trace . -- grep -r . check --exclude-dir='(maker)'
```

That reads every check, so all that's needed for them is made. `--trace` says what. The same command again makes nothing.
Now change something, and run it again:

| Change | What's made again |
|---|---|
| `echo '// a comment' >> src/greet.c` | `greet.o`, which comes out the same: so nothing else |
| `echo 1.1 > version` | `version.h`, `main.o`, `hello` and the checks; not `greet.o` |
| `sed -i s/Hello/Hi/ src/greet.h` | both objects. `main.o` comes out the same, but `greet.o` doesn't: so `hello` and the checks, and one now fails |
| `echo 'int more;' > src/more.c` | its object, `hello`, which takes all there are, and the checks |
| `echo -O0 > flags` | all the objects, and what's made from them |

Other things to try:

```
makerfs . -- bin/hello --version    # made, if it has to be, then run
mdeps . obj/main.o                  # what it was made from; (none): looked for, and not there
mdeps --up . version                # what's made from that
```

## What to notice

- **A maker exits with 2 for a name it doesn't make.** gcc looks for `-lc` in `bin/`, for one, and is told there's no such file.
- **`-iquote ../gen`, not `-I`,** so `<stdio.h>` isn't looked for in `gen/`.
- **`bin/(maker)/make` reads the objects all at once,** so they're compiled at the same time. gcc alone would open them one by
  one.
- **The system's headers, and gcc, aren't in the tree:** after a new gcc, change `flags`, or have the makers read a file
  that says which it is.
