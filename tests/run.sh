#!/bin/sh
# tests/run.sh: builds makerfs and checks it on a copy of example/
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
cargo build --release --quiet --manifest-path "$here/Cargo.toml"
S=$here/target/release/makerfs
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
cp -r "$here/example/inputs" "$here/example/upper" "$here/example/count" "$here/example/loop" "$t"
for d in lines total; do
    mkdir "$t/$d"
    cp -r "$here/example/$d/(maker)" "$t/$d"
done
rm -f "$t/upper/names.txt" "$t/count/names.txt" "$t/count/two.txt" "$t/upper/two.txt"
printf 'ada\nalan\ngrace\n' > "$t/inputs/names.txt"
printf 'x\ny\n' > "$t/inputs/two.txt"
seq 1 > "$t/inputs/n1.txt"
seq 2 > "$t/inputs/n2.txt"
seq 3 > "$t/inputs/n3.txt"
cd "$t"
fails=0
# (in color at a terminal, unless NO_COLOR says not)
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
    green=$(printf '\033[32m') red=$(printf '\033[31m') plain=$(printf '\033[0m')
else
    green= red= plain=
fi
check() { # NAME EXPECTED ACTUAL
    if [ "$2" = "$3" ]; then
        echo "${green}ok${plain}   $1"
    else
        echo "${red}FAIL${plain} $1: expected [$2], got [$3]"
        fails=$((fails + 1))
    fi
}
run() { timeout 20 "$S" . -- "$@" 2>&1; }
# (what cat says of PRODUCT; not what the makers' do, at the same time)
error() { run sh -c "cat $1 2> error" > /dev/null || true; cat error; }

check "made on demand" "3 2
makerfs: made 2 (0 the same), 0 fresh" "$(run cat count/names.txt)"
check "kept" "3 2
makerfs: made 0 (0 the same), 2 fresh" "$(run cat count/names.txt)"
touch inputs/names.txt
check "early cutoff" "3 2
makerfs: made 1 (1 the same), 1 fresh" "$(run cat count/names.txt)"
echo bob >> inputs/names.txt
check "changed input" "4 2
makerfs: made 2 (0 the same), 0 fresh" "$(run cat count/names.txt)"
echo '# comment' >> 'upper/(maker)/make'
check "changed maker" "4 2
makerfs: made 1 (1 the same), 1 fresh" "$(run cat count/names.txt)"
check "no such name" "cat: count/nope.txt: No such file or directory
makerfs: made 0 (0 the same), 0 fresh" "$(run cat count/nope.txt || true)"
check "a product is read-only" "sh: 1: cannot create upper/names.txt: Read-only file system" \
    "$(run sh -c 'echo x > upper/names.txt' | head -1 || true)"
check "readers share a production" "2 0
2 0
makerfs: made 2 (0 the same), 0 fresh" "$(run sh -c 'cat count/two.txt & cat count/two.txt & wait')"
check "a python reader" "['ADA', 'ALAN', 'GRACE', 'BOB']" \
    "$(run python3 -c 'print(open("upper/names.txt").read().split())' | head -1)"
