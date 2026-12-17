#!/bin/sh
# tests/bench.sh: lines/ made 100 times, by a process each (make)
# and by a child forked for each (fork), one at a time and 8 at a time,
# each in a fresh copy of example/
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
cargo build --release --quiet --manifest-path "$here/Cargo.toml"
S=$here/target/release/makerfs
top=$(mktemp -d)
trap 'rm -rf "$top"' EXIT
fresh() { # a fresh copy of example/, its path
    d=$(mktemp -d -p "$top")
    cp -r "$here/example/inputs" "$d"
    mkdir "$d/lines"
    cp -r "$here/example/lines/(maker)" "$d/lines"
    for i in $(seq 100); do seq "$i" > "$d/inputs/n$i.txt"; done
    echo "$d"
}
one='for i in $(seq 100); do cat lines/n$i.txt; done'
eight='seq 100 | xargs -P 8 -I{} cat lines/n{}.txt'
bench() { # LABEL MAKERFS_NO_FORK(0/1) SCRIPT
    d=$(fresh)
    cd "$d"
    start=$(date +%s.%N)
    if [ "$2" = 1 ]; then
        MAKERFS_NO_FORK=1 timeout 120 "$S" . -- sh -c "$3" > out 2> err
    else
        timeout 120 "$S" . -- sh -c "$3" > out 2> err
    fi
    end=$(date +%s.%N)
    printf '%-24s %6.2f s  (%s)\n' "$1" "$(echo "$end - $start" | bc)" "$(tail -1 err)"
    cd "$here"
}
bench "make, one at a time" 1 "$one"
bench "fork, one at a time" 0 "$one"
bench "make, 8 at a time" 1 "$eight"
bench "fork, 8 at a time" 0 "$eight"
# (made, then all fresh: the cost of checking alone)
d=$(fresh)
cd "$d"
timeout 120 "$S" . -- sh -c "$one" > /dev/null 2>&1
start=$(date +%s.%N)
timeout 120 "$S" . -- sh -c "$one" > out 2> err
end=$(date +%s.%N)
printf '%-24s %6.2f s  (%s)\n' "all fresh" "$(echo "$end - $start" | bc)" "$(tail -1 err)"
start=$(date +%s.%N)
sh -c "$one" > /dev/null
end=$(date +%s.%N)
printf '%-24s %6.2f s\n' "no makerfs, just cat" "$(echo "$end - $start" | bc)"
