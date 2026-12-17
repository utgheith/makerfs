#!/bin/bash
# End-to-end: mounts a copy of example/ and checks what's produced, when,
# within a run and across runs.
# Usage: tests/run.sh (after cargo build)
set -u
for t in python3; do
  command -v $t > /dev/null || { echo "tests/run.sh needs $t (the example's makers use it)"; exit 1; }
done
here=$(cd "$(dirname "$0")/.." && pwd)
work="$here/target/test-work"
# (the workspace, and so its mount, is outside the repository: an editor
# open on it would list every directory in it, which runs makers and
# throws the counts off)
ws="${TMPDIR:-/tmp}/makerfs-test-$(id -u)"
mnt="$ws/mount"
st="$ws/store"
fusermount3 -u -q "$mnt" 2>/dev/null
rm -rf "$work" "$ws"
mkdir -p "$work" "$ws"
cp -r "$here/example" "$work/tree"
# (its tree: a link to it)
ln -s "$work/tree" "$ws/tree"
export MAKERFS_LOG="$work/log"
: > "$MAKERFS_LOG"
# (makerfs's log, the workspace's: what it says goes there)
: > "$ws/log"
ln -s "$ws/log" "$work/fs.err"

failed=0
# (a mount that didn't come up: every check after it would fail, for that
# alone, so it's the one failure said, with why, from makerfs's logs, and
# the tests stop)
unmountable() { # the mount, makerfs's logs
  local m=$1; shift
  echo "FAIL makerfs didn't mount $m: stopping here"
  local why
  why=$(cat "$@" 2>/dev/null | grep -A1 "^makerfs: mounting .*failed\|^makerfs: .*mount failed" | tail -2)
  [ -n "$why" ] || why=$(cat "$@" 2>/dev/null | tail -5)
  # shellcheck disable=SC2001
  echo "$why" | sed 's/^/     /'
  kill -TERM "$fs" 2>/dev/null
  exit 1
}
mounted() { # makerfs's flags
  "$here/target/debug/makerfs" "$@" "$ws" 2>> "$work/fs.err" &
  fs=$!
  for _ in $(seq 50); do mountpoint -q "$mnt" && break; sleep 0.1; done
  mountpoint -q "$mnt" || unmountable "$mnt" "$work/fs.err"
  cd "$mnt" || exit 1
}
unmounted() {
  cd "$here"
  kill -TERM $fs; wait $fs
  mountpoint -q "$mnt" && { echo "FAIL still mounted"; fusermount3 -u "$mnt"; failed=1; }
}
mounted

