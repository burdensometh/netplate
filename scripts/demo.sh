#!/bin/sh
set -eu
bin=${1:-target/debug/netplate}
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT HUP INT TERM
sample=samples/workshop.tsv
"$bin" publish "$sample" "$scratch/workshop.np" v2 17 3
"$bin" verify "$scratch/workshop.np" 1
"$bin" manifest "$scratch/workshop.np"
"$bin" edges "$scratch/workshop.np" 1 1 out 10-15 2
"$bin" partition "$scratch/workshop.np" 1 10 20
"$bin" census "$scratch/workshop.np" 1
"$bin" repack "$scratch/workshop.np" "$scratch/legacy.np" v1 18 4
"$bin" migrate "$scratch/legacy.np" "$scratch/legacy-v2.np" v2 19 3 "$scratch/map.tsv"
"$bin" resolve "$scratch/legacy-v2.np" "$scratch/map.tsv"
"$bin" evidence "$scratch/legacy-v2.np" "$scratch/legacy.np"
"$bin" export "$scratch/legacy.np" > "$scratch/out.tsv"
test -s "$scratch/out.tsv"
printf '%s\n' NETPLATE_BASELINE_DEMO