check "a cycle" "cat: loop/a: Resource deadlock avoided" "$(error loop/a)"
# maker.py: loaded once, forked for each product
# (the files a product read; not that its maker has no __pycache__, nor
# what Python lists to find its modules)
reads() { # PRODUCT: the files (its maker's loading's too)
    python3 - "$t" "$1" <<'EOF'
import sys
top, product = sys.argv[1:]
units, deps = {}, {}
for line in open(".makerfs/deps"):
    match line.rstrip("\n").split(" ", 5):
        case ["U", u, kind, _, stamp, path]:
            units[u] = kind, path.removeprefix(top + "/"), stamp
            deps.pop(u, None)
        case ["R", *_]:
            _, u, *read = line.split()
            deps[u] = [r.split(":")[0] for r in read]
def files(u):
    for d in deps[u]:
        kind, path, stamp = units[d]
        if kind == "L":
            yield from files(d)
        elif kind in "SP" and stamp != "dir" and not any(x in path for x in ("__pycache__", "(listing)", ".makerfs")) and path != "lib":
            yield path
for path in sorted({p for u, (k, p, _) in units.items() if (k, p) == ("P", product) for p in files(u)}):
    print(path)
EOF
}
maker() { # DIR: its maker.py, from stdin
    mkdir -p "$1/(maker)"
    cat > "$1/(maker)/maker.py"
}
check "maker.py" "1 1
2 2
makerfs: made 2 (0 the same), 0 fresh" "$(run cat lines/n1.txt lines/n2.txt)"
check "  no such name" "cat: lines/nope: No such file or directory" "$(run cat lines/nope | head -1)"
check "  its code read by each" "inputs/n2.txt
lines/(maker)/maker.py" "$(reads lines/n2.txt)"
check "  loaded again when its code changes" "makerfs: load lines
3 3
makerfs: reload lines
makerfs: load lines
1 1" "$(timeout 20 "$S" --trace . -- sh -c 'cat lines/n3.txt; echo "# x" >> "lines/(maker)/maker.py"; cat lines/n1.txt' 2>&1 | grep -E 'load|^[0-9] ')"
check "  reads by its threads" "6 6
lines/n1.txt
lines/n2.txt
lines/n3.txt
total/(maker)/maker.py" "$(run cat total/3 | head -1; reads total/3)"
maker state <<'EOF'
import helper
seen = []
def produce(name, out):
    seen.append(name)
    open(out, "w").write(f"{seen} {helper.x}\n")
EOF
echo 'x = 1' > 'state/(maker)/helper.py'
check "  nothing kept from one to the next" "['a'] 1
['b'] 1" "$(run cat state/a state/b | head -2)"
echo 'x = 2' > 'state/(maker)/helper.py'
check "  a module of its changed" "['a'] 2" "$(run cat state/a | head -1)"
maker cmds <<'EOF'
import subprocess
def produce(name, out):
    cmd = {"plain": [], "timeout": ["timeout", "5"], "setsid": ["setsid", "-w"]}[name]
    with open(out, "w") as o:
        subprocess.run([*cmd, "cat", f"../inputs/{name}.txt"], stdout=o, check=True)
EOF
for n in plain timeout setsid; do echo $n > inputs/$n.txt; done
check "  reads by what it runs, in groups of their own too, at once" "plain
setsid
timeout
cmds/(maker)/maker.py
inputs/plain.txt
cmds/(maker)/maker.py
inputs/timeout.txt
cmds/(maker)/maker.py
inputs/setsid.txt" "$(run sh -c 'for n in plain timeout setsid; do cat cmds/$n & done; wait' | grep -v '^makerfs' | sort
    for n in plain timeout setsid; do reads cmds/$n; done)"
maker left <<'EOF'
import subprocess, time
def produce(name, out):
    s = "sleep 0.3; cat ../inputs/names.txt"
    subprocess.Popen(["setsid", "sh", "-c", s] if name == "session" else ["sh", "-c", s])
    time.sleep(0.1)
    open(out, "w").write("made\n")
EOF
check "  what it leaves running is killed" "made
made" "$(run sh -c 'cat left/group left/session; sleep 0.6' | grep -E '^made|cat:|ADA|ada' | sed 's/^sh: 1: //')"
maker twice <<'EOF'
rule = open("../inputs/rule").read()
def produce(name, out):
    open("../inputs/rule", "w").write("new")
    open(out, "w").write(rule + open("../inputs/rule").read() + "\n")
EOF
echo old > inputs/rule
check "  a file read as it loads, changed since: made again" "old
new
newnew" "$(run cat twice/a | grep -v '^makerfs'; run cat twice/a | grep -v '^makerfs')"
maker ring <<'EOF'
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
def produce(name, out):
    other = "b" if name == "a" else "a"
    with ThreadPoolExecutor() as pool:
        Path(out).write_text("".join(pool.map(Path.read_text, map(Path, [other, "../lines/n1.txt", "../lines/n2.txt"]))))
EOF
check "  a cycle, through threads" "cat: ring/a: Resource deadlock avoided" "$(error ring/a)"
maker self <<'EOF'
text = open("../self/a").read()
def produce(name, out):
    open(out, "w").write(text)
