#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the classic-IsoRoute harness (Task A6) against the already built
# classic core (see README.md for building it). Output goes under the
# scratch dir, never /tmp.
#   reference/build-isoroute-harness.sh [UPSTREAM_CLONE]
# UPSTREAM_CLONE: a checkout of weather_routing_pi at ed07e567 (default
# reference/upstream, made by fetch-upstream.sh).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
up="${1:-$here/upstream}"
scratch="${DHRUVA_SCRATCH:-$HOME/.cache/dhruva-scratch}/routing-ref"
build="$scratch/build"
out="$scratch/isoroute-harness"
mkdir -p "$out"
# The private macros and TestIntersectionXY, cut out of the pinned source.
{
  sed -n '/^static inline int TestIntersectionXY/,/^}/p' "$up/src/IsoRoute.cpp"
  sed -n '/^#define COMPUTE_MIN_MAX/,/^\/\* This function is the heart/p' \
    "$up/src/IsoRoute.cpp" | sed '$d'
} > "$out/iso_macros.inc"
libs="$scratch/opencpn-libs"
g++ -std=c++17 -O2 -ffp-contract=off -w -include cstdint \
  $(wx-config --cxxflags) \
  -I"$out" -I"$here/stubs" -I"$up/include" -I"$libs/api-18" -I"$libs/odapi" \
  -I"$libs/jsonlib/include" -I"$libs/tinyxml/include" -I"$libs/libtess2/include" -DTIXML_USE_STL \
  "$here/isoroute_harness.cpp" -o "$out/harness" \
  -Wl,--start-group "$build/libclassic_core.a" "$build/libocpn_stubs.a" \
  "$build/libjsonlib.a" "$build/libtinyxml.a" "$build/libtess2.a" -Wl,--end-group \
  -Wl,--gc-sections $(wx-config --libs base) -lz -lbz2
echo "built $out/harness"