check() { # name, expected, actual
  if [ "$2" == "$3" ]; then echo "ok   $1"
  else echo "FAIL $1"; echo "     expected: $(printf %q "$2")"; echo "     actual:   $(printf %q "$3")"; failed=1; fi
}
# (check, of what the store's state says: the command, after the name and
# expected, run again till it says it, for up to 20s. The state's written
# at most a second after a change, but a busy machine, CI's, can be later)
eventually() { # name, expected, command...
  local name=$1 want=$2 got i
  shift 2
  for i in $(seq 40); do
    got=$("$@" 2> /dev/null)
    [ "$got" == "$want" ] && break
    sleep 0.5
  done
  # (still not: once more, its errors shown)
  [ "$got" == "$want" ] || got=$("$@")
  check "$name" "$want" "$got"
}
# (what mdeps says of a product, its lines' tree drawing dropped)
deps_of() { "$here/tools/mdeps" "$@" | sed 's/^[^a-z!]*//' | words; }
# (the names mtree draws below a directory)
tree_names() { "$here/tools/mtree" "$ws" "$1" | sed -n 's/^.── \([a-z]*\) .*/\1/p' | words; }
runs() { grep -cx "$1" "$MAKERFS_LOG"; }
# (a maker's version() made to say $2, through the mount: written in place)
versioned() { python3 -c '
import re, sys
p, v = sys.argv[1], sys.argv[2]
t = open(p).read()
open(p, "w").write(re.sub(r"(def version\(cls\)[^\n]*\n(?:[ ]*#[^\n]*\n)*[ ]*return ).*", r"\g<1>" + v, t, count=1))
' "$1" "$2"; }
words() { tr '\n' ' ' | sed 's/ $//'; }

echo "# one workspace, one makerfs"
"$here/target/debug/makerfs" "$ws" > "$work/second.out" 2>&1; second=$?
check "a second makerfs on a workspace in use is refused" "2 in use by another makerfs (pid $fs)" \
  "$second $(grep -o "in use by another makerfs (pid [0-9]*)" "$work/fs.err")"
check "  and the first goes on serving" "yes" "$(mountpoint -q "$mnt" && [ -e "$mnt/.status" ] && echo yes)"

ls -l --color=always greetings > /dev/null
check "a stat makes nothing (ls -l --color)" 0 "$(runs 'greetings produce alice.txt')"
check "  a name not made yet: empty, of 1970" "0 0" "$(stat -c '%s %Y' greetings/alice.txt)"
check "  one the list hasn't isn't there" "No such file or directory" "$(stat greetings/carol.txt 2>&1 | sed 's/.*: //')"
check "  and isn't made" 0 "$(runs 'greetings produce carol.txt')"
check "produced on first read" "hello, alice" "$(cat greetings/alice.txt)"
check "  by one run" 1 "$(runs 'greetings produce alice.txt')"
check "  made, it's what it is" 13 "$(stat -c %s greetings/alice.txt)"
cat greetings/alice.txt > /dev/null
check "not produced again while fresh" 1 "$(runs 'greetings produce alice.txt')"
check "the maker lists its names" "(maker) alice.txt bob.txt" "$(ls greetings | tr '\n' ' ' | sed 's/ $//')"
check "a name the maker doesn't make" "No such file or directory" "$(cat greetings/carol.txt 2>&1 | sed 's/.*: //')"

echo hi > inputs/greeting.txt
check "a source changed: produced again" "hi, alice" "$(cat greetings/alice.txt)"
check "  by a second run" 2 "$(runs 'greetings produce alice.txt')"

check "a product of products" "hi, alice
hi, bob" "$(cat summary/all.txt)"
check "shouted" "HI, ALICE" "$(cat shout/alice.txt)"

printf 'alice\nbob\ncarol\n' > inputs/names.txt
check "a new name in the list" "hi, alice
hi, bob
hi, carol" "$(cat summary/all.txt)"
cat shout/alice.txt > /dev/null
check "early cutoff: alice's greeting made again ..." 3 "$(runs 'greetings produce alice.txt')"
check "  ... the same, so its shout isn't" 1 "$(runs 'shout produce alice.txt')"

mkdir -p "deps/(maker)" depsin; echo one > depsin/in
cat > "$work/deps.py" <<EOS
import makerfs


class Deps(makerfs.Maker):
    async def list(self):
        return ["a", "b"]

    async def produce(self, name):
        of = {"a": "../depsin/in", "b": "a"}[name]
        self.req.out(name).write_text(await self.req.read_text(of))
EOS
cp "$work/deps.py" "deps/(maker)/maker.py"
cat deps/b > /dev/null
# (the state's written at most a second after)
eventually "mdeps prints what a product was made from (a maker's version, then its files)" "deps/b deps/a deps/(maker) version: its files deps/(maker)/maker.py deps/(makers) depsin/in deps/(maker) version: its files  (above) deps/(makers)" \
  deps_of "$ws" deps/b
echo two > depsin/in
out_of_date() { "$here/tools/mdeps" "$ws" deps/b | grep -o '! .*' | sort -u | words; }
eventually "  and what's out of date" "! deps/a ! deps/b ! depsin/in" out_of_date
check "  and, --up, what's made from a source" "depsin/in ! deps/a ! deps/b" \
  "$("$here/tools/mdeps" --up "$ws" depsin/in | sed 's/^[^a-z!]*//' | words)"

check "a cycle fails" "Input/output error" "$(cat loop/x 2>&1 | sed 's/.*: //')"
check "  and is a deadlock inside" 1 "$(grep -rh 'Resource deadlock avoided' "$st/production_logs" | wc -l)"
cat loop/x > /dev/null 2>&1
check "  a failure isn't retried until a read changes" 1 "$(runs 'loop produce x')"
drawn() { "$here/tools/mtree" "$ws" deps | sed -n 1,3p | words | tr -s ' '; }
eventually "mtree draws a store's products, under their directories" "deps/ ├── a made └── b made" drawn
failed_x() { "$here/tools/mtree" "$ws" loop | grep -o 'x  failed' | tr -s ' '; }
eventually "  with their status" "x failed" failed_x
check "  and, -s, their sizes" 1 "$("$here/tools/mtree" -s "$ws" deps | grep -c '^\[ *[0-9.]*[BKMG]\]  deps/')"

check "a maker made by a maker" "leaf from the inner maker" "$(cat nested/sub/leaf.txt)"

# (the kernel refuses it first: products have no write permission)
check "products are read-only" "Permission denied" "$(echo x 2>&1 > greetings/alice.txt | sed 's/.*: //')"
refused() { "$@" 2>&1 < /dev/null | grep -oE 'Permission denied|Operation not permitted|Read-only file system' | head -1; }
check "  not removed" "Read-only file system" "$(refused rm -f greetings/alice.txt)"
check "  nor renamed, or renamed over" "Read-only file system Read-only file system" \
  "$(refused mv greetings/alice.txt inputs/a) $(refused python3 -c 'import os; os.rename("inputs/greeting.txt", "greetings/alice.txt")')"
check "  nor truncated" "Permission denied" "$(refused truncate -s 0 greetings/alice.txt)"
check "  nor touched, or its mode changed" "Permission denied Permission denied" \
  "$(refused touch greetings/alice.txt) $(refused chmod 666 greetings/alice.txt)"
check "  and access(2) says so" "no yes yes" "$([ -w greetings/alice.txt ] && echo yes || echo no) $([ -r greetings/alice.txt ] && echo yes) $([ -w inputs/greeting.txt ] && echo yes)"
check "  its bytes as they were" "hi, alice" "$(cat greetings/alice.txt)"

# (where paths are is kept, from one request to the next: each of these
# reads a path, changes what it goes through, and reads it again, at once)
gone() { cat "$1" 2>&1 | sed 's/.*: //'; }
mkdir kept
cat > "$work/kept.py" <<EOS
import makerfs


class Kept(makerfs.Maker):
    async def list(self):
        return (await self.req.read_text("../keptin/names")).split()

    async def produce(self, name):
        what = (await self.req.read_text("../keptin/what")).strip()
        await self.req.clock("kept")
        out = self.req.out(name.rstrip("/"))
        if what == "dir":
            out.mkdir()
            (out / "f").write_text("in a directory\\n")
        else:
            out.write_text(what + "\\n")
EOS
mkdir keptin "kept/(maker)"; echo "a b" > keptin/names; echo one > keptin/what
cp "$work/kept.py" "kept/(maker)/maker.py"
check "a path kept: a product" "one one" "$(echo $(cat kept/a kept/a))"
echo two > keptin/what
check "  made again, elsewhere in the store" "two" "$(cat kept/a)"
check "  its size too" "4" "$(echo four > keptin/what; stat -c %s kept/a > /dev/null; cat kept/a > /dev/null; echo six > keptin/what; cat kept/a > /dev/null; stat -c %s kept/a)"
echo dir > keptin/what; cat kept/a > /dev/null 2>&1
check "  now a directory" "in a directory" "$(cat kept/a/f)"
touch .clock/kept
check "  its clock refreshed" "in a directory" "$(cat kept/a/f)"
echo three > keptin/what
cat kept/a/f > /dev/null 2>&1
check "  a file again" "three Not a directory" "$(cat kept/a) $(gone kept/a/f)"
echo b > keptin/names
check "  not listed any more" "No such file or directory" "$(gone kept/a)"
echo "a b" > keptin/names
check "  and listed again" "three" "$(cat kept/a)"
cat keptin/what > /dev/null
check "  a maker's read of one is recorded" "three" "$(cat kept/b)"
echo four > keptin/what
check "    so a change is seen" "four" "$(cat kept/b)"
echo three > keptin/what
mv kept kept2
check "  its directory renamed" "No such file or directory three" "$(gone kept/a) $(cat kept2/a)"
mv kept2 kept
sed -i 's/what + /"new " + what + /' "kept/(maker)/maker.py"
check "  its maker edited" "new three" "$(cat kept/a)"
rm -r "kept/(maker)"
check "  its maker gone" "No such file or directory" "$(gone kept/a)"
echo people > kept/a
check "  a file of people's in its place" "people" "$(cat kept/a)"
rm kept/a; mkdir kept/a; echo below > kept/a/f
check "  and a directory in that one's" "below Is a directory" "$(cat kept/a/f) $(gone kept/a)"
rm -r kept keptin
check "  all of it gone" "No such file or directory" "$(gone kept/a/f)"

echo "# edited" >> "greetings/(maker)/maker.py"
cat greetings/alice.txt > /dev/null
check "editing the maker makes its products stale" 4 "$(runs 'greetings produce alice.txt')"
echo "stuff" > "greetings/(maker)/.gdb_history"
cat greetings/alice.txt > /dev/null
check "  but not its ignored files" 4 "$(runs 'greetings produce alice.txt')"

cat slow/it.txt > "$work/a" & a=$!; cat slow/it.txt > "$work/b" & b=$!
sleep 0.5
check "mtop shows what's being made, and how many wait on it" "2 taking a second: slow/it.txt" \
  "$("$here/tools/mtop" --once .. | grep 'slow/it.txt' | awk '{$1 = $2 = ""; print}' | sed 's/^ *//; s/  */ /g')"
wait $a $b
check "  and nothing, once it's made" "" "$("$here/tools/mtop" --once .. | tail -n +4)"
# (mstat: since mounted, then a line an interval)
check "mstat prints a header and a line, since mounted" "2" "$("$here/tools/mstat" .. | wc -l)"
check "  with an interval and a count, a line each" "3" "$("$here/tools/mstat" .. 0.1 2 | wc -l)"
counted() {
  sed -n 1p .status | python3 -c 'import json, sys
c = json.load(sys.stdin)["counts"]
print(" ".join(k for k in ("read_bytes", "hits", "made", "changed") if c[k] > 0), c["ops"]["lookup"][0] > 0)'
}
check "  from what makerfs counts: bytes read, products found and made" "read_bytes hits made changed True" "$(counted)"
# (what's asked in the interval, counted in its line: req/s, the 1st)
( sleep 0.3; ls greetings > /dev/null; cat greetings/alice.txt > /dev/null ) & asker=$!
check "  an interval's line, what was in it" "yes" \
  "$("$here/tools/mstat" -y .. 1 1 | awk 'NR == 2 {print ($1 > 0 ? "yes" : $0)}')"
wait $asker
mkdir -p "$work/tree/queue/(maker)"
cat > "$work/tree/queue/(maker)/maker.py" <<EOS
import makerfs


class Queue(makerfs.Maker):
    async def list(self):
        return ["a", "b", "c"]

    async def produce(self, name):
        if name == "c":
            await self.req.read_text("a")
        else:
            await self.req.run(["sleep", "1"], cwd=self.req.scratch(), limit=makerfs.limit("queue", 1))
        self.req.out(name).write_text("done\\n")
EOS
cat queue/c > "$work/c" & c_=$!; sleep 0.3; cat queue/b > "$work/b" & b=$!
sleep 0.4
check "  what's blocked, on a production or for its turn, is only counted" "1 working, 2 blocked queue/a" \
  "$("$here/tools/mtop" --once .. | sed -n '1s/.*\([0-9] working, [0-9] blocked\).*/\1/p; 4,$s/.* //p' | paste -sd' ')"
wait $c_
sleep 0.2
check "  until it has its turn" "1 working, 0 blocked queue/b" \
  "$("$here/tools/mtop" --once .. | sed -n '1s/.*\([0-9] working, [0-9] blocked\).*/\1/p; 4,$s/.* //p' | paste -sd' ')"
wait $b
hits() { "$here/tools/mtop" --once .. | sed -n '2s/; since.*//p'; }
sleep 5.2; cat slow/it.txt > /dev/null
found=$(hits)
check "mtop's hit ratio, a burst of its own: all found" 1 "$(grep -c '^hits 100.0% ([1-9][0-9]* found, 0 made)$' <<< "$found")"
cat slow/it.txt slow/it.txt > /dev/null
check "  each counted once" "$found" "$(hits)"
echo "# edited" >> "queue/(maker)/maker.py"
cat queue/a > /dev/null
check "  and what's made isn't a hit" 1 "$(hits | grep -c ' [1-9][0-9]* made)$')"
rm -r "$work/tree/queue"
check "concurrent readers share one production" "1 done done" "$(runs 'slow produce it.txt') $(cat "$work/a") $(cat "$work/b")"
check "a production is announced where makerfs runs" 1 "$(grep -c 'makerfs: \[[0-9]*\] making slow/it.txt$' "$work/fs.err")"
check "  and what its maker says, as it says it" 1 "$(grep -c 'makerfs: \[[0-9]*\]   taking a second$' "$work/fs.err")"
check "  which its log keeps too, at its path, saying whose it is, and when" "yes 1" \
  "$(head -1 "$st/production_logs/slow/it.txt.log" | grep -qE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3} making slow/it.txt$' && echo yes) $(grep -cE '^[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{3} taking a second$' "$st/production_logs/slow/it.txt.log")"
check "  a production that says nothing keeps no log" "" "$(find "$st/production_logs" -empty)"

echo "# a maker's version"
mkdir -p "$work/tree/ver/(maker)"
cat > "$work/tree/ver/(maker)/maker.py" <<'EOS'
import makerfs


class Ver(makerfs.Maker):
    def label(self):
        return "ver"

    @classmethod
    def version(cls):
        return 1

    async def list(self):
        return ["a", "b"]

    async def produce(self, name):
        self.req.out(name).write_text(name + "\n")
EOS
cat ver/a ver/b > /dev/null
check "a maker with a version: what it makes is made" "1 1" "$(runs 'ver produce a') $(runs 'ver produce b')"
echo "# a comment: the same version" >> "ver/(maker)/maker.py"
cat ver/a ver/b > /dev/null
check "  an edit that keeps its version remakes nothing" "1 1 1" "$(runs 'ver produce a') $(runs 'ver produce b') $(runs 'ver list')"
versioned "ver/(maker)/maker.py" 2
cat ver/a ver/b > /dev/null
check "  a new version remakes what it made" "2 2" "$(runs 'ver produce a') $(runs 'ver produce b')"
ver_maker() { "$here/tools/mdeps" "$ws" ver/a | sed -n 's/^.── //p' | grep '(maker)'; }
eventually "  which mdeps shows" "ver/(maker) version 2" ver_maker
versioned "ver/(maker)/maker.py" '"two"'
check "  a version that isn't a number fails what it makes" "Input/output error" "$(cat ver/a 2>&1 | sed 's/.*: //')"
check "    and its log says why" "1" "$(grep -c "version() is 'two', not a whole number" "$st/production_logs/ver/(version).log")"
rm -r "$work/tree/ver"

echo "# a failed list, read through a name in it"
# (reader/out reads flaky/x, so flaky's list, unrecorded, as a lookup has
# it, but for its failure: then reader/out's failure is tried again once
# the list is made again)
mkdir -p "$work/tree/flaky/(maker)" "$work/tree/reader/(maker)"
cat > "$work/tree/flaky/(maker)/maker.py" <<EOS
import os
import makerfs


class Flaky(makerfs.Maker):
    def label(self):
        return "flaky"

    async def list(self):
        await self.req.clock("flaky")
        if not os.path.exists("$work/flag"):
            makerfs.fail("no flag")
        return ["x"]

    async def produce(self, name):
        self.req.out(name).write_text("x\n")
EOS
cat > "$work/tree/reader/(maker)/maker.py" <<'EOS'
import makerfs


class Reader(makerfs.Maker):
    def label(self):
        return "reader"

    async def list(self):
        return ["out"]

    async def produce(self, name):
        self.req.out(name).write_text(await self.req.read_text("../flaky/x"))
EOS
check "a read of a name in a list that fails fails" "Input/output error" "$(gone reader/out)"
touch "$work/flag" .clock/flaky
check "  and, the list made again, is tried again" "x" "$(cat reader/out 2>&1)"
check "    once" "2 2" "$(runs 'flaky list') $(runs 'reader produce out')"
rm -r "$work/tree/flaky" "$work/tree/reader" "$work/flag"

echo "# a name a list hasn't, read"
# (wanting/out reads having/x, which having's list hasn't till its names
# file says so: what was told it isn't there is made again once it is)
mkdir -p "$work/tree/having/(maker)" "$work/tree/wanting/(maker)"
: > "$work/tree/having/names"
cat > "$work/tree/having/(maker)/maker.py" <<'EOS'
import makerfs


class Having(makerfs.Maker):
    def label(self):
        return "having"

    async def list(self):
        return (await self.req.read_text("names")).split()

    async def produce(self, name):
        self.req.out(name).write_text(name + "\n")
EOS
cat > "$work/tree/wanting/(maker)/maker.py" <<'EOS'
import makerfs


class Wanting(makerfs.Maker):
    def label(self):
        return "wanting"

    async def list(self):
        return ["out"]

    async def produce(self, name):
        self.req.out(name).write_text(await self.req.read_text("../having/x"))
EOS
check "a read of a name a list hasn't fails" "Input/output error" "$(gone wanting/out)"
echo x > having/names
check "  and, the name listed, is tried again" "x" "$(cat wanting/out 2>&1)"
rm -r "$work/tree/having" "$work/tree/wanting"

echo "# templates"
check "a template's instances, as its maker names them" "<team> blue red" "$(ls teams | words)"
check "  each made as the template says" "alice bob|carol" "$(cat teams/red/members.txt | words)|$(cat teams/blue/members.txt)"
check "  a link it makes" "runs/000" "$(readlink teams/red/first)"
check "  its log says what it ran: the command line, how it ended" "yes yes" \
  "$(l="$st/production_logs/teams/red/members.txt.log"
    grep -qE '^[0-9:.]+ \$ sort .*/given$' "$l" && echo -n 'yes '; grep -qE '^[0-9:.]+   exit 0 \([0-9.]+s\)$' "$l" && echo yes)"
