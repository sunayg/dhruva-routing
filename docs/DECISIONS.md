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
| 2026-12-23 | A4 | The classic `warn_zeros` quirk is kept: the first `0` cell of a polar is read as blank, later ones as real zeros | Parity with the classic reader |
| 2026-12-23 | A4 | A boat file with no cross-over contours uses the `FastestPolar` rule directly (wind 0–40 kn), not the classic self-built contours. Golden boat files always carry explicit contours, so the comparison is not affected | Smaller port; porting the contour builder can come later |
| 2026-12-23 | A4 | The polar estimation loop repeats only while a cell gets a number, with a cap on passes | The classic loop can hang when a fill gives NaN |
| 2026-12-23 | A4 | Wind tables for power boats use a `Tws\ANGLE` header (our own, like `Hs\ANGLE`) | No classic format exists for them |
| 2026-12-23 | Process | From A5 on, parallel helpers each work in their own git worktree and branch under `.worktrees/`, merged into main after review | Two helpers in one folder overwrote a file in A2/A4 |
| 2026-12-23 | Review fixes | Tests for 996db74 were written after the code, so each was proven afterwards: each fix reverted in a scratch worktree, its test run, then restored. All five failed with the fix reverted (`a_missing_standalone_attribute_regenerates_all_contours`, `blank_line_right_after_header_is_a_zero_row`, `over_long_lines_are_refused`, `inf_and_nan_tokens_are_errors`, `wgrid_limits_are_checked_before_anything_is_allocated`); none needed strengthening. The C++ runner's new `.wgrid` checks have no automated test yet; A8 adds one (a bad file refused by both sides) | Tests must be seen to fail; tests come first from here on |
| 2026-12-23 | A5 | The signed TWA goes to `find_best_polar_status`, as the classic does (not folded to 0–180) | The classic-derived golden cases fail when folded |
| 2026-12-23 | A5 | Power boats: true headings all round every `power_heading_step_deg` (10°); RK4 holds the heading; no polar, penalties, efficiencies, motor or apparent-wind limit; new `PowerLimit` rejection reason | Design §5.2 |
| 2026-12-23 | A5 | Classic quirks kept for parity: `data_mask` accumulates across headings; a penalty longer than the step moves the boat backwards; midnight sun counts as night | Golden tests; to revisit behind flags with tests |
| 2026-12-23 | A5 | Not ported in A5: climatology, the data-deficient fallback to the parent's weather, cyclones and boundaries (later, design §3.4); land comes in A7/A9 **inside** `propagate`, because the classic rejects land before the "fewer than 3 children" rule | Parity of which points survive |
| 2026-12-23 | A5 | `Config::new(boat)` is the classic `DefaultConfiguration` (0–180 by 5, diverted 90°), used by the golden tests. `Config::new_route_defaults(boat)` gives Dhruva's own new-route values (40–160 by 10 = 26 headings, diverted 120°; design §3.2), which the plugin uses. An earlier version of this row wrongly called those classic | The classic file says so (WeatherRouting.cpp:3552); fewer headings for the tablet |
| 2026-12-23 | A5 | Polar speeds stored as `f32`, as the classic `float`, removing the 7e-9° per-step gap | Exact parity is cheap here |
| 2026-12-23 | A5 | Error numbers follow the classic: `NoValidAngles` is 15 (`PROPAGATION_ANGLE_ERROR`; 14 is cyclone); our `PowerLimit` is 16. Power: a known wave height with no direction counts as head seas and keeps every limit; no wave forecast sets `DataMask::WAVES_MISSING`; missing wind refuses a power point only if the profile has a wind table or wind limit | Review of A5 |
| 2026-12-23 | A5 | Golden tolerance for propagate is exact (polar stored as f32); 39 classic cases | Bit-identical parity |
| 2026-12-23 | A6 | The classic `ReduceList` can loop forever on some inputs with inverted regions (two saved as tests); ours stops on a work budget and sets `Reduced::truncated`, shown as a warning | Never hang |
| 2026-12-23 | A6 | Classic merge joins existing vertices without adding crossing points (two overlapping squares → area 8, not 7) and can drop a spike's tip; kept | Parity |
| 2026-12-23 | A6 | The per-isochrone cap (default 5,000 points) thins by index, never below 8 points; not classic | Memory budget |
| 2026-12-23 | A6 | Rings use continuous longitude; no antimeridian handling, as the classic. A route crossing 180° must unwrap longitudes in A7 | Parity; stated in PORTING.md |
| 2026-12-23 | A6 | Golden tests compare point ids as well as coordinates, bitwise; 47 + 40 hole cases equal to the C++, 21,000 + 300 fuzz scripts equal | Payload identity matters to A7 parent links |
| 2026-12-23 | A7 | Whole run follows `RouteMap::Propagate` literally: iso 0 is a 1-point ring (real merge path), each step propagates the newest front, pushes the old ring in front, reduces, thins, extracts. Parent links are node numbers in a run-wide arena, compacted after each step | Parity; bounded memory |
| 2026-12-23 | A7 | Minimum step is 10 s (`DetermineDeltaTime`), not the plan's 60 s; step times truncate to whole seconds | Parity with the classic code |
| 2026-12-23 | A7 | `PropagateToPoint` quirk kept: its `cog` never updates in the loop, so only end bearings counterclockwise of the wind-from direction converge; otherwise the arrival is the step's end (`Warning::ArrivalEstimated`) and the route ends at the nearest point | Parity (veering golden hits this) |
| 2026-12-23 | A7 | Arrival time truncates to whole ms, as the plugin; the C++ runner now does too (it rounded) | Parity |
| 2026-12-23 | A7 | Not-reached route and the nearest-point fallback use the classic scan over the newest front (and the one before while the end is inside), squared degrees, first wins ties, instead of the skip-list search | Same answer, simpler |
| 2026-12-23 | A7 | Candidate longitudes are unwrapped to their parent's and re-snapped in `run.rs`, not `propagate` (A5 goldens unchanged); non-finite candidates are dropped with a warning | Rings use continuous longitude |
| 2026-12-23 | A7 | Land and hazard rejection is inside `propagate`, before the fewer-than-3 rule. `NoHazards` is a no-op. Unknown depth is kept with `depth_unchecked` unless `avoid_unknown`; a short answer rejects the segments left out | Design G17 |
| 2026-12-23 | A7 | Budget uses fixed byte constants (not `size_of`) so host and wasm stop at the same step; the run keeps 80% of the budget and stops with `TooBig` before exceeding it. A test checks the constants are not below host sizes | Same result everywhere |
| 2026-12-23 | A7 | Progress after every isochrone and at least every 2,000 headings; `cancelled()` is asked at the same points, before each merge and inside merges; `Cancelled` keeps the isochrones made so far | Design §7 |
| 2026-12-23 | A7 | `Step::FollowWater` returns `Error::Unsupported` naming A9; step limit gives `Blocked` plus `Warning::StepLimit` | Scope |
| 2026-12-23 | A7 | Dev profile optimises the engine crates (`opt-level = 2`): a whole run took minutes unoptimised | Test time |
