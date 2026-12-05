#!/bin/bash
# Checks that src/verified_core.rs stays in the subset of Rust that Verus accepts:
# tools/verus-prove.sh without verifying, so only unsupported features
# fail, not proofs.
set -eu
out=$("$(dirname "$0")/verus-prove.sh" --no-verify 2>&1) || { echo "$out"; exit 1; }
echo "src/verified_core.rs: in the Verus subset"
