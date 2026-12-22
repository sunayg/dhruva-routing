#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Runs the classic reference runner on every scenario in scenarios/ and writes
# golden/ID.json (gzipped to ID.json.gz when over 200 KB). Each file gets a
# "provenance" object: the upstream commit, the compiler and its version, and
# the flags.
#
#   reference/run-golden.sh                 # all scenarios
#   reference/run-golden.sh uniform-w hole  # some
#
# DHRUVA_RUNNER names the built runner (default: the scratch build of
# reference/README.md). The weather grids are made first with
# `cargo run -p make-wgrid -- testdata/wgrid` and the scenarios with
# `python3 -I reference/make-a8-scenarios.py scenarios`; this script does not
# rewrite them.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(dirname "$here")"
scratch="${DHRUVA_SCRATCH:-$HOME/.cache/dhruva-scratch}"
runner="${DHRUVA_RUNNER:-$scratch/routing-ref/build/runner}"
build="$(dirname "$runner")"
[ -x "$runner" ] || { echo "no runner at $runner (see reference/README.md)" >&2; exit 1; }

commit="$(git -C "$here/upstream" rev-parse HEAD)"
cxx_id="$(sed -n 's/^set(CMAKE_CXX_COMPILER_ID "\(.*\)")/\1/p' "$build"/CMakeFiles/*/CMakeCXXCompiler.cmake | head -1)"
cxx_ver="$(sed -n 's/^set(CMAKE_CXX_COMPILER_VERSION "\(.*\)")/\1/p' "$build"/CMakeFiles/*/CMakeCXXCompiler.cmake | head -1)"
# every compile flag and define the runner was built with (the wx include
# paths are machine paths and left out), and the link flag that matters
fm="$build/CMakeFiles/runner.dir/flags.make"
flags="$({ grep -m1 '^CXX_DEFINES' "$fm" | sed 's/^CXX_DEFINES = //'; grep -m1 '^CXX_FLAGS' "$fm" | sed -e 's/^CXX_FLAGS = //' -e 's/-I[^ ]*//g'; grep -oh -- '-Wl,--gc-sections' "$build/CMakeFiles/runner.dir/link.txt" | head -1; } | xargs echo)"
wx="$(wx-config --version 2>/dev/null || echo unknown)"
prov="\"provenance\": {\"upstream\": \"rgleason/weather_routing_pi v1.15.45.7\", \"upstream_commit\": \"$commit\", \"compiler\": \"$cxx_id $cxx_ver\", \"flags\": \"$flags\", \"wxBase\": \"$wx\", \"runner\": \"reference/runner.cpp\"},"

mkdir -p "$root/golden"
if [ $# -gt 0 ]; then ids=("$@"); else
  ids=(); for f in "$root"/scenarios/*.json; do ids+=("$(basename "$f" .json)"); done
fi
tmp="$(mktemp -d "$scratch/golden.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
for id in "${ids[@]}"; do
  "$runner" "$root/scenarios/$id.json" "$tmp/$id.json" 2>/dev/null
  # the runner's output starts with "{\n"; put the provenance right after it
  { head -n1 "$tmp/$id.json"; echo " $prov"; tail -n +2 "$tmp/$id.json"; } > "$tmp/$id.out"
  rm -f "$root/golden/$id.json" "$root/golden/$id.json.gz"
  if [ "$(stat -c %s "$tmp/$id.out")" -gt 204800 ]; then
    gzip -9n -c "$tmp/$id.out" > "$root/golden/$id.json.gz"
  else
    mv "$tmp/$id.out" "$root/golden/$id.json"
  fi
  echo "$id"
done