check "a template, seen as itself: just its files" "(maker) runs" "$(ls "teams/<team>" | words)"
check "an instance's files are read-only" "Permission denied" "$(echo x 2>&1 >> "teams/red/(maker)/maker.py" | sed 's/.*: //')"
check "  and so are a template's within an instance" "Permission denied" "$(echo x 2>&1 >> "teams/red/runs/<n:999>/(maker)/maker.py" | sed 's/.*: //')"
check "a new name in a computed directory is refused" "Read-only file system" "$(touch teams/new 2>&1 | sed 's/.*: //')"
check "  and in an instance" "Permission denied" "$(touch teams/red/new 2>&1 | sed 's/.*: //')"
check "a template whose maker has mkdir: no instances till they're made" "<n:999>" "$(ls teams/red/runs | words)"
mkdir teams/red/runs/000 teams/blue/runs/000
check "  mkdir makes one" "000 pass fail" "$(ls teams/red/runs | grep -v '<') $(cat teams/red/runs/000/outcome teams/blue/runs/000/outcome | words)"
check "  each happy or sad, as its maker says: counted for mtop" "1 1" \
  "$(sed -n 1p .status | python3 -c 'import json, sys; t = json.load(sys.stdin); print(t["happy"], t["sad"])')"
check "    shown by mtop, with the latest sad ones" "happy 1, sad 1 1" \
  "$("$here/tools/mtop" --once .. | awk 'NR == 3 {print $1, $2, $3, $4} / sad: / {n++} END {print n}' | words | sed 's/,$//; s/ (as.*//')"
# (what's described, as it's being made)
while :; do grep -o '"about":"[^"]*"' .status; sleep 0.02; done > "$work/about" & poll=$!
mkdir teams/red/runs/001
cat teams/red/runs/001/outcome > /dev/null
kill $poll; wait $poll 2> /dev/null
check "  a run describes itself (mtop shows it)" '"about":"run red#001"' "$(grep -v '"about":""' "$work/about" | sort -u)"
check "  mkdir of a name the template's pattern (<n:999>) doesn't fit (00) is refused" "EINVAL" \
  "$(python3 -c 'import errno, os, sys
try: os.mkdir(sys.argv[1])
except OSError as e: print(errno.errorcode[e.errno])' teams/red/runs/00)"
check "    and it isn't there" "No such file or directory" "$(gone teams/red/runs/00)"
check "  mkdir is refused where a template doesn't take it" "Read-only file system" "$(mkdir teams/green 2>&1 | sed 's/.*: //')"
rmdir teams/red/runs/001
check "  rmdir removes one" "0" "$(ls -d teams/red/runs/001 2>/dev/null | wc -l)"
check "    what's in it too" "No such file or directory" "$(gone teams/red/runs/001/outcome)"
was="$(runs 'team red produce members.txt') $(runs 'team blue produce members.txt')"
before="$(( $(runs 'team red produce members.txt') + 1 )) $(( $(runs 'team blue produce members.txt') + 1 ))"
red0=$(runs 'run red/000 produce outcome')
echo "# edited" >> "teams/<team>/(maker)/maker.py"
cat teams/red/members.txt teams/blue/members.txt > /dev/null
check "editing a template's maker at its own path, its version kept: its instances' products aren't made again" "$was" \
  "$(runs 'team red produce members.txt') $(runs 'team blue produce members.txt')"
versioned "teams/<team>/(maker)/maker.py" 2
cat teams/red/members.txt teams/blue/members.txt > /dev/null
check "  a new version: every instance's are" "$before" \
  "$(runs 'team red produce members.txt') $(runs 'team blue produce members.txt')"
cat teams/red/runs/000/outcome > /dev/null
check "  the same, so what reads them isn't" "$red0" "$(runs 'run red/000 produce outcome')"

echo "# directories: a maker derived from its entries"
mkdir -p "$work/tree/rec/(maker)"
cat > "$work/tree/rec/(maker)/maker.py" <<'EOS'
from pathlib import Path

import makerfs
from makerfs import File, Link, entry


class Rec(makerfs.Directory):
    @entry("a.txt")
    def a(self) -> File:
        return File("a\n")

    @entry
    def cores(self) -> int:
        return 4

    @entry
    def ok(self) -> bool:
        return True

    @entry
    def to_a(self) -> Link:
        return Link("a.txt")

    @entry
    def box(self) -> Path:
        d = self.at("box")
        d.mkdir()
        (d / "in").write_text("in\n")
        return d

    @entry
    def nest(self) -> "Nest":
        return Nest(self.req, 7)

    @entry
    def wrong(self) -> int:
        return True  # type: ignore[return-value]


class Nest(makerfs.Directory):
    def __init__(self, req: makerfs.Request, n: int) -> None:
        super().__init__(req)
        self.n = n

    @entry
    def n_(self) -> int:
        return self.n

    @entry
    def to_n(self) -> Link:
        return Link("n_")

    @entry
    def box(self) -> Path:
        d = self.at("box")
        d.mkdir()
        (d / "in").write_text("nested\n")
        return d

    @entry
    def inner(self) -> "Inner":
        return Inner(self.req)


class Inner(makerfs.Directory):
    @entry
    async def members(self) -> bytes:
        return b"in a nest in a nest\n"
EOS
check "a Directory lists its entries: files, a link, directories" "a.txt box cores nest ok to_a wrong" "$(ls rec | grep -v '^(' | words)"
check "  each made by its method, as its type says" "a 4 true a.txt in" "$(cat rec/a.txt rec/cores rec/ok | words) $(readlink rec/to_a) $(cat rec/box/in)"
check "  a nested Directory: its entries, each as its type says" "box inner n_ to_n|7 n_ nested in a nest in a nest" \
  "$(ls rec/nest | words)|$(cat rec/nest/n_) $(readlink rec/nest/to_n) $(cat rec/nest/box/in rec/nest/inner/members | words)"
check "  one that returns what it isn't fails" "Input/output error" "$(gone rec/wrong)"
check "    its log says why" "1" "$(grep -c 'what Rec.wrong returned is True, not int' "$st/production_logs/rec/wrong.log")"
rm -r "$work/tree/rec"
mkdir -p "$work/tree/vague/(maker)"
cat > "$work/tree/vague/(maker)/maker.py" <<'EOS'
import makerfs
from makerfs import entry


class Rec(makerfs.Directory):
    @entry
    def vague(self):  # type: ignore[no-untyped-def]
        return "?"
EOS
check "  an entry that doesn't say what it is: nothing's made" "Input/output error" "$(gone vague/vague)"
check "    its log says why" "1" "$(grep -c "Rec.vague doesn't say what vague is" "$st/production_logs/vague/(version).log")"
rm -r "$work/tree/vague"

echo "# several makers in a directory"
# (a maker at $1/$2, labeled $3 in $MAKERFS_LOG, listing the rest: each
# name made as its label)
maker_at() {
  local d="$work/tree/$1/$2" label=$3 names
  shift 3
  names=$(printf '"%s", ' "$@")
  mkdir -p "$d"
  cat > "$d/maker.py" <<EOS
import makerfs
class M(makerfs.Maker):
    def label(self):
        return "$label"
    async def list(self):
        return [$names]
    async def produce(self, name):
        self.req.out(name).write_text("$label\n")
EOS
}
maker_at split "(maker:ccc)" ccc abc xyz
maker_at split "(maker:99)" 99 42
maker_at split "(maker)" rest readme.txt x1
check "every maker's names" "42 abc readme.txt x1 xyz" "$(ls split | grep -v '^(' | words)"
check "  each made by the maker whose pattern takes it, (maker) the rest" "ccc ccc 99 rest rest" \
  "$(cat split/abc split/xyz split/42 split/readme.txt split/x1 | words)"
was="$(runs 'ccc produce abc') $(runs 'rest produce readme.txt')"
echo "# edited" >> "split/(maker:99)/maker.py"
cat split/abc split/42 split/readme.txt > /dev/null
check "  an edited maker: only what it makes is made again" "$was 2" \
  "$(runs 'ccc produce abc') $(runs 'rest produce readme.txt') $(runs '99 produce 42')"
mkdir "split/(maker:c9)"
cat > "split/(maker:c9)/maker.py" <<'EOS'
import makerfs
class M(makerfs.Maker):
    async def list(self):
        return ["x1"]
    async def produce(self, name):
        self.req.out(name).write_text("c9\n")
