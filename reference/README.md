<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Reference runner (classic weather_routing_pi)

This folder builds the **classic** routing core of OpenCPN's
`weather_routing_pi`, tag `v1.15.45.7` (commit
`ed07e567c22e5c65d1711f7a4ded654101912043`), as a plain command-line
program. It needs no OpenCPN and no display. We use it as the reference the
Rust engine is compared against (golden tests).

It is for tests only. It is not shipped.

**Golden boat files must carry BOTH `CrossOverContours` and
`StandaloneContours` on every polar.** The classic regenerates the contours of
all polars (and rewrites the file) if either attribute is missing on any
polar, and the Rust reader does the same (it uses its fastest-polar stand-in).
A boat file with only one of them is not a fixed-contour boat.

## Build

```sh
reference/fetch-upstream.sh        # clones upstream into reference/upstream/
cmake -S reference -B ~/.cache/dhruva-scratch/routing-ref/build
dhruva-build cmake --build ~/.cache/dhruva-scratch/routing-ref/build -j6
python3 -I reference/make-spike-wgrid.py reference/scenarios   # the wind grid is not committed
~/.cache/dhruva-scratch/routing-ref/build/runner reference/scenarios/spike.json out.json 2>/dev/null
```

- Checked with GCC 15.2, CMake 4.2, wxWidgets 3.2.9 (`wx-config`), C++17.
- Flags: `-O2 -ffp-contract=off` (no fused multiply-add, so results can be
  compared bit for bit with the Rust port). Other flags: `-include cstdint`,
  `-ffunction-sections -fdata-sections` and `--gc-sections` (see below).
- A clean build takes about 15 s wall time (50 s CPU) with `-j6`.
- Needs: `libwxbase3.2` and the wx 3.2 headers (`libwxgtk3.2-dev`), zlib,
  bzip2. Nothing else: the other libraries come from `opencpn-libs`.
- `fetch-upstream.sh` also clones `OpenCPN/opencpn-libs` at commit
  `823c5d8bbb31546f3aee3d75a70568a46ff4cb04` into
  `~/.cache/dhruva-scratch/routing-ref/` and links it as
  `reference/opencpn-libs`. That is the commit the upstream repo itself pins
  as its submodule. From it we use: `api-18/ocpn_plugin.h` (OpenCPN's plugin
  header), `odapi/ODAPI.h`, `jsonlib` (old jsoncpp), `tinyxml` and
  `libtess2`.

## What is built

Upstream files, used unchanged: `RouteMap`, `Position`, `IsoRoute`,
`RoutePoint`, `ConstraintChecker`, `WeatherDataProvider`, `Polar`, `Boat`,
`georef`, `zuFile`, `SunCalculator`, `PolygonRegion`, `GribRecord`,
`Utilities`, `cutil` (all `.cpp` from `upstream/src/`).

**No upstream file is patched.** `reference/patched/` does not exist. If one
ever has to change, copy it there, mark every change `// DHRUVA:` and
explain it here.

## What is stubbed

- `stubs/ocpn_stubs.cpp`: the OpenCPN functions the core calls.
  - `PlugIn_GSHHS_CrossesLand` always returns `false`. Land is off in
    reference runs (design §9.1). The runner also sets `DetectLand = false`.
  - `GetSingleWaypoint` returns `false`; `GetWaypointGUIDArray` returns an
    empty list; `PlugIn_Waypoint` has an empty constructor and destructor.
    The scenario gives the start and end points.
  - `SendPluginMessage` does nothing; `g_ReceivedJSONMsg` and
    `g_ReceivedMessage` are empty. (The plugin asks the GRIB plugin for
    values this way. The runner never takes that path.)
- `stubs/version.h`: the upstream build generates it. We give it the
  version numbers.
- `stubs/pidc.h`, `stubs/qtstylesheet.h`: empty. They are plugin drawing
  and Qt-style-sheet headers; the core never draws.
- The `RouteMap` class has pure virtual `Lock`, `Unlock` and `TestAbort`.
  The runner's `RunnerMap` implements them as no-ops (one thread).

Two build tricks, both only about headers:

- `ocpn_plugin.h` uses `uint8_t` without including `<cstdint>`. We add
  `-include cstdint` instead of editing the header.
