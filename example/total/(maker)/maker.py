# total/N: the sums of lines/n1.txt to lines/nN.txt, read all at once, by
# threads: each open waits until its file is made, so one after another
# they'd be made one after another
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


def produce(name: str, out: str) -> None:
    if not name.isdigit():
        sys.exit(2)
    paths = [Path(f"../lines/n{i + 1}.txt") for i in range(int(name))]
    with ThreadPoolExecutor(32) as pool:
        counts = [text.split() for text in pool.map(Path.read_text, paths)]
    Path(out).write_text(f"{sum(int(a) for a, _ in counts)} {sum(int(b) for _, b in counts)}\n")