EOF
check "  a cycle, as it loads" "cat: self/a: Resource deadlock avoided" "$(error self/a)"
maker broken <<'EOF'
def produce(name, out)
EOF
check "  one that doesn't load" "cat: broken/a: Input/output error" "$(error broken/a)"
maker killed <<'EOF'
import os, signal
def produce(name, out):
    if name == "a":
        os.kill(os.getpid(), signal.SIGKILL)
    open(out, "w").write("made\n")
EOF
check "  one killed, and the next" "cat: killed/a: Input/output error
made" "$(run cat killed/a killed/b | grep -v '^makerfs' | sort)"
# listings
maker list <<'EOF'
from pathlib import Path
def names():
    return [p.stem for p in Path("../inputs").glob("w*.txt")]
def produce(name, out):
    Path(out).write_text(Path(f"../inputs/{name}.txt").read_text())
EOF
maker all <<'EOF'
from pathlib import Path
def produce(name, out):
    Path(out).write_text("".join(f"{p.name}={p.read_text()}" for p in sorted(Path("../list").iterdir()) if p.is_file()))
EOF
echo 1 > inputs/w1.txt
echo 2 > inputs/w2.txt
check "a listing" "(maker)
w1
w2
makerfs: made 0 (0 the same), 0 fresh" "$(run ls list)"
check "  one not made yet, outside" "cat: list/w1: Permission denied" "$(cat list/w1 2>&1 || true)"
check "  and in here" "1" "$(run cat list/w1 | head -1)"
check "  read by a maker" "w1=1
w2=2
makerfs: made 2 (0 the same), 1 fresh" "$(run cat all/x)"
check "  kept" "makerfs: made 0 (0 the same), 3 fresh" "$(run cat all/x | tail -1)"
echo 3 > inputs/w3.txt
check "  one more" "w1=1
w2=2
w3=3
makerfs: made 2 (0 the same), 2 fresh" "$(run cat all/x)"
rm inputs/w1.txt
check "  one fewer" "w2=2
w3=3
makerfs: made 1 (0 the same), 2 fresh
(maker)
w2
w3" "$(run cat all/x; ls list)"
echo mine > list/w0
check "  a file put there by hand" "mine
(maker)
w0
w2
w3" "$(run sh -c 'cat list/w0; ls list' | grep -v '^makerfs')"

# templates
mkdir -p 'class/<student>/hw/<n>'
echo 'ada
bob' > inputs/roll
echo 10 > 'class/<student>/hw/points'
maker 'class/<student>' <<'EOF'
import os
from pathlib import Path
def instances():
    return Path("../inputs/roll").read_text().split()
def names():
    return ["who"]
def produce(name, out):
    if name != "who":
        raise SystemExit(2)
    Path(out).write_text(f"I am {os.environ['student']}\n")
EOF
maker 'class/<student>/hw/<n>' <<'EOF'
import os
from pathlib import Path
def instances():
    return ["1", "2"]
def names():
    return ["grade"]
def produce(name, out):
    Path(out).write_text(f"{os.environ['student']} {os.environ['n']} {Path('../points').read_text()}")
EOF
check "a template's instances" "<student>
ada
bob" "$(run ls class | grep -v '^makerfs')"
check "  its maker, in each" "I am ada
I am bob
makerfs: made 2 (0 the same), 0 fresh" "$(run cat class/ada/who class/bob/who)"
check "  one in another" "bob 2 10" "$(run cat class/bob/hw/2/grade | head -1)"
check "    asked for first" "bob 1 10" "$(rm -rf class/ada class/bob .makerfs; run cat class/bob/hw/1/grade | head -1)"
check "  no such instance" "cat: class/eve/who: No such file or directory" "$(error class/eve/who)"
check "  cd" "I am ada" "$(rm -rf class/ada class/bob .makerfs; run sh -c 'cd class/ada && cat who' | head -1)"
check "  a glob" "I am ada
I am bob" "$(run sh -c 'cat class/*/who' | grep -v '^makerfs')"
echo 20 > 'class/<student>/hw/points'
check "  a file of the template's changed" "bob 1 20" "$(run cat class/bob/hw/1/grade | head -1)"
check "  a shell script's too" "I am ada" "$(MAKERFS_NO_FORK=1; export MAKERFS_NO_FORK
    printf '#!/bin/sh\ncat ../inputs/roll > "$OUT"\n' > 'class/<student>/(maker)/instances'
    printf '#!/bin/sh\necho "I am $student" > "$OUT"\n' > 'class/<student>/(maker)/make'
    chmod +x 'class/<student>/(maker)/instances' 'class/<student>/(maker)/make'
    run cat class/ada/who | head -1)"
