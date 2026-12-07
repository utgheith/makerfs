#!/bin/bash
# tools/typecheck.sh [TREE...]: checks the Python's types, strictly: the
# makers' library (py/makerfs.py), every maker in each TREE (by default,
# example/; with what it imports from beside it), and the runners in them
# (runner, and runner.py: a grader's, say).
# Needs mypy ($MYPY, or mypy on the PATH). As Python 3.12, the oldest
# makers run on (an image's): what's newer is flagged here, not there.
#
# A maker directory, (maker)/, isn't a name Python imports, and maker.py
# imports what's beside it relatively (from . import cpus): so each is
# checked as a copy, a package of its own, and what's found is said of the
# original.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
mypy=${MYPY:-mypy}
command -v "$mypy" > /dev/null || { echo "tools/typecheck.sh needs mypy (or \$MYPY)"; exit 2; }
if [ $# = 0 ]; then trees=("$here/example"); else trees=("$@"); fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

failed=0
"$mypy" --strict --python-version 3.12 --no-error-summary "$here/py/makerfs.py" | sed "s#^$here/##" || failed=1
n=0
while IFS= read -r -d '' m; do
  d=$(dirname "$m")
  n=$((n + 1))
  pkg="$tmp/m$n/maker$n"
  mkdir -p "$pkg"
  cp "$d"/*.py "$pkg/"
  touch "$pkg/__init__.py"
  rel=${d#"$PWD/"}
  (cd "$tmp/m$n" && MYPYPATH="$here/py" "$mypy" --strict --python-version 3.12 --no-error-summary --cache-dir "$tmp/cache" -p "maker$n") |
    sed "s#^maker$n/#$rel/#" | grep -v "__init__.py" || true
  # (mypy's exit status, through the pipe)
  [ "${PIPESTATUS[0]}" = 0 ] || failed=1
done < <(find "${trees[@]}" -path '*(maker)/maker.py' -print0 | sort -z)
r=0
while IFS= read -r -d '' f; do
  r=$((r + 1))
  "$mypy" --strict --python-version 3.12 --no-error-summary --cache-dir "$tmp/cache" "$f" | sed "s#^$PWD/##"
  [ "${PIPESTATUS[0]}" = 0 ] || failed=1
done < <(find "${trees[@]}" \( -name runner -o -name runner.py \) -type f -print0 | sort -z)
[ $failed = 0 ] && echo "typecheck: the library, $n makers and $r runner files: no issues" || { echo "typecheck: issues above"; exit 1; }
