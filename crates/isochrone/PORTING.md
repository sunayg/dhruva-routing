<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Porting notes: `isochrone`

Upstream: `rgleason/weather_routing_pi` at `v1.15.45.7`, commit
`ed07e567c22e5c65d1711f7a4ded654101912043`. Line numbers are in that
commit. All trigonometry is from the `libm` crate; there is no `mul_add`.

## Task A3: geodesy, weather sampling, wgrid

| Upstream | Rust | Notes |
|---|---|---|
| `georef.cpp:998` `adjlon` | `geo::adjlon` (private) | same constants (`SPI`, `TWOPI`, `ONEPI`) |
| `georef.cpp:1015` `ll_gc_ll` | `geo::gc_destination` | WGS84 **ellipsoid** (the upstream comment says sphere; the code takes the ellipse branch). The `brg == 90 or 180` nudge of 1e-9 is kept |
| `georef.cpp:1152` `ll_gc_ll_reverse` | `geo::gc_inverse` → `(bearing_deg, dist_nm)`; `geo::gc_bearing_deg` | ellipsoid; under 0.1° apart in lat and lon it uses `DistanceBearingMercator` |
| `georef.cpp:1391` `DistanceBearingMercator` | `geo::distance_bearing_mercator` (private) | argument order kept: the end point comes first |
| `georef.cpp:1262` `DistLoxodrome` | `geo::loxodrome_distance_nm` (private) | |
| `georef.cpp:1290` `DistGreatCircle` | `geo::gc_distance_nm` | flat-earth under 10 nm, else a **sphere** of radius 6378137 m (3444.05 nm), not 3440.065 |
| `GribRecord.cpp:43` `interp_angle` | `weather::interp_angle` | |
| `GribRecord.cpp:1079` `getInterpolatedValues` | `weather::vector_sample` | wind and current; see below |
| `GribRecord.cpp:948` `getInterpolatedValue` | `weather::scalar_sample` | wave height and direction |
| `GribRecord.cpp:588` `InterpolatedRecord` | `weather::corner` | time interpolation, per grid point |
| `GribRecord.h:816` `isXInMap`, `isYInMap` | `weather::locate` | |
| `WeatherDataProvider.cpp:82` `GetGribWind` | `GridWeather::wind_polar`, `wind` | classic returns knots; we stay in m/s |
| `WeatherDataProvider.cpp:115` `GribCurrent` | `GridWeather::current_polar`, `current` | classic adds 180° afterwards; we do not (see below) |
| `WeatherDataProvider.cpp:458,469` `GetSwell`, `GetWaveDirection` | `GridWeather::waves` | negative values become 0 |
| (new) | `wgrid::Grid::{parse,to_bytes}` | no upstream twin |

### What the classic interpolation is

1. **Space is not bilinear.** The weights are `(3 − 2d)·d²` ("pseudo
   Hermite", `GribRecord.cpp:1007`), the same in x and y.
2. **Wind and current interpolate speed and angle, not u and v**
   (`GribRecord.cpp:1160-1195`). Each of the four corners gives
   `m = sqrt(u² + v²)` and `a = atan2(u, v)`. Speed is blended linearly, the
   angle with `interp_angle` (wrap-around at ±π), x first, then y. The
   result is `A = a·180/π + 180`: the direction the vector comes **from**,
   0…360. `Weather::wind` turns `(m, A)` back into `(u, v)`;
   `Weather::wind_polar` returns the classic numbers untouched. The
   engine should use `wind_polar` where it needs bit parity with the C++.
3. **Wind and current need all four corners** of both u and v
   (`nbval <= 3` returns false, lines 1145 and 1153).
4. **Scalars** (wave height, wave direction) are blended linearly with the
   same smoothstep weights, and **three corners are enough**: a triangle
   scheme (`GribRecord.cpp:1033-1076`) fills in the missing one. Two or
   fewer corners: no value.
5. **Time:** the classic code interpolates whole records first
   (`InterpolatedRecord`): at every grid point `(1 − d)·v1 + d·v2`, and NaN
   if either record is NaN there. We do the same at the four corners
   only, which gives identical numbers. `d` is the fraction of the time
   between the two steps.
6. **Edges:** a point is in the grid when `west ≤ lon ≤ east` and
   `south ≤ lat ≤ north`; longitude is also tried one lap east and one
   lap west (`GribRecord.cpp:953-961`). The index past the last column or
   row folds back to the last one.

### Changes from upstream, and why

- **Units:** m/s and degrees true; upstream converts to knots in
  `GetGribWind` and `GribCurrent`. The engine does its own conversion.
- **Current direction:** upstream's `currentDir = A + 180` is not applied;
  `current_polar` returns the *from* direction like `wind_polar`. The
  engine adds 180° where the classic code does.
- **Whole-world grids:** upstream widens `isXInMap` by one `Di` when the
  grid covers 360° (`Lo2 + Di >= 360`, `GribRecord.h:822`), relying on a
  duplicated column. A `.wgrid` never crosses 180° (docs/wgrid.md), so the
  case is not ported. Reading past the last column would be out of range.
- **Wave height and direction come as a pair** in `GridWeather::with_waves`;
  upstream asks for them one by one and treats a missing one as NaN.
- **Exactly on a step time** (`d == 0`) we use that step alone. Upstream
  `InterpolatedRecord` would produce NaN where the *next* step is NaN even
  at `d == 0`; the host (grib_pi) code that picks the records is not in
  this repository, so what it does at an exact step time is unverified.
  The two differ only where a step has holes.
- **Wave direction in time** is blended as an angle (`interp_angle`, 180),
  which is what `InterpolatedRecord(..., dir = true)` does. Whether grib_pi
  passes `dir = true` for wave direction is also unverified. In *space*
  upstream blends wave direction as a plain number (`dir = false` in
  `GetWeatherParameter`), which is wrong across 0°/360°; kept for parity.
- **Waves are not golden-tested yet.** The C++ runner feeds no waves, so wave
  sampling (and the time rule for wave direction) has no golden counterpart.
  It gets one in Task A8 if the classic consumes waves; otherwise it stays
  tested only by hand-worked tests.
- **Infinite values** in a `.wgrid` are refused; upstream has no such file.
- **Earth radius:** `geo::EARTH_RADIUS_NM` (3440.065) exists for code with
  no classic twin. Nothing ported uses it: upstream uses the WGS84 figures.

### Checks

`gc_*` expected values come from `georef.cpp` compiled on its own
(`g++ -O2 -ffp-contract=off`, glibc libm); they agree with the Rust port to
better than 1e-10°. Last-bit differences between glibc and `libm` are
expected and are why the tests have a tolerance.
