# lines/NAME: how many lines and words inputs/NAME has
import os
import sys


def produce(name: str, out: str) -> None:
    if not os.path.exists(f"../inputs/{name}"):
        sys.exit(2)
    with open(f"../inputs/{name}") as f:
        text = f.read()
    with open(out, "w") as o:
        o.write(f"{len(text.splitlines())} {len(text.split())}\n")