EOS
check "  a maker added, its pattern taking a name (maker) made: made again by it" "c9" "$(cat split/x1)"
check "    and (maker)'s list, still naming it, fails" "Input/output error" "$(ls split 2>&1 > /dev/null | sed 's/.*: //; s/ (os error [0-9]*)//')"
check "      its log says why" "1" "$(grep -c 'it lists "x1", which (maker:c9) makes' "$st/production_logs/split/(list).log")"
maker_at badlist "(maker:99)" 99 42 7
check "a maker listing a name its pattern doesn't take fails" "Input/output error" "$(ls badlist 2>&1 > /dev/null | sed 's/.*: //; s/ (os error [0-9]*)//')"
check "  its log says why" "1" "$(grep -c 'it lists "7", which its pattern doesn.t take' "$st/production_logs/badlist/(maker:99)/(list).log")"
maker_at clash "(maker:ccc)" ccc abc
maker_at clash "(maker:c+)" cplus abc
check "two makers whose patterns could take one name: an error" "Input/output error" "$(gone clash/abc)"
check "  makerfs says which" "yes" "$(grep -q 'clash: (maker:c+) and (maker:ccc) could both take a name' "$work/fs.err" && echo yes)"
rm -r "$work/tree/split" "$work/tree/badlist" "$work/tree/clash"

echo "# a new workspace: its tree alone"
# (outside the repository, as the other)
fresh="$ws-fresh"
rm -rf "$fresh" && mkdir -p "$fresh" && ln -s "$work/tree" "$fresh/tree"
env -u MAKERFS_LOG "$here/target/debug/makerfs" "$fresh" 2> /dev/null & ffs=$!
for _ in $(seq 50); do mountpoint -q "$fresh/mount" && break; sleep 0.1; done
check "its mount, store, log and store.json are made" "lock log mount store store.json tree mounted" \
  "$(ls "$fresh" | words) $(mountpoint -q "$fresh/mount" && echo mounted)"
check "  and makerfs says so" "makerfs: made $fresh/mount
makerfs: made $fresh/store" "$(grep '^makerfs: made' "$fresh/log")"
check "  and serves the tree there" "$(cat "$work/tree/inputs/names.txt")" "$(cat "$fresh/mount/inputs/names.txt" 2>&1)"
kill -TERM $ffs; wait $ffs
rm -rf "$fresh"
mkdir -p "$fresh"
check "  with no tree, it's refused, and said why" "2 makerfs: $fresh/tree: No such file or directory (os error 2): it's the tree to mount, a directory or a link to one (ln -s ~/src/grader/template $fresh/tree)" \
  "$(said=$("$here/target/debug/makerfs" "$fresh" 2>&1); echo "$? $said")"
rm -rf "$fresh"
check "no transactions left open" "" "$(ls .tx)"
unmounted

echo "# a second run, reusing the store"
mounted
cat greetings/alice.txt summary/all.txt > /dev/null
check "nothing is produced again" 4 "$(runs 'greetings produce alice.txt')"
check "  and failures stay cached" 1 "$(runs 'loop produce x')"
check "  instances made with mkdir are still there" "000" "$(ls teams/red/runs | grep -v '<' | words)"
check "    and aren't made again" "$red0" "$(cat teams/red/runs/000/outcome > /dev/null; runs 'run red/000 produce outcome')"
sleep 1.5
check "  and its files are its state: no state file" "" "$(ls "$st" | grep '^state')"
unmounted

printf 'hey\n' > "$work/tree/inputs/greeting.txt"
# (a new inode with the same bytes, as a checkout or a restore makes)
cp -p "$work/tree/inputs/names.txt" "$work/tree/inputs/names.tmp"; mv "$work/tree/inputs/names.tmp" "$work/tree/inputs/names.txt"
lists=$(runs 'greetings list')
mounted
check "a source edited between runs is seen" "hey, alice" "$(cat greetings/alice.txt)"
check "  and produced again" 5 "$(runs 'greetings produce alice.txt')"
ls greetings > /dev/null
check "a source replaced by the same bytes isn't a change" "$lists" "$(runs 'greetings list')"
unmounted

# (a maker that reads outside the tree, $work/outside, as of its clock)
mkdir -p "$work/tree/outside/(maker)"
echo one > "$work/outside.txt"
cat > "$work/tree/outside/(maker)/maker.py" <<EOS
import makerfs


class Outside(makerfs.Maker):
    async def list(self):
        return ["it"]

    async def produce(self, name):
        await self.req.clock("outside")
        self.req.out(name).write_text(open("$work/outside.txt").read())
EOS
mounted
cat outside/it > /dev/null
unmounted
echo two > "$work/outside.txt"
mounted
check "no refresh at mount: what a clock's reader read is kept" "one" "$(cat outside/it)"
unmounted
mounted --refresh outside
check "  --refresh CLOCK: made again" "two" "$(cat outside/it)"
unmounted
rm -r "$work/tree/outside" "$work/outside.txt"

mounted --clean
cat greetings/alice.txt > /dev/null
check "--clean produces everything again" 6 "$(runs 'greetings produce alice.txt')"
unmounted

echo "# makers running when makerfs stops"
# (a maker that, while $work/hang exists, hangs, in a program it runs in
# the mount, which leaves one of its own running too: sleep 7778)
mkdir -p "$work/tree/hang/(maker)"
cat > "$work/tree/hang/(maker)/maker.py" <<EOS
import os
import makerfs


class Hang(makerfs.Maker):
    async def list(self):
        return ["it.txt"]

    async def produce(self, name):
        if os.path.exists("$work/oldfail"):
            raise makerfs.Failed("the makers' process ended 3 times, making this")
        if os.path.exists("$work/hang"):
            await self.req.run(["sh", "-c", "sleep 7778 & exec sleep 7777"], cwd=".")
        self.req.out("it.txt").write_text("done\\n")
EOS
hung() { pgrep -u "$(id -u)" -fx "sleep 777[78]" | wc -l; }
started() { for _ in $(seq 50); do [ "$(hung)" = 2 ] && break; sleep 0.1; done; }
touch "$work/hang"
mounted
cat hang/it.txt > /dev/null 2>&1 &
started
check "a hung maker, and what it ran" 2 "$(hung)"
unmounted
check "  killed when makerfs stops" 0 "$(hung)"
check "  and said so (the makers' process, and its two)" 1 "$(grep -c 'killed 3 processes of makers still running' "$work/fs.err")"
rm "$work/hang"
mounted
check "  kept as not made, not as failed: made at the next read" "done" "$(cat hang/it.txt)"
unmounted

# (the makers' process, killed: it's no maker's failure)
serving() { pgrep -u "$(id -u)" -f "makerfs.serve\(\) $st\$"; }
touch "$work/hang"
sed -i 's/7777/7775/; s/7778/7774/' "$work/tree/hang/(maker)/maker.py"
hung() { pgrep -u "$(id -u)" -fx "sleep 777[45]" | wc -l; }
mounted
cat hang/it.txt > "$work/killed.out" 2>&1 & reader=$!
started
was=$(serving); rm "$work/hang"; kill -KILL $was
wait $reader
check "the makers' process killed: what it was making is made by another" "done" "$(cat "$work/killed.out")"
check "  which is another" "another" "$([ -n "$(serving)" ] && [ "$(serving)" != "$was" ] && echo another)"
check "  what the first ran is killed" 0 "$(hung)"
touch "$work/hang"
echo "# edited" >> "hang/(maker)/maker.py"
cat hang/it.txt > "$work/killed.out" 2>&1 & reader=$!
for _ in 1 2 3; do started; kill -KILL $(serving); sleep 0.6; done
wait $reader
check "  but killed three times, making it: given up on" "Input/output error" "$(grep -o 'Input/output error' "$work/killed.out")"
check "    which says so" 1 "$(grep -c "the makers' process ended 3 times, making this" "$st/production_logs/hang/it.txt.log")"
rm "$work/hang"
check "    but isn't kept as failed (the kernel, out of memory, may have killed it): made at the next read" "done" "$(cat hang/it.txt 2>&1)"
touch "$work/hang"
echo "# edited" >> "hang/(maker)/maker.py"
cat hang/it.txt > /dev/null 2>&1 &
started
kill -KILL $(serving)
unmounted
rm "$work/hang"
mounted
check "  killed as makerfs stops: not made, rather than failed" "done" "$(cat hang/it.txt)"
unmounted
# (a failure as an earlier makerfs recorded it, in either of its words:
# here, the maker's own, which are the same)
for words in "the makers' process ended 3 times, making this" "the makers' process ended"; do
  touch "$work/oldfail"
  mounted
  echo "# edited" >> "hang/(maker)/maker.py"
  cat hang/it.txt > /dev/null 2>&1
  unmounted
  rm "$work/oldfail"
  for e in "$st/production_logs/hang/it.txt.log"; do sed -i "s/ the makers' process ended 3 times, making this$/ $words/" "$e"; done
  mounted
  check "  nor is one an earlier makerfs recorded ($words)" "done" "$(cat hang/it.txt)"
  unmounted
done
touch "$work/hang"
sed -i 's/7775/7777/; s/7774/7778/' "$work/tree/hang/(maker)/maker.py"
sed -i 's/7777/7776/; s/7778/7779/' "$work/tree/hang/(maker)/maker.py"
hung() { pgrep -u "$(id -u)" -fx "sleep 777[69]" | wc -l; }
mounted
cat hang/it.txt > /dev/null 2>&1 &
started
cd "$here"
kill -KILL $fs; wait $fs 2>/dev/null
makers="makerfs.serve() $st\$"
for _ in $(seq 30); do pgrep -u "$(id -u)" -f "$makers" > /dev/null || break; sleep 0.1; done
check "makerfs crashes: its makers' process dies with it" "" "$(pgrep -u "$(id -u)" -f "$makers")"
check "  what that ran doesn't, yet" 2 "$(hung)"
check "  and keeps the dead mount busy" "busy" "$(fusermount3 -u "$mnt" 2>&1 | grep -q busy && echo busy)"
rm "$work/hang"
mounted
check "  but the next start kills it" 0 "$(hung)"
check "  and says so" 1 "$(grep -c "killed 2 processes the last run's makers left running" "$work/fs.err")"
check "  then unmounts what the crash left" 1 "$(grep -c "left mounted by a crash: unmounted" "$work/fs.err")"
check "  and makes what was being made" "done" "$(cat hang/it.txt)"
unmounted

