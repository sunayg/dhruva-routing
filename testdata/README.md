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
| a5/*.wgrid | Written by `reference/make-a5-wgrids.py` (tiny uniform, veering and current grids for the propagate tests, and uniform wind at 170°E, 160°W, 180°, 70°N in June) | GPL-3.0-or-later |
| polars/two-sail.xml, two-sail-*.contours | Written for this repo (a boat with the light racer for angles under 100° and the cruiser over 100°, both contour attributes on both polars; for the sail-plan-change golden case) | GPL-3.0-or-later |
| a7/*.wgrid, a7/*.json | Written by `reference/make-a7-cases.py` (weather grids and the nine whole-run scenarios of Task A7) | GPL-3.0-or-later |
| a7/*.ref.json.gz | The classic runner's answer for each scenario (`reference/run-a7-golden.sh`; output of weather_routing_pi v1.15.45.7, GPL-3.0-or-later, `gzip -9n`) | GPL-3.0-or-later |
| polars/flat-7kn.pol | Written for this repo (7 kn at every angle 0–180 by 10 and every wind speed; the `power-7kn` golden scenario) | GPL-3.0-or-later |
| wgrid/*.wgrid | Written by `tools/make-wgrid` (`cargo run -p make-wgrid -- testdata/wgrid`): uniform 6 m/s wind from the 8 compass points, veering, speed gradient, light-wind hole, steady 300° wind with a cross-current grid, chaotic wind and a northward-strengthening wind, for the golden scenarios in `scenarios/` | GPL-3.0-or-later |
| wgrid/gfs-india-2027-01-01.wgrid | A real forecast: NOAA GFS, run 2027-01-01 00 UTC, wind at 10 m, 0.5°, every 3 hours for 10 days, 2–26° N 64–92° E. The light sea breezes of India's west coast turn right round within hours | Public domain (US government work) |
| ../golden/*.json.gz | The classic runner's answer for each scenario (`reference/run-golden.sh`; output of weather_routing_pi v1.15.45.7, GPL-3.0-or-later, `gzip -9n`; each file names the upstream commit, compiler and flags) | GPL-3.0-or-later |
| ../crates/plugin/boats/*.pol | The typical boats, written for this repo: the made-up 35 ft cruiser with a 30 kn column, it × 0.92 (30 ft) and × 1.07 (40 ft), and a made-up 40 ft catamaran; not copied from a maker | GPL-3.0-or-later |