- The upstream headers use GUI types (`wxColour`, `wxBitmap`) in
  declarations, so we compile against the full wx 3.2 headers but **link
  wxBase only** (`wx-config --libs base`). `-ffunction-sections` plus
  `--gc-sections` drops the unused inline GUI code, so no GUI symbol is
  needed. A real GUI call in the core would show up as a link error.

## Weather: approach (a), records in memory

The runner reads a `.wgrid` file (`docs/wgrid.md`). Each time the router
asks for weather (`RouteMap::NeedsGrib` / `NewTime`), the runner builds a
`GribRecord` pair (u, v) at that time, linearly interpolated in time
between the two surrounding wgrid steps, and gives it to
`RouteMap::SetNewGrib`. A time outside the wgrid gives no record, and the
classic code stops with "Isochrone exceeds GRIB data range".

Why (a): the classic code takes weather as `GribRecordSet`s anyway (the
OpenCPN GRIB plugin hands over a time-interpolated set), so this is the
smallest change, and the classic spatial interpolation
(`GribRecord::getInterpolatedValues`) runs **unchanged**. Writing our own
`WeatherDataProvider` (b) would have meant copying that code and keeping the
copy in step.

The runner needs a small subclass, `GridRecord`, because `GribRecord` keeps
its fields protected.

### Differences between the classic sampling and `docs/wgrid.md`

The Rust port must decide how to treat these. The spike (uniform wind) does
not show them.

- Classic does **not** interpolate u and v separately. It interpolates the
  speed and the direction separately (angles with `interp_angle`), and it
  weights with a smoothstep, `(3 − 2·d)·d²`, not plain `d`.
- Classic needs all four corners (`nbval <= 3` is a failure, as with NaN).
  At the east or north edge it reuses the edge column or row.
- The classic grid ends are inclusive (`x <= Lo2`).

## Scenario and output

`runner scenario.json out.json`. The scenario keys are listed at the top of
`runner.cpp`. Paths in it are relative to the scenario file. The output has:

- `reached_destination`, `arrival_ms`, `isochrone_count`;
- `isochrones`: for each, `time_ms`, `delta_s` and `rings` (the full ring of
  `[lat, lon]` points, and inverted regions marked `"inverted": true`);