maker report <<'EOF'
from pathlib import Path
def produce(name, out):
    Path(out).write_text("".join(p.read_text() for p in sorted(Path("../class").glob("*/who"))))
EOF
maker one <<'EOF'
from pathlib import Path
def produce(name, out):
    Path(out).write_text(Path("../class/ada/who").read_text())
EOF
run cat report/x one/x > /dev/null
echo cyd >> inputs/roll
check "  one more: what listed them is made again" "I am ada
I am bob
I am cyd
makerfs: made 2 (0 the same), 2 fresh" "$(run cat report/x)"
check "    and what only read another isn't" "I am ada
makerfs: made 0 (0 the same), 2 fresh" "$(run cat one/x)"
echo bob > inputs/roll
check "  one gone" "cat: one/x: Input/output error
I am bob" "$(error one/x; run cat report/x | head -1; ls class | grep ada)"
echo mine > class/bob/note
echo cyd > inputs/roll
run ls class > /dev/null
check "    its directory's gone, with what people put in it" "0" "$(ls class | grep -c bob)"
echo bob > inputs/roll
check "    and back if it is" "mine" "$(run cat class/bob/note | head -1)"
echo 'x
../y' > inputs/roll
check "  a bad name" "cat: class/x/who: Input/output error" "$(error class/x/who)"
echo bob > inputs/roll
maker slow <<'EOF'
import time
from pathlib import Path
def produce(name, out):
    if name == "one":
        time.sleep(0.2)
        Path(out).write_text(Path("../inputs/roll").read_text())
    else:
        Path(out).write_text(Path("one").read_text())
EOF
run cat slow/a slow/b > /dev/null
touch inputs/roll
maker writes <<'EOF'
from pathlib import Path
def produce(name, out):
    n = Path("../inputs/n").read_text() + "+"
    Path("../inputs/n").write_text(n)
    Path(out).write_text(n + "\n")
EOF
echo -n 0 > inputs/n
check "a maker that writes what it reads: made once a run" "0+
0++" "$(run cat writes/x | head -1; run cat writes/x | head -1)"
check "what two wait for, made again the same: neither is" "makerfs: made 1 (1 the same), 2 fresh" \
    "$(run sh -c 'cat slow/a & cat slow/b & wait' | tail -1)"

# products that are directories
echo 1 > inputs/v
maker box <<'EOF'
import os
from pathlib import Path
def names():
    return ["git/", "head"]
def produce(name, out):
    if name == "git":
        v = Path("../inputs/v").read_text()
        os.makedirs(f"{out}/refs/heads")
        Path(out, "refs/heads/master").write_text(v)
        os.symlink("refs/heads/master", f"{out}/HEAD")
    elif name == "head":
        Path(out).write_text(Path("git/HEAD").read_text())
    else:
        raise SystemExit(2)
EOF
check "a directory, not made until it's asked for" "git
head
makerfs: made 0 (0 the same), 0 fresh" "$(run ls box | grep -vF '(maker)')"
check "  closed to who's outside" "d---------" "$(stat -c %A box/git)"
check "  made by a path in it" "1
makerfs: made 2 (0 the same), 0 fresh" "$(run cat box/head)"
check "  read as one" "box/(maker)/maker.py box/git" "$(reads box/head | LC_ALL=C sort | xargs)"
check "  kept" "1
makerfs: made 0 (0 the same), 2 fresh" "$(run cat box/head)"
check "  listed, with nothing in it made" "HEAD
refs" "$(run ls box/git | head -2)"
check "  worked in" "1" "$(run sh -c 'cd box/git/refs && cat heads/master' | head -1)"
check "  can't be written in" "sh: 1: cannot create box/git/x: Read-only file system" \
    "$(run sh -c 'echo x > box/git/x' | head -1)"
