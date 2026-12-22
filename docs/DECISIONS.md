<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Decisions taken while building

Small calls made during the build, so a reviewer can find and question
them. Design-level choices are in the dhruva-nav design
(`2026-12-22-routing-plugin-design.md`); this file is for the rest.

| Date | Task | Decision | Why |
|---|---|---|---|
| 2026-12-23 | Plan | Scenario weather is a `.wgrid` file, not GRIB (design §9.1, §10.1 updated) | Both the C++ reference and the Rust port read the very same numbers; no GRIB reader in this repo |
| 2026-12-23 | A3 | Interpolation follows the classic code, not plain bilinear: smoothstep weights `(3−2d)·d²`; wind and current blended as speed and wrapped angle; waves as scalars with a three-corner rule; linear in time per grid point (`docs/wgrid.md`) | Golden tests compare against the classic code |
| 2026-12-23 | A3 | Distances and bearings use the classic functions: `ll_gc_ll` on WGS84, `DistGreatCircle` on a 6378137 m sphere; 3440.065 nm kept only as a named constant | Same reason |
| 2026-12-23 | A3 | Wave direction blended in space as a plain number, wrong across 0/360, kept as the classic does | Parity; to fix behind a flag later, with a test |
| 2026-12-23 | A3 | No whole-world grids; a `.wgrid` cannot cross 180° in v1 | Not needed for tests; the field store splits grids at 180° |
| 2026-12-23 | A2 | Reference runner: the classic files build unpatched against wxBase and OpenCPN's `opencpn-libs` at 823c5d8 (upstream's own submodule pin); GSHHS land, waypoints and plugin messages stubbed | Spike gate passed; the vendor engine fallback is not needed |
| 2026-12-23 | A2 | Weather into the classic code: GribRecords built in memory per time asked, u and v linear in time between `.wgrid` steps, classic spatial interpolation unchanged. The Rust side does the same (linear in time per grid point, u and v) | Both sides blend the same way |