- `route`: the best route as `{time_ms, lat, lon, leg}` (ends with the end
  point at `arrival_ms`; the end point's `leg` is `null`). `time_ms` is the
  time of the isochrone of the point's depth; `leg` is
  `RoutePoint::GetPlotData` for the leg to the next point (`cog sog ctw stw
  tws twd twa current_kn current_dir dt_s`; `twa` = `ctw − twd` resolved to
  ±180, the engine's convention). If the end is not reached, the route is
  to the nearest point of the newest isochrone;
- `statistics` (the plugin's own counts) and `propagation_error_counts`
  (how many positions carry each `PropagationError` code, see
  `ConstraintChecker.h`).

The classic code writes a debug line to stderr every time it copies a
`GribRecord`; run with `2>/dev/null`.

## Things the classic code does that the port must know

- The time step is **not fixed**. `RouteMap::DetermineDeltaTime` shrinks it
  within 40 nm of the start and of the end (down to 10% of the set step,
  never below 10 s). The first isochrone is the start point alone, with a
  step of 10% of the set step.
- An isochrone has a time `T_k` and a step `delta_k`. Its positions are at
  `T_k`; the next set is propagated with `delta_k` and the wind at `T_k`.
- The arrival time comes from `RouteMapOverlay::UpdateDestination`: from the
  second-last isochrone, `IsoRoute::PropagateToEnd` finds the fastest time
  to the end point. The runner copies that logic.

## Spike scenario

`scenarios/spike.json`: 60 nm due east from 50°N 5°W, uniform wind
6 m/s from 270° (u = +6, v = 0), `testdata/polars/flat-6kn.pol`, 1 h step,
Newton. `make-spike-wgrid.py` writes `scenarios/spike-wind.wgrid` and prints
the end point (a great-circle destination, 60 nm on bearing 90°).

## Propagate harness (Task A5)

`propagate-harness.cpp` calls the classic `Position::Propagate` on fixed
cases and prints the children. Weather: `testdata/a5/*.wgrid`, written by
`make-a5-wgrids.py`. To rebuild the golden data of
`crates/isochrone/tests/a5_golden_data.rs`:

```sh
cmake --build <build dir> --target propagate-harness
<build dir>/propagate-harness testdata 2>/dev/null \
  | python3 -I reference/make-a5-golden.py > crates/isochrone/tests/a5_golden_data.rs
```

## Whole-run references (Task A7)

`make-a7-cases.py DIR` writes the scenarios and their weather into
`testdata/a7/` (`spike`, `veering`, `current`, `upwind45`, `maneuvers`,
`inverted`, `inverted_stop`, `forecast_ended`, `blocked`). Their
`NAME.ref.json.gz` is the runner's output, gzipped (`gzip -9n`). One
command does all of it:

```sh
ln -s <upstream> reference/upstream; ln -s <opencpn-libs> reference/opencpn-libs
cmake -S reference -B <build dir> && cmake --build <build dir> --target runner
DHRUVA_A7_RUNNER=<build dir>/runner reference/run-a7-golden.sh testdata/a7
```

`crates/isochrone/tests/a7_golden.rs` compares all nine. The runner
truncates the arrival to whole milliseconds, as the plugin does
(`wxTimeSpan::Milliseconds(1000 * mindt)`); it used to round. A scenario
can carry `max_steps` (the runner's loop turns, some of which only fetch
weather) and `max_isochrones` (what the Rust engine stops at).

Per route point the runner also prints `depth` (its place in the chain of
parents), and the classic's counters `tacks`, `jibes` and `spc`; the test
turns a counter that went up into a `tacked` or `jibed` flag.

### The runner's `UpdateDestination` is a reimplementation

`RouteMapOverlay::UpdateDestination` (`RouteMapOverlay.cpp:1682`) needs the
whole plugin (`RouteMapOverlay` is a GUI class with locks and a thread), so
`runner.cpp` does the same work in `main`. It was checked line by line
against upstream:

- **Same:** the second-last isochrone, each of its routes through the real
  `IsoRoute::PropagateToEnd` with `time`, `UsedDeltaTime`, `grib` of that
  isochrone; the `mindt`, `minH`, `endp`, tack, jibe and data-mask results;
  the arrival `time + Milliseconds(1000 * mindt)`, truncated; the upper
  bound `time + 1000 * (int64)delta` when `mindt` is infinite; the fallback
  to `ClosestPosition` when it is; the route as the chain of parents of
  `endp` plus the end point.
- **Different, on purpose:** upstream sets `isochrone->delta = mindt` (so a
  later `GetPlotData` takes the last leg's time from the isochrone); the
  runner passes `mindt` to `GetPlotData` itself. Upstream builds the end as
  `new Position(..., endp->polar, endp->tacks + mintacked, ...)`; the runner
  prints those counters. Upstream does it only when `ReachedDestination()`
  and falls back to `ClosestPosition` with fewer than two isochrones; the
  runner too.
- `RouteMap::ClosestPosition` itself is the real one (`RunnerMap::Closest`).

## Golden scenarios (Task A8)

`scenarios/*.json` (25 whole runs, `scenarios/README.md`) are written by
`reference/make-a8-scenarios.py`; the weather they read is `testdata/wgrid/`,
written by `tools/make-wgrid`. `reference/run-golden.sh` runs the runner on
every scenario and writes `golden/NAME.json[.gz]` (gzipped when over 200 KB,
which is all of them). Each file starts with a `provenance` object: the
upstream commit, the compiler and its version, the flags and the wxBase
version.

```sh
ln -s <upstream> reference/upstream; ln -s <opencpn-libs> reference/opencpn-libs
cmake -S reference -B <build dir> && cmake --build <build dir> --target runner
cargo run -p make-wgrid -- testdata/wgrid
python3 -I reference/make-a8-scenarios.py scenarios
DHRUVA_RUNNER=<build dir>/runner reference/run-golden.sh          # all
DHRUVA_RUNNER=<build dir>/runner cargo test -p golden             # compare
```

`.github/workflows/regenerate-golden.yml` does the same in an Ubuntu 26.04
container (GCC 15.2, wxBase 3.2.9, the toolchain the committed files were
made with) and opens a pull request. It was only read, not run (it needs
GitHub).

The runner takes `"boat"` (a boat file) in place of `"polar"`, and the
settings `use_motor`, `motor_speed_threshold_kn` and `motor_speed_kn` (the
engine runs when the boat speed is under the threshold). A bad `.wgrid`
(`wgrid` or `current`) ends it with exit status 1 and no output;
`crates/golden/tests/bad_wgrid.rs` checks that the Rust reader and the
runner both refuse the same nineteen damaged files (set `DHRUVA_RUNNER` to
include the runner).