echo "# the machine unwell"
# (a maker that, while $work/full exists, finds no room for a.txt; b.txt
# reads it, and makes something of the error)
mkdir -p "$work/tree/unwell/(maker)"
cat > "$work/tree/unwell/(maker)/maker.py" <<EOS
import errno
import os
import makerfs


class Unwell(makerfs.Maker):
    def label(self) -> str:
        return "unwell"

    async def list(self) -> makerfs.Names:
        return ["a.txt", "b.txt"]

    async def produce(self, name: str) -> None:
        if name == "a.txt":
            if os.path.exists("$work/full"):
                raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
            self.req.out("a.txt").write_text("a\\n")
        else:
            try:
                a = await self.req.read_bytes("a.txt")
            except OSError:
                a = b"no a\\n"
            self.req.out("b.txt").write_bytes(a + b"b\\n")
EOS
eio() { grep -o 'Input/output error' | head -1; }
touch "$work/full"
mounted
check "no room: the read fails" "Input/output error" "$(cat unwell/a.txt 2>&1 | eio)"
cat unwell/a.txt > /dev/null 2>&1
check "  and isn't kept: the next read tries again" 2 "$(runs 'unwell produce a.txt')"
check "  what read it, and made something of the error, isn't kept either" "Input/output error" "$(cat unwell/b.txt 2>&1 | eio)"
check "    though it was made" 1 "$(runs 'unwell produce b.txt')"
check "  which makerfs says" 3 "$(grep -c "couldn't produce Child(\"unwell\", \"a.txt\") for now" "$work/fs.err")"
check "    and the error why" 3 "$(grep -c "for now, and will try again: \[Errno 28\] No space left on device" "$work/fs.err")"
check "    and of what read it" 1 "$(grep -c 'produced Child("unwell", "b.txt") from what was aborted: aborted too' "$work/fs.err")"
unmounted
rm "$work/full"
mounted
check "  room again, at the next run: made, though nothing it read changed" "a" "$(cat unwell/a.txt)"
check "  and what read it" "a b" "$(cat unwell/b.txt | words)"
unmounted

# (makerfs's own log can't be written: eprintln! panics then, which left
# what was being made unfinished, and what waited for it waiting forever)
echo "# edited" >> "$work/tree/unwell/(maker)/maker.py"
mv "$ws/log" "$ws/log.kept" && ln -s /dev/full "$ws/log"
"$here/target/debug/makerfs" "$ws" 2> /dev/full &
fs=$!
for _ in $(seq 50); do mountpoint -q "$mnt" && break; sleep 0.1; done
cd "$mnt"
check "its log can't be written (its disk is full): made all the same" "a b" "$(timeout 30 cat unwell/b.txt | words)"
unmounted
rm "$ws/log" && mv "$ws/log.kept" "$ws/log"

echo "# what a program writes, only the first of it kept (run's keep)"
mkdir -p "$work/tree/chatty/(maker)"
cat > "$work/tree/chatty/(maker)/maker.py" <<EOS
import makerfs


class Chatty(makerfs.Maker):
    async def list(self) -> makerfs.Names:
        return ["out.txt"]

    async def produce(self, name: str) -> None:
        a = await self.req.run(["sh", "-c", "yes x | head -c 200000000 | tr -d '\\\\n'; echo said >&2"],
                               cwd="/", keep=10)
        b = await self.req.run(["cat"], cwd="/", input=b"hello, world", keep=5)
        self.req.out("out.txt").write_text(f"{a.stdout.decode()} {a.stderr.decode().strip()} {b.stdout.decode()}\\n")
EOS
mounted
check "100MB written, 10 bytes kept; and input given" "xxxxxxxxxx said hello" "$(cat chatty/out.txt)"
unmounted

echo "# what the kernel's forgotten, forgotten (inodes)"
# (30 products, each reading 100 files through its own view: 3000 inodes,
# kept for good, were it not for the kernel forgetting them)
mkdir -p "$work/tree/wide/(maker)" "$work/tree/wide/src"
for i in $(seq 100); do echo "$i" > "$work/tree/wide/src/f$i"; done
cat > "$work/tree/wide/(maker)/maker.py" <<EOS
import makerfs


class Wide(makerfs.Maker):
    async def list(self) -> makerfs.Names:
        return [f"p{i}.txt" for i in range(30)]

    async def produce(self, name: str) -> None:
        r = await self.req.run(["sh", "-c", "cat src/*"], cwd=".")
        self.req.out(name).write_text(f"{len(r.stdout.split())}\\n")
EOS
mounted
check "each read all 100" "100" "$(cat wide/p*.txt | sort -u)"
inodes() { sed -n 1p .status | python3 -c 'import json, sys; print(json.load(sys.stdin)["inodes"])'; }
for _ in $(seq 50); do [ "$(inodes)" -lt 200 ] && break; sleep 0.1; done
check "  and, made, what the kernel had of their views is forgotten" "yes" "$([ "$(inodes)" -lt 200 ] && echo yes || echo "no: $(inodes)")"
check "  what it still has is there" "100" "$(cat wide/p0.txt)"
unmounted

echo "# sparse files, sparse in the mount too (lseek)"
mkdir -p "$work/tree/holes/(maker)"
cat > "$work/tree/holes/(maker)/maker.py" <<EOS
import makerfs


class Holes(makerfs.Maker):
    async def list(self) -> makerfs.Names:
        return ["big"]

    async def produce(self, name: str) -> None:
        with open(self.req.out(name), "wb") as f:
            f.truncate(1 << 30)
            f.seek(1 << 29)
            f.write(b"data")
