"""A tool's settings, in four layers, each over the ones before it:

  1. TOOL.toml beside the tool (mtop.toml beside mtop, ...): every
     setting, with its value. The tool has none of its own: one missing
     here, or one here that isn't the tool's, is an error. Its settings
     are a case class in schema/formats.scala (Mtop, ...), from which
     TOOL.toml is generated, and tools/mformats.py, which decodes them.
  2. ./local.toml, its [TOOL] table: this directory's own. Its tables are
     the programs' (mformats.TOOLS), and no other.
  3. The environment: TOOL.KEY=VALUE (env mpod.keep=5 mpod ...: env, as the
     shell won't take a name with a dot).
  4. The command line.

A key is the long option's name (keep-days), or, for a short option, what
it sets (-L: depth), or the argument given by place (mount, store). Each
layer's value must be of the type TOOL.toml's is: true or false, a number,
a string, or an array. In the environment, VALUE is as TOML would write it
(true, 5, ["a", "b"]), but a string is as it is (no quotes), and an array
may be one string alone. "" is a setting not set (no mount given, say);
what that means is the tool's, and TOOL.toml says.

An array given in a layer is that layer's alone: not added to. The
arguments given by place on the command line are its alone: given any of
them, the others are TOOL.toml's again. Relative paths are from where the
tool is run (where local.toml is).

Loaded by the tools from beside them (they're run with python3 -P, so they
add their own directory to sys.path first); installed with them.

Run, python3 mconfig.py [TOOL.toml...] prints a local.toml to start
from: a [TOOL] table for each (by default, every TOOL.toml beside it, and
makerfs.toml beside it or above it, as in the source tree), each setting
in it, as TOOL.toml says it, commented out:

  python3 tools/mconfig.py > local.toml
"""

import argparse
import os
import sys
import tomllib
from collections.abc import Callable
from pathlib import Path
from typing import Any, NoReturn

import mformats

LOCAL = Path("local.toml")


class Error(Exception):
    pass


def _key(a: argparse.Action) -> str:
    return a.dest.replace("_", "-")


def _typed(base: Any, value: Any, where: str) -> Any:
    """`value`, checked against `base`, TOOL.toml's"""

    def number(v: Any) -> bool:
        return isinstance(v, (int, float)) and not isinstance(v, bool)

    ok = (
        isinstance(value, bool)
        if isinstance(base, bool)
        else number(value)
        if number(base)
        else isinstance(value, list)
        if isinstance(base, list)
        else isinstance(value, str)
    )
    if not ok:
        kind = (
            "true or false"
            if isinstance(base, bool)
            else "a number"
            if isinstance(base, (int, float))
            else "an array"
            if isinstance(base, list)
            else "a string"
        )
        raise Error(f"{where}: {kind}, as its default is, not {value!r}")
    return value


def _from_env(base: Any, text: str, where: str) -> Any:
    if isinstance(base, str):
        return text
    if isinstance(base, list) and not text.lstrip().startswith("["):
        return [text]
    try:
        value = tomllib.loads(f"v = {text}")["v"]
    except ValueError:
        raise Error(f"{where}: {text!r} isn't {'an array' if isinstance(base, list) else 'a TOML value'}")
    return _typed(base, value, where)


def read(file: Path) -> dict[str, Any]:
    try:
        return tomllib.loads(file.read_text())
    except (OSError, ValueError) as e:
        raise Error(f"{file}: {e}")


def layers(name: str, home: Path) -> tuple[dict[str, Any], dict[str, Any]]:
    """(TOOL.toml's, and what's over it: ./local.toml's [TOOL], then the
    environment's TOOL.KEY); raises Error"""
    base_file = home / f"{name}.toml"
    base = read(base_file)
    settings = dict(base)
    if LOCAL.is_file():
        tables = read(LOCAL)
        # (a table of a program's alone, so a misspelled one isn't missed)
        other = sorted(set(tables) - set(mformats.TOOLS))
        if other:
            raise Error(f"{LOCAL}: [{other[0]}]: not one of the programs' ({', '.join(mformats.TOOLS)})")
        local = tables.get(name, {})
        if not isinstance(local, dict):
            raise Error(f"{LOCAL}: {name}: a table, [{name}]")
        for k, v in local.items():
            if k not in base:
                raise Error(f"{LOCAL}: [{name}] {k}: not one of {name}'s (see {base_file})")
            settings[k] = _typed(base[k], v, f"{LOCAL}: [{name}] {k}")
    for var, text in sorted(os.environ.items()):
        if var.startswith(f"{name}."):
            k = var[len(name) + 1 :]
            if k not in base:
                raise Error(f"${var}: {k} isn't one of {name}'s (see {base_file})")
            settings[k] = _from_env(base[k], text, f"${var}")
    return base, settings


