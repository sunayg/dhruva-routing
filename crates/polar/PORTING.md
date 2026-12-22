<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Porting notes: crates/polar

Source: `rgleason/weather_routing_pi`, tag v1.15.45.7 (commit
`ed07e567c22e5c65d1711f7a4ded654101912043`): `src/Polar.cpp`,
`include/Polar.h`, `src/Boat.cpp`, `src/PolygonRegion.cpp` (parse and
`Contains`), `src/Utilities.cpp`, and the cases of `test/Polar_tests.cpp`
(Copyright (C) 2024 OpenCPN development team, GPL-2.0-or-later). The code
is GPL-3.0-or-later with Sean D'Epagnier's notice kept in the headers.

All trigonometry and roots go through `libm` (no `f64::sin` and kin, no
`mul_add`), and the expressions keep the C++ order, so host and wasm results
match each other and the classic.

## Upstream → Rust

| Upstream | Rust | Changes |
|---|---|---|
| `Polar::Open`, `strtok_polar` | `table.rs`: `Table::parse_bytes`, `Tok` | See below. |
| `zuFile` (gz, bz2) | `Table::open_bytes` (`flate2`, `bzip2`) | Told by magic bytes; unpacked size capped at 4 MiB. |
| `Polar::UpdateSpeeds`, `InterpolateSpeeds` | `Polar::update_speeds`, `interpolate_speeds`, `estimate_between_angles` | Bounded passes; see below. |
| `Polar::UpdateDegreeStepLookup` | `update_degree_step_lookup` | none |
| `Polar::ClosestVWi` | `Polar::closest_tws_index` | none |
| `Polar::Speed` | `Polar::speed` (status, `bound`, `optimize_tacking`), `speed_kn` (`bound = true`, `Option`) | NaN or infinite input is `SpeedStatus::BadInput`. |
| `interp_value` | `util::interp_value` | none |
| `Polar::VelocityApparentWind`, `DirectionApparentWind` (both), `VelocityTrueWind`, `VelocityTrueWind2` | same names in snake case | The `printf("ambiguous true wind")` is dropped. Angle wrapping loops cannot spin on huge values. |
| `Polar::CalculateVMG` | `calculate_vmg` | Refinement loop capped at 64 rounds. Values are `f32` as upstream. |
| `Polar::GetVMGTrueWind` | `vmg_true_wind`; `best_vmg_angles` returns starboard up and down | NaN where the wind is outside the two columns. |
| `Polar::VMGAngle` | `vmg_angle` | The downwind branch (`W > X && W < X`) can never run upstream; kept. |
| `Polar::InsideCrossOverContour` | `Polar::inside_cross_over` (+ `cross_over_precheck`) | Returns `Result<(), SpeedStatus>`; no log line. |
| `PolygonRegion(string)`, `Contains` | `region.rs` | `f32` as upstream. Empty contours are dropped (upstream underflows). |
| `Boat::OpenXML` | `Boat::parse` | No disk access: a loader callback gives file bytes. Roxmltree instead of TinyXML. No `SaveXML`. Same trigger as the classic (`Boat.cpp:80-124`): if ANY polar lacks `CrossOverContours` or `StandaloneContours`, the contours of ALL polars are dropped and the fastest-polar rule stands in for `GenerateCrossOverChart`. |
| `Boat::FindBestPolarForCondition` | `Boat::find_best_polar_status` / `find_best_polar` / `best_polar` | `status` is always tracked (the classic caller passes it). `swell` is unused upstream and left out. |
| `Boat::FastestPolar` | `Boat::fastest_polar` | See below. |

## Not ported

- `PolarMeasurement`, `Generate`, `SailboatTransformSpeed`,
  `BoatSpeedFromMeasurements` (polar generation from log data).
- `SpeedAtApparentWind*`, `GetVMGApparentWind`, `TrueWindSpeed` (nothing in
  the router uses them yet; port when a task needs them).
- `Save`, `AddDegreeStep` and the other editing calls (no polar editor).
- `GenerateStandaloneRegion` and `GenerateCrossOverChart` (marching
  squares), the editor `Tesselate`/`Simplify`/`Union` calls.