EOS
mounted
seeks=$(python3 -c '
import os, sys
fd = os.open(sys.argv[1], os.O_RDONLY)
d = os.lseek(fd, 0, os.SEEK_DATA)
# (with no lseek, the kernel says all of it is data: from 0, to the end)
print(0 < d <= 1 << 29 < os.lseek(fd, d, os.SEEK_HOLE) < 1 << 30)' holes/big)
check "a sparse file's data and holes, found in the mount" "True" "$seeks"
cp holes/big "$work/big.copy"
check "  copied sparse (cp), not as a gigabyte of zeros" "yes" "$([ "$(du -k "$work/big.copy" | cut -f1)" -lt 10240 ] && echo yes || echo "no: $(du -h "$work/big.copy" | cut -f1)")"
check "  and the same" "" "$(cmp holes/big "$work/big.copy")"
rm -f "$work/big.copy"
unmounted

echo "# --retry-failed"
# (a failure for want of what makerfs can't see: kept, till a start with
# --retry-failed)
mkdir -p "$work/tree/needy/(maker)"
cat > "$work/tree/needy/(maker)/maker.py" <<EOS
import os
import makerfs


class Needy(makerfs.Maker):
    def label(self):
        return "needy"

    async def list(self):
        return ["got"]

    async def produce(self, name):
        if not os.path.exists("$work/needed"):
            makerfs.fail("not there")
        self.req.out(name).write_text("got\n")
EOS
mounted
check "a failure for want of what's outside" "Input/output error" "$(gone needy/got)"
touch "$work/needed"
check "  is kept, though it's there now" "Input/output error" "$(gone needy/got)"
unmounted
mounted
check "  across a start" "Input/output error" "$(gone needy/got)"
unmounted
mounted --retry-failed
check "  but not with --retry-failed" "got" "$(cat needy/got 2>&1)"
check "    which says so" 1 "$(grep -c -- "--retry-failed: every failure kept is made again" "$work/fs.err")"
check "    made once more" 2 "$(runs 'needy produce got')"
unmounted
# (made the same as before it failed: what read the failure is made again
# all the same)
cat > "$work/tree/needy/(maker)/maker.py" <<EOS
import os
import makerfs


class Needy(makerfs.Maker):
    def label(self):
        return "needy"

    async def list(self):
        return ["got", "seen"]

    async def produce(self, name):
        if name == "seen":
            try:
                text = await self.req.read_text("got")
            except OSError:
                text = "failed\n"
            self.req.out(name).write_text(text)
            return
        await self.req.read_text("when")
        if not os.path.exists("$work/needed"):
            makerfs.fail("not there")
        self.req.out(name).write_text("got\n")
EOS
echo 1 > "$work/tree/needy/when"
mounted
check "a product, read by another" "got" "$(cat needy/seen 2>&1)"
rm "$work/needed"
echo 2 > needy/when
check "  that fails, and the other says so" "failed" "$(cat needy/seen 2>&1)"
unmounted
touch "$work/needed"
mounted --retry-failed
check "  made as it was, with --retry-failed" "got" "$(cat needy/got 2>&1)"
check "    and the other again" "got" "$(cat needy/seen 2>&1)"
unmounted
rm -r "$work/tree/needy" "$work/needed"

echo "# the makers' memory, capped (--memory)"
# (a program that wants 400M, of 200M: killed, by the kernel, and only it)
mkdir -p "$work/tree/greedy/(maker)"
cat > "$work/tree/greedy/(maker)/maker.py" <<EOS
import os
import makerfs


class Greedy(makerfs.Maker):
    async def list(self) -> makerfs.Names:
        return ["big.txt", "small.txt"]

    async def produce(self, name: str) -> None:
        want = 400 if name == "big.txt" else 10
        r = await self.req.run(["python3", "-c", f"b = bytearray({want} << 20); print('got it')"], cwd="/", check=False)
        self.req.out(name).write_text(f"{r.returncode}|{r.stdout.decode().strip()}|{os.getpid()}\\n")
EOS
mounted --memory 200M
check "capped, and says so" 1 "$(grep -c "the makers, and all they run, can use 200.0M of memory" "$work/fs.err")"
big=$(cat greedy/big.txt); small=$(cat greedy/small.txt)
check "  a program that wants more is killed" "-9" "$(echo "$big" | cut -d"|" -f1)"
check "  one that doesn't isn't" "0|got it" "$(echo "$small" | cut -d"|" -f1-2)"
check "  nor is the makers' process (the same one, after)" "$(echo "$big" | cut -d"|" -f3)" "$(echo "$small" | cut -d"|" -f3)"
unmounted
mounted --memory none
check "  not capped (--memory none)" 1 "$(grep -c "the makers' memory isn't capped" "$work/fs.err")"
unmounted
check "  a size that isn't" 2 "$("$here/target/debug/makerfs" --memory 12X "$ws" 2> /dev/null; echo $?)"

echo "# stopping once what's being made is made (mstop)"
# (a.txt waits while $work/hold exists, then reads c.txt, which isn't made
# yet: a maker's request, while makerfs refuses others)
mkdir -p "$work/tree/drain/(maker)"
cat > "$work/tree/drain/(maker)/maker.py" <<EOS
import asyncio
import os
import makerfs


class Drain(makerfs.Maker):
    def label(self) -> str:
        return "drain"

    async def list(self) -> makerfs.Names:
        return ["a.txt", "b.txt", "c.txt"]

    async def produce(self, name: str) -> None:
        if name == "a.txt":
            while os.path.exists("$work/hold"):
                await asyncio.sleep(0.1)
            c = await self.req.read_bytes("c.txt")
            self.req.out("a.txt").write_bytes(c + b"a\\n")
        else:
            self.req.out(name).write_text(name[0] + "\\n")
EOS
touch "$work/hold"
mounted
cat drain/a.txt > "$work/drained.out" 2>&1 & reader=$!
for _ in $(seq 50); do grep -q '"drain/a.txt"' .status && break; sleep 0.1; done
"$here/tools/mstop" "$ws" > "$work/mstop.out" 2>&1 & stopper=$!
for _ in $(seq 50); do grep -q "refusing new requests" "$work/fs.err" && break; sleep 0.1; done
check "mstop: a new request from outside is refused" "Transport endpoint is not connected" "$(cat drain/b.txt 2>&1 | sed 's/.*: //')"
check "  what's being made isn't stopped" "running" "$(kill -0 $reader 2>/dev/null && echo running)"
cd "$here"
rm "$work/hold"
wait $stopper; stopped=$?
wait $reader
check "  it's made, and what it read too, though that wasn't being made yet" "c a" "$(words < "$work/drained.out")"
check "  then makerfs exits" "exited" "$(kill -0 $fs 2>/dev/null && echo running || echo exited)"
wait $fs
check "  and mstop finds everything gone" "0 1" "$stopped $(grep -c '^mstop: all gone: makerfs and its threads' "$work/mstop.out")"
check "  unmounted" "" "$(mountpoint -q "$mnt" && echo mounted)"
mounted
check "  what was made is kept: not made again" "c a 1 1" "$(cat drain/a.txt | words) $(runs 'drain produce a.txt') $(runs 'drain produce c.txt')"
check "  and what was refused is made now" "b" "$(cat drain/b.txt)"
unmounted
touch "$work/hold"
echo "# edited" >> "$work/tree/drain/(maker)/maker.py"
mounted
cat drain/a.txt > /dev/null 2>&1 &
for _ in $(seq 50); do grep -q '"drain/a.txt"' .status && break; sleep 0.1; done
cd "$here"
"$here/tools/mstop" --timeout 1 "$ws" > "$work/mstop.out" 2>&1; stopped=$?
wait $fs
check "mstop --timeout: what isn't made by then is stopped at once" "0 1" "$stopped $(grep -c 'stopping it at once' "$work/mstop.out")"
check "  counting the seconds left down, meanwhile" "mstop: 1 being made (1s left)" "$(grep -m1 'being made (' "$work/mstop.out")"
rm "$work/hold"
mounted
check "  and kept as not made: made at the next run" "c a" "$(cat drain/a.txt | words)"
unmounted
check "mstop, with no makerfs" 2 "$("$here/tools/mstop" "$ws" > /dev/null 2>&1; echo $?)"

echo "# a workspace"
# (outside the repository, as the other)
wsd="${TMPDIR:-/tmp}/makerfs-ws-$(id -u)"
rm -rf "$wsd"
in_workspace() { # where it runs, makerfs's flags and WORKSPACE
  local at=$1; shift
  (cd "$at" && exec "$here/target/debug/makerfs" "$@") 2>> "$work/fs.err" &
  fs=$!
}
up() { # the mount
  for _ in $(seq 50); do mountpoint -q "$1" && break; sleep 0.1; done
  mountpoint -q "$1" || unmountable "$1" "$work/fs.err" "$(dirname "$1")/log"
  cd "$1" || exit 1
}
mkdir -p "$wsd/given" && ln -s "$work/tree" "$wsd/given/tree"
in_workspace "$here" "$wsd/given"
up "$wsd/given/mount"
check "WORKSPACE: its tree (a link) mounted at WORKSPACE/mount" "alice" "$(cut -d" " -f2 greetings/alice.txt)"
check "  the store in WORKSPACE/store, store.json beside it" "store store.json" "$(ls "$wsd/given" | grep -x 'store\|store.json' | words)"
unmounted
check "  the log in WORKSPACE/log" 1 "$(grep -c "^makerfs: serving at $wsd/given/mount\$" "$wsd/given/log")"
check "    with what it made" 1 "$(grep -c '^makerfs: \[[0-9]*\] making greetings/alice.txt$' "$wsd/given/log")"
check "    not on stderr, but where it is" "makerfs: logging to $wsd/given/log" "$(tail -1 "$work/fs.err")"
in_workspace "$here" "$wsd/given"
up "$wsd/given/mount"
unmounted
check "    each run's after the last's" 2 "$(grep -c "^makerfs: serving at $wsd/given/mount\$" "$wsd/given/log")"
mkdir -p "$wsd/here/workspace" && ln -s "$work/tree" "$wsd/here/workspace/tree"
in_workspace "$wsd/here"
up "$wsd/here/workspace/mount"
check "no workspace given: ./workspace" "alice" "$(cut -d" " -f2 greetings/alice.txt)"
unmounted
mkdir -p "$wsd/real/tree" && echo mine > "$wsd/real/tree/plain.txt"
in_workspace "$here" "$wsd/real"
up "$wsd/real/mount"
check "  its tree, there itself (not a link)" "mine" "$(cat plain.txt)"
unmounted
check "a workspace in its own tree: refused" "makerfs: $work/tree/inner is in its tree ($work/tree): it'd be mounted in itself" \
  "$(mkdir -p "$work/tree/inner" && ln -s "$work/tree" "$work/tree/inner/tree" && "$here/target/debug/makerfs" "$work/tree/inner" 2>&1)"
rm -rf "$work/tree/inner"
check "two workspaces: which?" "usage:" "$("$here/target/debug/makerfs" "$wsd/given" "$wsd/real" 2>&1 | grep -o '^usage:')"
rm -rf "$wsd"

echo "# pruning: what no listing reaches"
mkdir -p "$work/tree/pruned/(maker)"
cat > "$work/tree/pruned/(maker)/maker.py" <<'EOS'
import makerfs


class Pruned(makerfs.Maker):
    def label(self):
        return "pruned"

    async def list(self):
        return (await self.req.read_text("../pruned-names")).split()

    async def produce(self, name):
        if name == "bad":
            makerfs.fail("bad on purpose")
        self.req.out(name).write_text(name + "\n")
EOS
printf 'a\nb\nbad\n' > "$work/tree/pruned-names"
mounted
cat pruned/a pruned/b greetings/alice.txt > /dev/null; cat pruned/bad > /dev/null 2>&1
printf 'a\nbad\n' > pruned-names
ls pruned > /dev/null
eventually "a name its maker no longer lists is still in the store" "a b bad" tree_names pruned
unmounted
# (b's product, at its path)
bdir=products/pruned/b
bthere=$([ -e "$st/$bdir" ] && echo there)
before=$(wc -l < "$work/fs.err")
greeted=$(runs 'greetings produce alice.txt')
mounted --prune
cat pruned/a greetings/alice.txt > /dev/null; cat pruned/bad > /dev/null 2>&1
pruned_lines() { tail -n +$((before + 1)) "$work/fs.err" | grep -c '^makerfs: pruned [1-9][0-9]* of [0-9]* units'; }
eventually "--prune drops it, and what only it read" "1" pruned_lines
eventually "  from the store" "a bad" tree_names pruned
check "  and what's kept isn't made again" "1 1 $greeted" \
  "$(runs 'pruned produce a') $(runs 'pruned produce bad') $(runs 'greetings produce alice.txt')"
check "  a failure's log stays, at its path" "1" \
  "$("$here/tools/mdeps" "$ws" pruned/bad > /dev/null; grep -c 'bad on purpose' "$st/production_logs/pruned/bad.log")"
check "  and its product's set aside" "there gone" "$bthere $([ -e "$st/$bdir" ] && echo there || echo gone)"
unmounted

echo "# what failed first: a failure's cause, followed"
mkdir -p "$work/tree/chain/(maker)"
cat > "$work/tree/chain/(maker)/maker.py" <<'EOS'
import makerfs


class Chain(makerfs.Maker):
    def label(self):
        return "chain"

    async def list(self):
        return ["root", "mid", "top"]

    async def produce(self, name):
        if name == "root":
            if (await self.req.read_text("../chain-ok")).strip() != "yes":
                makerfs.fail("root on purpose")
            text = "root\n"
        else:
            # (mid reads root, top reads mid: each fails of the one below)
            text = await self.req.read_text({"mid": "root", "top": "mid"}[name])
        self.req.out(name).write_text(text)
EOS
echo no > "$work/tree/chain-ok"
before=$(wc -l < "$work/fs.err")
mounted
cat chain/top > /dev/null 2>&1
first() { sed -n 1p .status | python3 -c 'import json, sys
for f in json.load(sys.stdin)["failed_first"]:
    print(f["what"], f["failures"], "on purpose" in f["why"], f["log"].endswith("production_logs/chain/root.log"))'; }
check "a failure that came of another's: .status says what failed first" "chain/root 3 True True" "$(first)"
check "  and the log, that it came of it" "1" \
  "$(tail -n +$((before + 1)) "$work/fs.err" | grep -c 'failed to produce Child("chain", "top"), as chain/root failed: ')"
echo yes > chain-ok
check "  once it's made, it's off the list" "root " "$(cat chain/top) $(first)"
unmounted
rm -rf "$work/tree/chain" "$work/tree/chain-ok"

echo "# the store's state, and its products, as files"
mounted
alice=$(cat greetings/alice.txt)
unmounted
check "the store's products, at their paths" "$alice" "$(cat "$st/products/greetings/alice.txt")"
check "  each directory's units in units/DIR/(units)" "yes" \
  "$(grep -q '^(list)	list	' "$st/units/greetings/(units)" && echo yes)"
check "  and the clock, seq and tree in units/(state)" "yes" \
  "$(grep -q "^tree	$work/tree$" "$st/units/(state)" && echo yes)"
check "  a big file, sparse" "yes" \
  "$([ "$(du -k "$st/products/holes/big" | cut -f1)" -lt 1024 ] && [ "$(stat -c %s "$st/products/holes/big")" -gt 100000000 ] && echo yes)"
check "  its files are the state: no state file" "" "$(ls "$st" | grep '^state')"
greeted=$(runs 'greetings produce alice.txt')
mounted
check "  a start from its files: what's made isn't made again" "hey, alice $greeted" "$(cat greetings/alice.txt) $(runs 'greetings produce alice.txt')"
unmounted
check "  mdeps reads its state" "greetings/alice.txt greetings/(maker) version: its files greetings/(maker)/maker.py greetings/(makers) inputs/greeting.txt inputs/names.txt" \
  "$("$here/tools/mdeps" "$ws" greetings/alice.txt | sed 's/^[^a-z]*//' | words)"
check "  its settings, as schema/formats.scala's Mdeps has them (a whole number's depth)" \
  "mdeps: error: mdeps.depth: not a whole number: 1.5" \
  "$(env mdeps.depth=1.5 "$here/tools/mdeps" "$ws" greetings/alice.txt 2>&1 | tail -1)"
check "  and mtree" "greetings/ └── alice.txt made" "$("$here/tools/mtree" "$ws" greetings | sed -n 1,2p | words | tr -s ' ')"

echo "# --cache: gone with git's store (the store's all on disk)"
said=$("$here/target/debug/makerfs" --cache 1K "$ws" 2>&1); code=$?
check "--cache isn't an option now" "2 usage: makerfs" "$code $(head -1 <<< "$said" | cut -c1-14)"

echo "# a crash between a product's swap and the save that names it"
# (as one leaves them: the product at its path newer than the state on
# disk, the one it replaced held, and its swap in the intent log, covered
# by no save)
p=products/greetings/alice.txt
alice=$(cat "$st/$p")
mkdir -p "$st/held"; cp -p "$st/$p" "$st/held/999"
chmod u+w "$st/$p"; echo "made, not saved" > "$st/$p"
printf 's\t999\t%s\n' "$p" >> "$st/swaps"
before=$(wc -l < "$work/fs.err")
mounted
check "a swap no save covered is undone, at the start" "1" \
  "$(tail -n +$((before + 1)) "$work/fs.err" | grep -c '1 products a crash left newer than the state on disk')"
check "  the product as the state has it: the one held" "$alice" "$(cat "$st/$p")"
check "  and the intent log's empty, nothing held" "" "$(cat "$st/swaps"; ls "$st/held" 2>/dev/null)"
unmounted

echo "# what a workspace is: store.json, its superblock: its format's version, where it's mounted"
check "a new one says so, unmounted" '{"mount_path":null,"version":[2,0]}' "$(cat "$ws/store.json")"
# (outside the repository, as the other: an older makerfs's, its store in
# s/, its state in a file)
old="$ws-old"
rm -rf "$old" && mkdir -p "$old"
cp -r "$here/tests/fixtures/old-store/tree" "$old/tree"
cp -r "$here/tests/fixtures/old-store/store" "$old/s"
oldrun() { # makerfs's flags: whether it served
  "$here/target/debug/makerfs" "$@" "$old" 2> /dev/null & ofs=$!
  for _ in $(seq 50); do mountpoint -q "$old/mount" && break; kill -0 $ofs 2>/dev/null || break; sleep 0.1; done
  if mountpoint -q "$old/mount"; then
    cat "$old/mount/greetings/alice.txt" > /dev/null
    kill -TERM $ofs; wait $ofs; echo served
  else
    wait $ofs; echo "exit $?"
  fi
}
meta() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["mount_path"])' "$old/store.json"; }
check "an older makerfs's workspace (its store in s/) is refused" "exit 2" "$(oldrun)"
check "  and said why" 1 "$(grep -c 'a workspace of an older makerfs (its store in s/), which this one can.t read: start it over with --clean' "$old/log")"
check "  --clean starts it over" "served" "$(oldrun --clean)"
check "    a workspace now" '{"mount_path":null,"version":[2,0]}' "$(cat "$old/store.json")"
check "    the old store's gone" "lock log mount store store.json tree" "$(ls "$old" | words)"
"$here/target/debug/makerfs" "$old" 2> /dev/null & ofs=$!
for _ in $(seq 50); do mountpoint -q "$old/mount" && break; sleep 0.1; done
check "  mounted, its mount_path is the mount, absolute" "$old/mount" "$(meta)"
kill -KILL $ofs; wait $ofs 2>/dev/null
check "  a crash leaves it set" "$old/mount" "$(meta)"
check "  and the next run says so" "served 1" \
  "$(echo -n "$(oldrun) "; grep -c "the workspace's last run, at $old/mount, didn't end cleanly" "$old/log")"
check "    and it's null again once that one's ended" '{"mount_path":null,"version":[2,0]}' "$(cat "$old/store.json")"
echo '{"version": [3, 0]}' > "$old/store.json"
: > "$old/log"
check "a workspace of another major version is refused" "exit 2" "$(oldrun)"
check "  and said why" 1 "$(grep -c 'a workspace of version 3.0, which this makerfs (its workspaces 2.0) can.t read' "$old/log")"
echo '{"version": [2, 7], "newer": "kept"}' > "$old/store.json"
check "  of another minor, it's used" "served" "$(oldrun)"
check "    its version, and what that minor added, kept" '{"mount_path":null,"version":[2,7],"newer":"kept"}' "$(cat "$old/store.json")"
echo '{"mount_path": null, "version": [2, 0, 1]}' > "$old/store.json"
: > "$old/log"
check "  of this major, but not a Store, it's refused, and said" "exit 2 1" \
  "$(oldrun) $(grep -c 'its store.json is garbled (see schema/formats.scala, Store)' "$old/log")"
rm "$old/store.json"
check "a store with no store.json beside it is refused, --clean or not" "2 2 units" \
  "$(for c in "" --clean; do "$here/target/debug/makerfs" $c "$old" 2> /dev/null; echo -n "$? "; done; ls "$old/store" | grep -x units)"
echo '{"version": [2, 0]}' > "$old/store.json"

echo "# the formats' bindings, generated from schema/formats.scala"
if command -v scala-cli > /dev/null; then
  gen="$work/formats-gen"
  rm -rf "$gen"
  (cd "$here" && scala-cli run --server=false -q schema -- "$gen" 2>&1)
  check "what's checked in is what schema/formats.scala makes (else: make schema)" "" \
    "$(cd "$here" && for f in src/formats.rs tools/mformats.py schema/json makerfs.toml tools/*.toml; do diff -r "$f" "$gen/$f" > /dev/null || echo "$f"; done)"
  rm -rf "$gen"
else
  echo "(skipped: no scala-cli)"
fi

# mrmdir: rm -rf, in many processes; not into a mount, not through a link
# (outside the repository, as the workspaces: a makerfs mount's in it)
rmd="$ws-rmd"
rm -rf "$rmd"
mkdir -p "$rmd/a/b" "$rmd/big" "$rmd/w"
for i in $(seq 300); do : > "$rmd/big/f$i"; mkdir -p "$rmd/d$i/e"; : > "$rmd/d$i/e/f"; done
: > "$rmd/a/b/f" && ln -s "$old/tree" "$rmd/a/link"
mkdir -p "$work/rmd-tree" && echo kept > "$work/rmd-tree/kept" && ln -s "$work/rmd-tree" "$rmd/w/tree"
(exec "$here/target/debug/makerfs" "$rmd/w" 2> /dev/null) & rfs=$!
for _ in $(seq 50); do mountpoint -q "$rmd/w/mount" && break; sleep 0.1; done
check "mrmdir: all but a mount below it, said" "1 mrmdir: $rmd/w/mount: another file system, mounted here: left|w|mount|kept|tree" \
  "$("$here/tools/mrmdir" -j 4 "$rmd" 2> "$work/rmd.err"; echo -n "$? "; head -1 "$work/rmd.err" | tr '\n' '|'; ls "$rmd" | tr '\n' '|'; ls "$rmd/w" | tr '\n' '|'; cat "$rmd/w/mount/kept" | tr '\n' '|'; ls "$old" | grep -x tree)"
kill -TERM $rfs; wait $rfs 2>/dev/null
check "  and then all of it; what isn't there, no error" "0 gone" \
  "$("$here/tools/mrmdir" "$rmd" "$work/nothere"; echo -n "$? "; [ -e "$rmd" ] || echo gone)"
rm -rf "$work/rmd-tree"
mkdir -p "$rmd/a/b" && : > "$rmd/a/b/f" && : > "$rmd/g"
check "  -v: at the end, what it removed" "mrmdir: $rmd: 2 files and 3 directories removed" \
  "$("$here/tools/mrmdir" -v "$rmd" | tail -1 | sed 's/ in .*//')"
# (ZFS, as mrmdir sees it: findmnt says $rmd's a ZFS file system's top,
# zfs lists FAKE_SNAPS and logs what it's asked, and a rollback leaves only a store.json, as mzfs's @empty)
fake="$work/fakezfs" && mkdir -p "$fake"
printf '#!/bin/sh\n[ "${5:-}" = "%s" ] && echo "tank/t zfs" && exit 0\nexit 1\n' "$rmd" > "$fake/findmnt"
printf '#!/bin/sh\necho "$*" >> "%s"\ncase $1 in\nlist) printf "%%s\\n" $FAKE_SNAPS ;;\nrollback) find "%s" -mindepth 1 -delete; echo {} > "%s/store.json" ;;\nesac\n' \
  "$work/zfs.log" "$rmd" "$rmd" > "$fake/zfs"
chmod +x "$fake/findmnt" "$fake/zfs"
fill() { rm -f "$work/zfs.log"; mkdir -p "$rmd/a/b" && : > "$rmd/a/b/f"; }
zrm() {
  PATH="$fake:$PATH" FAKE_SNAPS="$1" "$here/tools/mrmdir" "${@:2}" "$rmd" 2>&1 | tr '\n' '|'
  echo -n "${PIPESTATUS[0]} $(ls -A "$rmd" 2>&1 | wc -l) "
  grep -E '^rollback' "$work/zfs.log" | tr '\n' '|'
}
fill
check "  a ZFS file system's top, @empty its newest snapshot: rolled back to it (what @empty has removed after), and left" "0 0 rollback tank/t@empty|" \
  "$(zrm "tank/t@old tank/t@empty")"
fill
check "    not if newer snapshots would be destroyed: removed file by file, and why said" \
  "mrmdir: $rmd: a rollback to @empty would destroy 2 newer snapshots (2026-12-02T00:00:00Z, ...; --drop-snapshots to): removing it file by file instead|0 0 " \
  "$(zrm "tank/t@empty tank/t@2026-12-01T00:00:00Z tank/t@2026-12-02T00:00:00Z")"
fill
check "    unless --drop-snapshots" "mrmdir: $rmd: snapshot tank/t@2026-12-01T00:00:00Z destroyed|0 0 rollback -r tank/t@empty|" \
  "$(zrm "tank/t@empty tank/t@2026-12-01T00:00:00Z" --drop-snapshots)"
fill
check "    with no @empty, removed file by file, and left" "0 0 " "$(zrm "tank/t@old")"
rm -rf "$rmd" "$fake" "$work/zfs.log"

# settings: makerfs.toml beside it, under ./local.toml's [makerfs], under
# the environment's makerfs.KEY, under the command line
check "makerfs.toml is beside makerfs, with every setting" "clean memory prune python refresh refresh-all retry-failed workspace" \
  "$(python3 -c 'import sys, tomllib; print(*sorted(tomllib.load(open(sys.argv[1], "rb"))), sep=" ")' "$here/target/debug/makerfs.toml")"
printf '# that workspace, again\n[makerfs]\nworkspace = "."\nretry-failed = true  # a flag\n[mtree]\ndepth = 1  # (another program'\''s)\n' > "$old/local.toml"
(cd "$old" && exec "$here/target/debug/makerfs" 2> /dev/null) & ofs=$!
for _ in $(seq 50); do mountpoint -q "$old/mount" && break; sleep 0.1; done
check "makerfs: WORKSPACE from local.toml's [makerfs]" "hello, alice" "$(cat "$old/mount/greetings/alice.txt" 2>&1)"
kill -TERM $ofs; wait $ofs
printf '[makerfs]\nnope = 1\n' > "$old/local.toml"
check "  a key that isn't makerfs's, said" "makerfs: local.toml: [makerfs] nope: not one of makerfs's (see $here/target/debug/makerfs.toml)" \
  "$(cd "$old" && "$here/target/debug/makerfs" 2>&1)"
