# fuzz.py [ROUNDS [SEED]]: random trees, edits and kills, with what makerfs
# makes checked against what it should be, worked out here.
#
# Product N of p/ reads what the file rules/N says, in order: inputs, other
# products (through a link, some), and a listing of class/, whose instances
# and their products come and go. A rule may change to read others, also
# the other way round: never in a cycle, as a product reads only those of a
# higher rank, and ranks change.
import os
import random
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

rounds = int(sys.argv[1]) if len(sys.argv) > 1 else 100
seed = int(sys.argv[2]) if len(sys.argv) > 2 else random.randrange(1 << 30)
rnd = random.Random(seed)
makerfs = Path(__file__).resolve().parents[1] / "target/release/makerfs"
N = 12
# (in color at a terminal, unless NO_COLOR says not)
COLOR = sys.stdout.isatty() and not os.environ.get("NO_COLOR")
GREEN, RED, PLAIN = ("\033[32m", "\033[31m", "\033[0m") if COLOR else ("", "", "")

MAKER = """
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
def produce(name, out):
    rule = Path(f"../rules/{name}").read_text().split()
    def read(r):
        kind, x = r.split(":")
        match kind:
            case "input": return Path(f"../inputs/{x}").read_text()
            case "product": return Path(x).read_text()
            case "link": return Path(f"../links/{x}").read_text()
            case "who":
                f = Path(f"../class/{x}/who")
                return f.read_text() if f.exists() else "nobody"
            case "class": return ",".join(sorted(p.name for p in Path("../class").iterdir() if p.name[0] != "<"))
            case "fail": raise SystemExit(3)
    if rule and rule[0] == "threads":
        with ThreadPoolExecutor(4) as pool:
            got = list(pool.map(read, rule[1:]))
    else:
        got = [read(r) for r in rule]
    Path(out).write_text("(" + " ".join(got) + ")")
"""
STUDENT = """
import os
from pathlib import Path
def instances(): return Path("../inputs/roll").read_text().split()
def names(): return ["who"]
def produce(name, out):
    if name != "who": raise SystemExit(2)
    Path(out).write_text(os.environ["student"] + Path("../../inputs/0").read_text())
"""

inputs = {str(i): "0" for i in range(4)}
roll: set[str] = {"a", "b"}
rank = list(range(N))
rules: dict[int, list[str]] = {}


def rule(n: int) -> list[str]:
    above = [m for m in range(N) if rank[m] > rank[n]]
    reads = [f"input:{rnd.randrange(4)}" for _ in range(rnd.randrange(3))]
    reads += [
        f"{rnd.choice(['product', 'product', 'link'])}:{m}"
        for m in rnd.sample(above, min(len(above), rnd.randrange(4)))
    ]
    reads += rnd.choice([[], [], [f"who:{rnd.choice('abcd')}"], ["class:all"]])
    rnd.shuffle(reads)
    if rnd.random() < 0.05:
        reads.append("fail:x")
    return (["threads"] if rnd.random() < 0.3 else []) + reads


def should(n: int) -> str | None:
    """what N's to be (None: a failure)"""
    got = []
    for r in rules[n]:
        if r == "threads":
            continue
        kind, x = r.split(":")
        match kind:
            case "input":
                got.append(inputs[x])
            case "product" | "link":
                v = should(int(x))
                if v is None:
                    return None
                got.append(v)
            case "who":
                got.append(x + inputs["0"] if x in roll else "nobody")
            case "class":
                got.append(",".join(sorted(roll)))
            case "fail":
                return None
    return "(" + " ".join(got) + ")"


def write(p: Path, text: str) -> None:
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text)


with tempfile.TemporaryDirectory() as tmp:
    top = Path(tmp)
    write(top / "p/(maker)/maker.py", MAKER)
    write(top / "class/<student>/(maker)/maker.py", STUDENT)
    (top / "links").mkdir()
    for n in range(N):
        (top / f"links/{n}").symlink_to(f"../p/{n}")
        rules[n] = rule(n)
    checked = made = killed = 0
    for i in range(rounds):
        for _ in range(rnd.randrange(4)):
            match rnd.randrange(5):
                case 0 | 1:
                    inputs[rnd.choice("0123")] = str(rnd.randrange(3))
                case 2:
                    n = rnd.randrange(N)
                    rules[n] = rule(n)
                case 3:
                    roll ^= {rnd.choice("abcd")}
                case 4:
                    # (another order: rules that don't keep to it go)
                    a, b = rnd.sample(range(N), 2)
                    rank[a], rank[b] = rank[b], rank[a]
                    for n in range(N):
                        if any(r[:4] in ("prod", "link") and rank[int(r.split(":")[1])] <= rank[n] for r in rules[n]):
                            rules[n] = rule(n)
        files = {top / f"inputs/{k}": v for k, v in inputs.items()} | {top / "inputs/roll": " ".join(sorted(roll))}
        files |= {top / f"rules/{n}": " ".join(r) for n, r in rules.items()}
        for p, text in files.items():
            if not p.exists() or p.read_text() != text:
                write(p, text)
        wanted = rnd.sample(range(N), rnd.randrange(1, N))
        script = (
            "".join(f"(cat p/{n} > {tmp}/out.{n} 2>/dev/null; echo $? > {tmp}/code.{n}) &\n" for n in wanted) + "wait"
        )
        command = [str(makerfs), tmp, "--", "sh", "-c", script]
        if rnd.random() < 0.3:
            run = subprocess.Popen(
                command, cwd=tmp, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True
            )
            time.sleep(rnd.random() * 0.25)
            killed += run.poll() is None
            run.kill()
            run.wait()
        r = subprocess.run(command, cwd=tmp, capture_output=True, text=True, timeout=30)
        for n in wanted:
            v = should(n)
            got = (top / f"out.{n}").read_text() if (top / f"code.{n}").read_text() == "0\n" else None
            if got != v:
                print(f"{RED}seed {seed}, round {i}: p/{n} is {got}, not {v}{PLAIN}; rules {rules}\n{r.stderr[-2000:]}")
                os.kill(os.getpid(), signal.SIGINT) if "-i" in sys.argv else sys.exit(1)
            checked += 1
        # (and again: nothing's made, but what fails)
        r = subprocess.run(command, cwd=tmp, capture_output=True, text=True, timeout=30)
        last = r.stderr.splitlines()[-1]
        made += not last.startswith("makerfs: made 0 ")
    print(
        f"{GREEN}seed {seed}: {rounds} rounds, {checked} products right, {killed} killed, {made} made something again for nothing{PLAIN}"
    )