touch inputs/v
check "  made again the same" "1
makerfs: made 1 (1 the same), 1 fresh" "$(run cat box/head)"
echo 2 > inputs/v
check "  made again, different" "2
makerfs: made 2 (0 the same), 0 fresh" "$(run cat box/head)"
mkdir lib
echo 'word = "one"' > lib/shared.py
maker uses <<'EOF'
from pathlib import Path
from shared import word
def produce(name, out):
    Path(out).write_text(word + "\n")
EOF
check "what makers share, in lib" "one" "$(run cat uses/x | head -1)"
echo 'word = "two"' > lib/shared.py
check "  is read as the rest is" "two" "$(run cat uses/x | head -1)"
echo 1 > 'uses/(maker)/version'
run cat uses/x > /dev/null
echo '# a comment' >> lib/shared.py
check "  but not if the maker says its version" "makerfs: made 0 (0 the same), 1 fresh" "$(run cat uses/x | tail -1)"
echo 'word = "three"' > lib/shared.py
echo 2 > 'uses/(maker)/version'
check "    which is another now" "three" "$(run cat uses/x | head -1)"
check "  nothing in it but that" "cat: box/git/nope: No such file or directory" "$(error box/git/nope)"
maker box <<'EOF'
from pathlib import Path
def names():
    return ["git"]
def produce(name, out):
    Path(out).write_text("a file\n")
EOF
check "  now a file" "a file" "$(run cat box/git | head -1)"
check "  and what's not listed has gone" "(maker) git" "$(run ls box | grep -v ^makerfs | xargs)"

# instances people make, links, and what's read unrecorded
mkdir -p 'runs/<test>/<n>/(maker)' 'runs/<test>/(maker)'
touch 'runs/<test>/<n>/(maker)/mkdir' 'runs/<test>/(maker)/mkdir'
echo 5 > inputs/fixed
cat > 'runs/<test>/<n>/(maker)/maker.py' <<'EOF'
import os
from pathlib import Path
def names():
    return ["out"]
def produce(name, out):
    if name != "out":
        raise SystemExit(2)
    fixed = Path("../../../.makerfs/unrecorded/inputs/fixed").read_text()
    Path(out).write_text(f"{os.environ['test']} {os.environ['n']} {fixed}")
EOF
check "a directory no one's made" "cat: runs/a/0/out: No such file or directory" "$(error runs/a/0/out)"
check "  and once someone has" "a 0 5" "$(run sh -c 'mkdir -p runs/a/0 && cat runs/a/0/out' | head -1)"
mkdir -p runs/b/7
check "  outside, even" "b 7 5" "$(run cat runs/b/7/out | head -1)"
check "  listed, and what's in one" "0 out" "$(run sh -c 'ls runs/a | grep -v "(\|<"; ls runs/a/0' | grep -v '(maker)\|makerfs' | xargs)"
echo 6 > inputs/fixed
check "  what it read unrecorded changed: it stays" "a 0 5
makerfs: made 0 (0 the same), 1 fresh" "$(run cat runs/a/0/out)"
check "  removed, and made again, in one go" "a 0 5
a 0 6" "$(run sh -c 'cat runs/a/0/out; rm -r runs/a/0; mkdir runs/a/0; cat runs/a/0/out' | head -2)"
# (rm looks at each file again before it removes it, if it might ask)
cat > terminal.py <<'EOF'
import os, pty, sys
sys.exit(os.waitstatus_to_exitcode(pty.spawn(sys.argv[1:])))
EOF
check "    in a terminal too" "gone" \
    "$(timeout 20 python3 terminal.py "$S" . -- sh -c 'cat runs/a/0/out; rm -r runs/a/0 && echo gone; mkdir runs/a/0; cat runs/a/0/out' < /dev/null 2>&1 | tr -d '\r' | grep 'gone\|rm:')"
# a shell at a terminal: it can read it, and Ctrl-C is for what it runs
cat > typed.py <<'EOF'
import os, pty, select, sys, time
pid, fd = pty.fork()
if pid == 0:
    os.environ["PS1"] = "> "
    os.execv(sys.argv[1], [sys.argv[1], ".", "--", "bash", "--norc", "--noprofile", "-i"])
out = b""
def until(text):
    end = time.time() + 5
    while text not in out[seen:] and time.time() < end:
        if select.select([fd], [], [], 0.1)[0]:
            try:
                data = os.read(fd, 4096)
            except OSError:
                return
            globals()["out"] += data
    if text not in out[seen:]:
        print("no", text)
        os.kill(pid, 9)
        sys.exit(1)
seen = 0
until(b"> ")
for typed, then in [
    (b"echo up $((40 + 2))\n", b"up 42"),
    (b"echo go $((1 + 1)); sleep 60\n", b"go 2"),
    (b"\x03", b"> "),
    (b"echo still $((40 + 3))\n", b"still 43"),
    (b"exit 7\n", b"makerfs: made"),
]:
    seen = len(out)
    os.write(fd, typed)
    until(then)
print("exit", os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))
EOF
check "a shell at a terminal" "exit 7" "$(timeout 30 python3 typed.py "$S" 2>&1)"
ln -s runs/a/0 at
maker links <<'EOF'
import os
from pathlib import Path
def produce(name, out):
    if name == "latest":
        os.mkdir(out)
        os.symlink("../../at", f"{out}/a")
    else:
        Path(out).write_text(Path("latest/a/out").read_text())