printf '[makefs]\nworkspace = "."\n' > "$old/local.toml"
check "  a table that isn't a program's (misspelled), said" "makerfs: local.toml: [makefs]: not one of the programs' (makerfs, mdeps, mpod, mrmdir, msetup, mstat, mstop, mtop, mtree, mzfs)" \
  "$(cd "$old" && "$here/target/debug/makerfs" 2>&1)"
check "    and by the tools" "mtree: error: local.toml: [makefs]: not one of the programs' (makerfs, mdeps, mpod, mrmdir, msetup, mstat, mstop, mtop, mtree, mzfs)" \
  "$(cd "$old" && "$here/tools/mtree" 2>&1 | tail -1)"
printf '[makerfs]\nclean = "yes"\n' > "$old/local.toml"
check "  a value of another type, said" "makerfs: local.toml: [makerfs] clean: boolean, as its default is, not string" \
  "$(cd "$old" && "$here/target/debug/makerfs" 2>&1)"
printf '[makerfs]\nmemory = "1Q"\n' > "$old/local.toml"
check "  the environment's over local.toml's" "makerfs: memory 2Q: a size is a number of bytes, maybe with K, M, G or T, or none" \
  "$(cd "$old" && env makerfs.memory=2Q "$here/target/debug/makerfs" . 2>&1)"
