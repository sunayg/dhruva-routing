#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Regenerate the expected output of the IsoRoute golden tests with the
# classic code (needs reference/build-isoroute-harness.sh run first).
#   reference/run-isoroute-golden.sh crates/isochrone/tests/golden_isoroute
set -euo pipefail
dir="$1"
h="${DHRUVA_SCRATCH:-$HOME/.cache/dhruva-scratch}/routing-ref/isoroute-harness/harness"
python3 -I "$(dirname "$0")/make-isoroute-cases.py" "$dir"
for f in "$dir"/*.in; do
  "$h" < "$f" > "${f%.in}.out"
done
"$h" <<< "updtable" > "$dir/updtable.out"
"$h" <<< "inttable" > "$dir/inttable.out"
echo done