EOF
check "through links, a product's and a person's" "a 0 6" "$(run cat links/x | head -1)"
check "  each read" "at/(link) links/(maker)/maker.py links/latest runs/a/0/out" "$(reads links/x | LC_ALL=C sort | xargs)"
ln -sfn runs/b/7 at
check "  pointed elsewhere" "b 7 5" "$(run cat links/x | head -1)"
check "  a look at a link isn't one at what it's to" "../../at" "$(run readlink links/latest/a | head -1)"
ln -s round round
check "  in circles" "cat: round: Too many levels of symbolic links" "$(error round | sed 's/: Symbolic link loop/: Too many levels of symbolic links/')"
maker() { # DIR: its make, a shell script's line
    mkdir -p "$1/(maker)"
    printf '#!/bin/sh\n%s\n' "$2" > "$1/(maker)/make"
    chmod +x "$1/(maker)/make"
}
maker p 'cat ../q/x > "$OUT"'
maker q 'echo 1 > "$OUT"'
run cat p/x > /dev/null
maker q 'cat ../p/x > "$OUT"'
check "a cycle, with what was read before" "cat: p/x: Resource deadlock avoided" "$(error p/x)"
maker p 'echo 2 > "$OUT"'
run cat q/x > /dev/null
maker p 'cat ../q/x > "$OUT"'
maker q 'echo 3 > "$OUT"'
check "  none, if it's the other way round now" "3" "$(run cat p/x | head -1)"
mkdir -p 'bg/(maker)'
printf '#!/bin/sh\nsetsid sh -c "sleep 0.3; cat ../inputs/names.txt" &\nsleep 0.1; echo made > "$OUT"\n' > 'bg/(maker)/make'
chmod +x 'bg/(maker)/make'
check "what a maker leaves running is killed" "made" "$(run sh -c 'cat bg/a; sleep 0.6' 2>&1 | grep -E '^made|cat:' | sed 's/^sh: 1: //')"
# what leaves its job's process group is still its job's, and ends with it
# (the next job has the same worker; what's left would read what it reads)
escape='setsid sh -c "sleep 0.3; cat ../inputs/secret; sleep 98.7" &'
maker out1 "case \$1 in left) $escape sleep 0.1;; *) sleep 0.6;; esac; echo made > \"\$OUT\""
echo s > inputs/secret
check "what's left of a job isn't the next one's" "out1/(maker)/make" "$(run sh -c 'cat out1/left; cat out1/next' > /dev/null; reads out1/next)"
check "  nor does it go on" "" "$(run sh -c 'cat out1/left; sleep 0.1; pgrep -fx "sleep 98.7|sh -c sleep 0.3; cat ../inputs/secret; sleep 98.7"' | grep '^[0-9]' || true)"
maker out2 '(setsid sh -c "cat ../inputs/secret > ../inputs/got" &) ; sleep 0.2; echo made > "$OUT"'
run cat out2/x > /dev/null
check "  an orphan's reads, while its job runs, are its job's" "inputs/secret
out2/(maker)/make" "$(reads out2/x)"
mkdir -p 'out3/(maker)'
cat > 'out3/(maker)/maker.py' <<'EOF'
import os, subprocess, time
def produce(name, out):
    s = "cat ../inputs/secret > ../inputs/got" if name == "x" else "sleep 98.6"
    subprocess.run(["sh", "-c", f"(setsid sh -c '{s}; true' &)"])
    time.sleep(0.2)
    open(out, "w").write("made\n")
