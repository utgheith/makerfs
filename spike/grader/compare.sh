#!/bin/bash
# grader/compare.sh [GRADER]: runs the grader as it is (GRADER, by default
# ~/src/grader: its makerfs built, in release) and as rewritten here
# (template/), on the grader's made-up test data; and
# compares all they make, and how much, at first and after each change.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
G=$(cd "${1:-$HOME/src/grader}" && pwd)
S=$here/../../target/release/makerfs
cargo build --release --quiet --manifest-path "$here/../../Cargo.toml"
t=$(mktemp -d)
mnt=$t/ws/mount
trap 'cd /; fusermount3 -u -q "$mnt"; rm -rf "$t"' EXIT
cp -r "$G/test/remotes/(maker)" "$t/server"
data=$t/server/data
cp -r "$here/template" "$t/new"
mkdir -p "$t/box/os101" "$t/box/web201" "$t/old/remotes" "$t/ws" "$t/new/clock"
cp -r "$G/template" "$t/old/grader"
ln -s "$t/old" "$t/ws/tree"
touch "$t"/new/clock/{git,dropbox,toolchain}
for c in alice bob; do echo "ssh-ed25519 AAAA$c $c@laptop" > "$t/box/os101/$c.pub"; done
echo "$t/box" | tee "$t/old/grader/dropbox" > "$t/new/dropbox"
# (today's has its stand-in server in the mount)
echo remotes/courses_config > "$t/old/grader/registry"
echo "file://$t/old/remotes/courses_config" > "$t/new/registry"
push() { python3 "$here/remotes.py" "$data" "$t/old/remotes"; }
push
export MAKERFS_LOG=$t/log
: > "$t/log"
py=$G/.venv/bin/python
[ -x "$py" ] || py=python3
"$G/makerfs/target/release/makerfs" --python "$py" "$t/ws" 2> "$t/err" &
for _ in $(seq 50); do mountpoint -q "$mnt" && break; sleep 0.1; done
mountpoint -q "$mnt" || { cat "$t/err"; exit 1; }
differ=0
both() { # WHAT: what's been done
    local a b c d
    : > "$t/log"
    a=$(date +%s%N)
    python3 "$here/manifest.py" "$mnt/grader" > "$t/old.txt"
    b=$(date +%s%N)
    "$S" "$t/new" -- python3 "$here/manifest.py" "$t/new" > "$t/new.txt" 2> "$t/new.err" || true
    c=$(date +%s%N)
    if cmp -s "$t/old.txt" "$t/new.txt"; then d="all $(wc -l < "$t/new.txt") the same"; else
        d="DIFFERENT"; diff "$t/old.txt" "$t/new.txt" | head | cut -c1-200; cat "$t/new.err"; differ=1; fi
    printf '%-34s %4d made %5d ms   %4d made %5d ms   %s\n' "$1" "$(grep -c ' produce ' "$t/log")" $(((b - a) / 1000000)) \
        "$(sed -n 's/^makerfs: made \([0-9]*\) .*/\1/p' "$t/new.err")" $(((c - b) / 1000000)) "$d"
}
tests() { # [N]: the grader's own runner, each test's runs 0 to N-1
    local a b c d n=${1:-1}
    : > "$t/log"
    runner='import sys; from pathlib import Path; from types import ModuleType
here = Path(sys.argv[1]); m = ModuleType("r"); m.__file__ = str(here / "runner.py")
exec((here / "runner.py").read_text(), m.__dict__)
for name, results in m.run(here, int(sys.argv[2])):
    print(name, *m.report(results), *m.errors(results), sep="\n")'
    p1=courses/os101/projects/p1
    a=$(date +%s%N)
    python3 -P -c "$runner" "$mnt/grader/$p1" "$n" > "$t/old.txt"
    b=$(date +%s%N)
    "$S" --trace "$t/new" -- python3 -P -c "$runner" "$t/new/$p1" "$n" > "$t/new.txt" 2> "$t/new.err" || true
    c=$(date +%s%N)
    python3 "$here/manifest.py" "$mnt/grader" runs >> "$t/old.txt"
    "$S" "$t/new" -- python3 "$here/manifest.py" "$t/new" runs >> "$t/new.txt" 2>> "$t/new.err" || true
    if cmp -s "$t/old.txt" "$t/new.txt"; then d="all $(wc -l < "$t/new.txt") the same"; else
        d="DIFFERENT"; diff "$t/old.txt" "$t/new.txt" | head | cut -c1-200; tail -5 "$t/new.err"; differ=1; fi
    printf '%-34s %4d run  %5d ms   %4d run  %5d ms   %s\n' "  its tests run" "$(grep -c ' produce result$' "$t/log")" \
        $(((b - a) / 1000000)) "$(grep -c '^makerfs: make .*/result$' "$t/new.err" || true)" $(((c - b) / 1000000)) "$d"
}
tick() { touch "$mnt/.clock/$1" "$t/new/clock/$1"; }
printf '%-34s %-20s   %-20s\n' "" today rewritten
both "at first"
both "nothing changed"
tests
tests
tests 2
d=$data/os101_p1_alice/@2026-09-21T12:00:00Z
cp -r "$data/os101_p1_alice/@2026-09-20T12:00:00Z" "$d"
echo alice v4 > "$d/code.c"
push
both "alice pushed, not asked yet"
tick git
both "  the server asked"
tests
echo "ssh-ed25519 AAAAcarol carol@laptop" > "$t/box/os101/carol.pub"
tick dropbox
both "carol enrolled"
tests
sed -i 's/"alice": 2/"alice": 2, "bob": 3/' "$data/courses_config/courses.json"
push
tick git
both "an extension for bob"
tests
echo "t9's" > "$data/os101_p1__override/t9.t"
push
tick git
both "a file in the override"
tests
echo "# a comment" >> "$t/new/lib/common.py"
echo "# a comment" >> "$mnt/grader/courses/<course>/projects/<project>/runs/<student>/<commit>/<override>/<test>/<hash>/<n>/(maker)/maker.py"
both "a comment in a maker"
tests
rm "$t/box/os101/bob.pub"
tick dropbox
both "bob dropped"
tests
tick git
both "the server asked, nothing new"
exit $differ
