#!/bin/bash
# Verifies src/verified_core.rs with Verus: its specs and proofs are in verus! {}
# (from vstd, which rustc builds with them left out). Verus runs on the
# file alone, as a library of its own: it's the crate's one module with
# them, and needs nothing of the rest. With --no-verify (as
# tools/verus-subset.sh), it only checks the code is in the subset Verus
# accepts.
# VERUS: the verus binary (default: the one verus-analyzer installs). Its
# release must be the one Cargo.toml's vstd is: Verus and vstd come out
# together, dated, and one doesn't check the other's syntax.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
verus=${VERUS:-$HOME/.vscode-server/data/User/globalStorage/verus-lang.verus-analyzer/verus/verus}
"$verus" --crate-type=lib "$here/src/verified_core.rs" "$@"