- **Cell and wind speeds are `f32`**, as the classic `std::vector<float>`; estimates are stored as `f32` too. Arithmetic is done in `f64` on the widened values, as the C++ does.

## Reader changes (and why)

- The classic reader loses the last token of a file with no final newline.
  Here the end of the text ends the line.
- **Deliberate difference:** the classic reads lines through a 1,024-byte
  buffer (`zu_gets`, `sizeof line`) and would split a longer line into a bogus
  row. Here a line over 1,023 bytes is an error naming the line ("line too
  long").
- A blank line among the rows is skipped (classic: read as angle 0 and
  skipped with an "out of order" warning). A blank line right after the
  header is a real row at 0°, as in the classic (`strtod("")` is 0 and
  `lastentryW` is -1); its cells are blank and later estimated.
- **Deliberate difference:** the classic `strtod` accepts `inf`, `nan` and
  hex (`0x1A`). Here `inf` and `nan` tokens (any case, with sign) are an error
  naming the line, so a hand-edited file is not silently wrong. Hex is read
  as 0 (the `0` before the `x`), as no other number syntax is supported.
- No wind speeds, no angle rows and more than 1,000 rows are errors (classic
  crashes or reads on). Up to 200 wind speeds, as the classic.
- **Kept on purpose:** the first cell that is exactly `0` is read as blank and
  warns; later `0` cells are real zeros (the classic `warn_zeros` flag does
  this; the message says every `0` is interpolated, so it looks like a bug,
  but files in use produce these numbers). Open question: make every `0`
  blank? A `0.0` stays a zero.
- Header speeds that repeat or fall are an error naming the header line; a
  trailing `;` on a header gives an empty token and so the same error, as
  classic.
- The `Hs\ANGLE` and `Tws\ANGLE` tables (power profiles) are not classic and
  are strict: numbers only, no blanks, rows and angles increase.

## Estimating blank cells

`InterpolateSpeeds` runs over angles (outer) and wind speeds (inner), in
place:

1. a blank cell with a known cell below and above it in the same angle row
   (nearest on each side, by wind speed) is a straight line between them;
2. else, with known cells at a lower and a higher angle in the same wind-speed
   column, the "sailboat transform" is used: compute the apparent wind angle
   A0, A1 at both ends, `x = stw / sin(A/2)`, interpolate x along A, and
   iterate (at most 24 times) for the boat speed whose apparent angle
   matches. If A leaves [A0, A1] or it does not settle, a straight line in
   angle is used. (Upstream computes the second apparent wind speed from the
   first boat speed, `VelocityApparentWind(VB0, W1, VW)`; kept.)
3. passes repeat until none fills a cell. Cells with no neighbours (corners
   and edges) stay NaN, so `speed_kn` is `None` there.

Changes: the repeat loop only counts a pass if a cell became a number, and is
capped at cells + 2 passes (upstream would never stop if a fill came out NaN).
`Polar::is_estimated` and `estimated_cells` tell which cells were blank in the
file.

## Cross-over contours without a contour file

Classic builds contours when a boat file has none (marching squares on a
1/8 degree grid, simplified) and writes them back. This crate instead takes a
polar with no `CrossOverContours` attribute as inside where it is the fastest
by `FastestPolar` (its own speed times 1 + `CrossOverPercentage`, against the
others' plain speeds; wind speeds above 0 and under 40 kn only). It is the
same rule the grid samples, without the grid. A polar whose contour file is
named but cannot be read has an empty contour and is never inside, as
classic.

## Golden numbers

`tests/polar_tests.rs` holds the numbers of upstream's `Polar_tests.cpp` that
do not depend on their polar file (wind triangle functions), and numbers for
our own polars from a separate Python script that follows the C++ line by
line. They were **not** produced by running the upstream program (it needs
wxWidgets). When real upstream output for one of our polars exists
(`reference/`), check these against it.

## A11: wave class

`wave_class(heading_deg, from_deg)` (new, no classic twin) names the band the
limits use: head (≤ 45° off the bow), beam (≤ 135°), following. A direction
that is NaN is head seas, as in `PowerProfile::speed_kn`. The engine puts it
on each leg of a power route (`isochrone::result::Leg::wave_class`).