EOF
run cat out3/x > /dev/null
check "    of a maker.py's too" "inputs/secret
out3/(maker)/maker.py" "$(reads out3/x)"
check "    which ends with it" "" "$(run sh -c 'cat out3/left; sleep 0.1; pgrep -fx "sleep 98.6"' | grep '^[0-9]' || true)"
# two on one tree: the second waits
maker two 'cat ../inputs/two.txt > "$OUT"'
run sh -c 'echo > began; sleep 1' > first &
while [ ! -e began ]; do sleep 0.05; done
check "another makerfs on the tree waits" "makerfs: waiting for another makerfs on this tree to end
x
y
makerfs: made 1 (0 the same), 0 fresh" "$(run cat two/a)"
wait
echo z > inputs/two.txt
check "  and what it made is made again" "z" "$(run cat two/a | head -1)"
rm began
timeout 20 "$S" . -- sh -c 'echo $PPID > began; exec sleep 97.5' 2> /dev/null &
while [ ! -s began ]; do sleep 0.05; done
kill -9 "$(cat began)"
check "  not for one that was killed, though what it ran goes on" "z" "$(run cat two/a | head -1)"
wait || true
pkill -fx "sleep 97.5" || true
check "  nor for the one it's in: it's refused" "makerfs: can't be run under makerfs" "$(run "$S" . -- true | head -1)"
rm -f upper/names.txt count/names.txt
check "mdeps" "count/names.txt
  count/(maker)/make
  upper/names.txt
    inputs/names.txt
    upper/(maker)/make" "$(run cat count/names.txt > /dev/null; "$here/tools/mdeps" . count/names.txt)"
check "  the other way" "upper/(maker)/make
  upper/names.txt
    count/names.txt" "$("$here/tools/mdeps" --up . 'upper/(maker)/make')"
check "outside, as last made" "4 2" "$(cat count/names.txt)"

# the demo
if command -v gcc > /dev/null; then
    cp -r "$here/demo/c" "$t/c"
    cd "$t/c"
    checks() { run grep -rh . check --exclude-dir='(maker)' | sort | xargs; }
    check "a C program" "makerfs: made 6 (0 the same), 0 fresh pass pass" "$(checks)"
    echo '// a comment' >> src/greet.c
    check "  a comment: the object's the same" "makerfs: made 1 (1 the same), 5 fresh pass pass" "$(checks)"
    echo 1.1 > version
    check "  the source of a header that's made" "makerfs: made 5 (2 the same), 1 fresh pass pass" "$(checks)"
    check "    is in what's built" "1.1" "$(run bin/hello --version | head -1)"
    sed -i s/Hello/Hi/ src/greet.h
    check "  a header changed, and a check fails" "> Hi, ada!" "$(run cat check/two | grep ada | tail -1)"
    echo 'int x = ;' > src/more.c
    check "  a new source, which doesn't compile" "cat: check/two: Input/output error" "$(run cat check/two | grep ^cat)"
    rm src/more.c
    check "    and once it's gone" "pass" "$(run cat check/none | head -1)"
    cd "$t"
fi
[ "$fails" = 0 ] && echo "${green}all passed${plain}" || { echo "${red}$fails failed${plain}"; exit 1; }
