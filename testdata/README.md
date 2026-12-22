<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Test data

Each fixture, where it came from, and its licence.

| File | Source | Licence |
|---|---|---|
| polars/cruiser-35ft.pol | Written for this repo (a made-up 35 ft cruiser) | GPL-3.0-or-later |
| polars/racer-light.pol | Written for this repo (a made-up light racer) | GPL-3.0-or-later |
| polars/flat-6kn.pol | Written for this repo (6 kn at every angle and wind speed) | GPL-3.0-or-later |
| polars/power-12m.txt | Written for this repo (wave speed factors for a made-up 12 m power boat, `Hs\ANGLE` format) | GPL-3.0-or-later |
| polars/flat-6kn.pol.gz | `gzip -9 -n` of flat-6kn.pol (tests the `.gz` reader) | GPL-3.0-or-later |
| polars/flat-6kn.pol.bz2 | `bzip2 -9` of flat-6kn.pol (tests the `.bz2` reader) | GPL-3.0-or-later |
| a5/*.wgrid | Written by `reference/make-a5-wgrids.py` (tiny uniform, veering and current grids for the propagate tests) | GPL-3.0-or-later |