def settings(
    ap: argparse.ArgumentParser, name: str, line: dict[str, Any], placed: list[str], placed_given: bool
) -> dict[str, Any]:
    """the four layers' settings, `line` the command line's (by key);
    `placed`, the keys of what's given by place, which are TOOL.toml's
    unless the command line gives them, if it gives any of them"""

    def fail(why: str) -> NoReturn:
        ap.error(why)

    home = Path(sys.argv[0]).resolve().parent
    try:
        base, merged = layers(name, home)
    except Error as e:
        fail(str(e))
    keys = {_key(a) for a in ap._actions if a.dest not in ("help", "positionals")} | set(placed)
    missing = sorted(keys - set(base))
    if missing:
        fail(f"{home / (name + '.toml')}: no {', '.join(missing)}: it has every setting")
    extra = sorted(set(base) - keys)
    if extra:
        fail(f"{home / (name + '.toml')}: {', '.join(extra)}: not one of {name}'s")
    if placed_given:
        merged.update({k: base[k] for k in placed})
    merged.update(line)
    return merged


def _merged(
    ap: argparse.ArgumentParser, name: str, required: tuple[str, ...]
) -> tuple[dict[str, Any], dict[str, argparse.Action]]:
    """the four layers' settings (by key), and ap's actions (by key)"""
    assert ap.argument_default is argparse.SUPPRESS, "TOOL.toml has the defaults"
    line = vars(ap.parse_args())
    actions = {_key(a): a for a in ap._actions if a.dest != "help"}
    placed = [k for k, a in actions.items() if not a.option_strings]
    s = settings(ap, name, {k.replace("_", "-"): v for k, v in line.items()}, placed, any(k in line for k in placed))
    for k in required:
        if s[k] in ("", []):
            ap.error(f"{k} is required: on the command line, in {LOCAL} ([{name}] {k} = ...), or as {name}.{k}=...")
    return s, actions


def load[T](
    ap: argparse.ArgumentParser, name: str, decode: Callable[[Any, str], T], required: tuple[str, ...] = ()
) -> T:
    """ap's settings, in the four layers, as `decode` has them: a format's
    from_json (tools/mformats.py, generated from schema/formats.scala,
    where the tool's settings are a case class). TOOL.toml is decoded
    first, by itself: each setting there, of its type, and no other. ap
    is made with argument_default=argparse.SUPPRESS (its defaults are
    TOOL.toml's), its arguments given by place optional (nargs="?"), each
    of the type decode takes (a path's a str); `required` are the keys
    that must be set ("" isn't, and is kept: a setting not set) once all
    four are read."""
    home = Path(sys.argv[0]).resolve().parent
    base_file = home / f"{name}.toml"
    try:
        decode(read(base_file), f"{base_file}: {name}")
    except (Error, ValueError) as e:
        ap.error(str(e))
    s, _ = _merged(ap, name, required)
    try:
        return decode(s, name)
    except ValueError as e:
        ap.error(str(e))


def skeleton(files: list[Path]) -> str:
    """local.toml, a [TOOL] table each for files (TOOL.toml), its settings
    commented out: TOOL.toml but its opening comment, a setting's line
    behind a #"""
    out = [
        "# local.toml: this directory's settings, a [TOOL] table each, over",
        "# TOOL.toml's (see mconfig.py). Uncomment what's to differ.",
    ]
    for f in files:
        read(f)  # (one that isn't TOML: said)
        lines = f.read_text().splitlines()
        # (its opening comment: what's said of the layers, said here)
        while lines and lines[0].startswith("#"):
            lines.pop(0)
        out += ["", f"[{f.stem}]"]
        out += [ln if ln.startswith("#") or not ln.strip() else f"# {ln}" for ln in lines]
    while out[-1] == "":
        out.pop()
    return "\n".join(out) + "\n"


def main() -> None:
    here = Path(__file__).resolve().parent
    files = [Path(f) for f in sys.argv[1:]]
    if not files:
        made = [p / "makerfs.toml" for p in (here, here.parent) if (p / "makerfs.toml").is_file()]
        files = made[:1] + sorted(p for p in here.glob("*.toml") if p.name != "makerfs.toml")
    try:
        sys.stdout.write(skeleton(files))
    except Error as e:
        sys.exit(f"mconfig: {e}")


if __name__ == "__main__":
    main()