check "    and the command line's over that" "makerfs: memory 3Q: a size is a number of bytes, maybe with K, M, G or T, or none" \
  "$(cd "$old" && env makerfs.memory=2Q "$here/target/debug/makerfs" --memory 3Q . 2>&1)"
check "  an environment's setting that isn't makerfs's, said" "makerfs: \$makerfs.nope: not one of makerfs's (see $here/target/debug/makerfs.toml)" \
  "$(cd "$old" && env makerfs.nope=1 "$here/target/debug/makerfs" 2>&1)"
check "  no workspace, said" "makerfs: a WORKSPACE is required: on the command line, in local.toml ([makerfs] workspace = ...), or as makerfs.workspace=..." \
  "$(cd "$work" && env makerfs.workspace= "$here/target/debug/makerfs" 2>&1)"
want=$("$here/tools/mtree" "$old" greetings)
check "  and the tools': local.toml's [mtree], its WORKSPACE PATH" "$want" \
  "$(cd "$old" && printf '[mtree]\nworkspace = "."\npath = "greetings"\n' > local.toml && "$here/tools/mtree")"
check "    the environment's over it" "$want" \
  "$(cd "$old" && printf '[mtree]\nworkspace = "nowhere"\npath = "greetings"\n' > local.toml && env mtree.workspace=. "$here/tools/mtree")"
check "    the command line's WORKSPACE PATH over both (its PATH, not local.toml's, given WORKSPACE)" "$("$here/tools/mtree" "$old")" \
  "$(cd "$old" && env mtree.workspace=nowhere "$here/tools/mtree" .)"
check "    a value of another type, said" "mtree: error: \$mtree.depth: 'x' isn't a TOML value" \
  "$(cd "$old" && env mtree.depth=x "$here/tools/mtree" 2>&1 | tail -1)"
rm -rf "$old"

echo "# the makers' Python (python): a venv's, say"
# (a python that says it was run, then runs python3)
pyw="$work/pyw"
mkdir -p "$pyw" "$work/tree/pyset/(maker)"
printf '#!/bin/sh\necho "$*" >> "%s/used"\nexec python3 "$@"\n' "$pyw" > "$pyw/python"
chmod +x "$pyw/python"
cat > "$work/tree/pyset/(maker)/maker.py" <<'EOS'
import makerfs
from makerfs import entry


class PySet(makerfs.Directory):
    @entry
    def x(self) -> str:
        return "x\n"
EOS
# (given relative: from where makerfs is run, here)
mounted --python "${pyw#"$here"/}/python"
check "the makers run with the python setting's" "x yes" "$(cat pyset/x) $(grep -q 'makerfs.serve' "$pyw/used" && echo yes)"
check "  the log names it, as a path from /, and its version" 1 \
  "$(grep -c "^makerfs: the makers' Python: $pyw/python (Python 3\.[0-9]*\.[0-9]*)\$" "$work/fs.err")"
unmounted
"$here/target/debug/makerfs" --python "$pyw/nothing" "$ws" 2>> "$work/fs.err"
check "  one that can't be run: makerfs won't start, and says why" "2 1 no" \
  "$? $(grep -c "^makerfs: the makers' Python, $pyw/nothing, doesn't run: " "$work/fs.err") $(mountpoint -q "$mnt" && echo yes || echo no)"
rm -r "$work/tree/pyset" "$pyw"

echo "# from-scratch consistency: the store, after all of the above, as an empty one"
# (DESIGN's mental model: what the store holds is what a fresh evaluation
# would give. Every product of the example's own directories, their
# makers deterministic, read from this workspace's store, which has seen
# the edits, versions and failures above, and from an empty one;
# the instances people made, which are in the store, not the tree, made
# in the empty one too.)
# (each path below the mount's DIRs, in order, as what it is: a file's
# bytes' hash, or why it can't be read; a link's target; a directory)
walk() { # MOUNT DIR...
  python3 - "$@" <<'EOS'
import hashlib, os, sys
mount, dirs = sys.argv[1], sys.argv[2:]
def show(rel, p):
    if os.path.islink(p):
        return f"{rel} -> {os.readlink(p)}"
    if os.path.isdir(p):
        return f"{rel}/"
    try:
        with open(p, "rb") as f:
            return f"{rel} {hashlib.sha256(f.read()).hexdigest()[:16]}"
    except OSError as e:
        return f"{rel} ! {e.strerror}"
for d in dirs:
    todo = [d]
    while todo:
        rel = todo.pop()
        p = os.path.join(mount, rel)
        print(show(rel, p))
        if os.path.isdir(p) and not os.path.islink(p):
            try:
                names = sorted(os.listdir(p), reverse=True)
            except OSError as e:
                print(f"{rel}/ ! {e.strerror}")
                continue
            todo.extend(os.path.join(rel, n) for n in names)
EOS
}
dirs=$(ls "$here/example")
mounted
# (the instances people made: --clean, above, emptied the store of them)
mkdir teams/red/runs/000 teams/blue/runs/001
warm=$(walk "$mnt" $dirs)
made=$(cd "$mnt" && ls -d teams/*/runs/* | grep -v '<')
unmounted
cold="$ws-cold"
rm -rf "$cold" && mkdir -p "$cold" && ln -s "$work/tree" "$cold/tree"
env -u MAKERFS_LOG "$here/target/debug/makerfs" "$cold" 2> /dev/null & cfs=$!
for _ in $(seq 50); do mountpoint -q "$cold/mount" && break; sleep 0.1; done
for r in $made; do mkdir "$cold/mount/$r"; done
coldw=$(walk "$cold/mount" $dirs)
kill -TERM $cfs; wait $cfs
check "  what the store holds is what an empty store makes" "" "$(diff <(echo "$warm") <(echo "$coldw"))"
check "    (of every path, products, failures and instances among them: none missing)" "" \
  "$(for x in 'greetings/alice.txt ' 'loop/x ! ' 'teams/red/runs/000/outcome ' 'nested/'; do grep -q "^$x" <<< "$warm" || echo "$x"; done)"
rm -rf "$cold"

# (unmounted from outside, not by makerfs)
mounted
cd "$here"
fusermount3 -u "$mnt"
for _ in $(seq 30); do kill -0 $fs 2>/dev/null || break; sleep 0.1; done
check "unmounted from outside, it exits" "exited" "$(kill -0 $fs 2>/dev/null && echo running || echo exited)"
kill -TERM $fs 2>/dev/null; wait $fs

[ $failed = 0 ] && echo "all passed" || { echo "(the file system's log: $work/fs.err)"; exit 1; }
