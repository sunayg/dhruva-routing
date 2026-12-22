#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Regenerate the whole-run scenarios and the classic's answers for them:
#   reference/run-a7-golden.sh testdata/a7
# Needs the runner built as in reference/README.md (set DHRUVA_A7_RUNNER to
# its path if it is not in the default place). The answers are gzipped
# (`gzip -9n`, so the bytes do not depend on the time) because each is
# several hundred KB of JSON.
set -euo pipefail
dir="$1"
here="$(dirname "$0")"
runner="${DHRUVA_A7_RUNNER:-${DHRUVA_SCRATCH:-$HOME/.cache/dhruva-scratch}/routing-ref/build/runner}"
python3 -I "$here/make-a7-cases.py" "$dir"
for f in "$dir"/*.json; do
  case "$f" in *.ref.json) continue ;; esac
  n="${f%.json}"
  rm -f "$n.ref.json" "$n.ref.json.gz"
  "$runner" "$f" "$n.ref.json" 2>/dev/null
  gzip -9n "$n.ref.json"
done
echo done
