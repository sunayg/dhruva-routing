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
- **Infinite values** in a `.wgrid` are refused; upstream has no such file.
- **Earth radius:** `geo::EARTH_RADIUS_NM` (3440.065) exists for code with
  no classic twin. Nothing ported uses it: upstream uses the WGS84 figures.

### Checks

`gc_*` expected values come from `georef.cpp` compiled on its own
(`g++ -O2 -ffp-contract=off`, glibc libm); they agree with the Rust port to
better than 1e-10°. Last-bit differences between glibc and `libm` are
expected and are why the tests have a tolerance.

## Task A6: isochrone merging (`ring.rs`, `merge.rs`, `reduce.rs`)

Upstream: `src/IsoRoute.cpp`, `include/IsoRoute.h`, the skip-list parts of
`src/Position.cpp` (`BuildSkipList`, `ComputeQuadrantFast`,
`SkipPosition::{Copy,Remove}`, `DeletePoints`) and `RouteMap::ReduceList`
(`src/RouteMap.cpp:247`).

| Upstream | Rust | Notes |
|---|---|---|
| `IsoRoute` | `ring::RouteId` into a `ring::Pool<P>` | skip list head, direction, parent, children (`VecDeque`) |
| `Position` (ring links) | pool node with `prev`/`next` indices | `P: IsoPoint` rides along; lat/lon read once at entry |
| `SkipPosition` | pool skip node | `point`, `quadrant`, `prev`, `next` |
| `IsoRouteList` (`std::list`) | `ring::RouteList` = `VecDeque<RouteId>` | |
| `IsoRoute::IsoRoute(SkipPosition*, dir)` | `Pool::add_ring`, `new_route` | `add_ring` also builds the skip list; ends with `minimize_lat` |
| copy constructor, `SkipPosition::Copy` | `Pool::copy_route` | children are not copied (upstream either); the new points get `mark_copied` |
| `Normalize` | `Pool::normalize` (`normalize_ring`, `normalize_pair`) | see below |
| `Merge` | `Pool::merge`, `merge_level`, `merge_into` | |
| `FixSkipList`, `UpdateEnd`, `SwapSegments`, `InsertSkipPosition` | private in `merge.rs` | |
| `TestIntersectionXY` | `merge::test_intersection_xy` | exact order of operations; `da = ax² + bx²` is upstream's (looks like a typo), kept |
| `COMPUTE_MIN_MAX`, `COMPUTE_STATE`, `UPDATE_STATE` | `compute_min_max`, `compute_state`, `update_state` | the macro is a `switch` with fall-through and `goto`s into other cases; every case is written out and tested against the macro for every state and place (`updtable`) |
| `IntersectionCount`, `Contains`, `CompletelyContained`, `ContainsRoute`, `ClosestPosition`, `FindIsoRouteBounds`, `MinimizeLat`, `RemovePosition`, `SkipCount`, `Count`, `UpdateStatistics`, `ResetDrawnFlag` | same names in snake case on `Pool` | |
| `IsoChron::Contains`, `IsoChron::ClosestPosition` | `chron_contains`, `chron_closest_position` | over any list of ring ids |
| `RouteMap::ReduceList` | `Pool::reduce_list` | same list order (see below) |
| `IsoRoute::ReduceClosePoints` | `Pool::reduce_close_points` | |
| (new) per-isochrone cap | `Pool::thin_to_max_points` | not classic; see below |

Not ported, left to Tasks A5/A7: `IsoRoute::Propagate`, `PropagateToEnd`,
`IsoChron::PropagateIntoList` (they call `Position::Propagate`), the
`IsoChron` constructor (grib bookkeeping), `Print`, `PrintSkip` (stdout).
The upstream tests that call those are not ported either.

### What the payload is

`IsoPoint` has `lat_deg`, `lon_deg` and two hooks that default to nothing:
`mark_copied` (the copy constructor `Position(const Position*)` sets
`copied`) and `set_drawn` (`ResetDrawnFlag` clears `drawn`). The merge code
never reads or writes `propagated`, `parent` or anything else; it moves
points between rings without touching them, so A7's `Position` keeps its
parent index. `geo::LatLon` implements it for tests.

The classic `Position` constructor rounds latitude and longitude to a grid
of 2e-11° (`EPSILON * round(x / EPSILON)`). That belongs to A5's `Position`;
nothing here rounds. The golden tests round their inputs the same way.

### Where the C++ relies on pointer identity or on list order

1. **`route1 == route2`** in `Normalize` means "normalising one ring". After
   a merge the code sets `route2 = route1` and carries on in the same call.
   Ids are compared the same way, in one index space (one pool).
2. **`s == s->next`, `spend->prev == spend->next`** (fewer than 3 skip
   entries), `sr->next->next == sr`, `ss == sp`, `sq == sr`: all index
   compares on the skip ring.
3. **`UpdateEnd(spend, sr)`** walks the skip ring from `sr` looking for the
   same entry: index compare.
4. **`p == points` in `RemovePosition`**: the removed point is the head.
5. **`delete route2` while `route1->children` holds it** (the upstream test
   fixture does this: it passes a ring and its own child to `Normalize`).
   In C++ that is a dangling pointer. Our test passes a copy that is
   nobody's child. A ring that is freed stays a `live == false` slot.
6. **Deleted nodes are never reused**: indices stay unique for the life of
   the pool. The C++ frees and may reuse an address, so a stale pointer
   can even compare equal to a new one; here a stale id still points at
   the (empty) slot. Use `Pool::extract` to move the rings you keep into a
   fresh pool.
7. **`MinimizeLat` picks the first minimum** (strict `<`), walking the skip
   list from the current head. **`FindIsoRouteBounds` picks the last skip
   point at the maximum latitude** and moves the head there. It does that
   to both rings on every `Merge`, even when `Merge` then returns false.
8. **List order of `ReduceList`**: first ring tried against each of the
   others in order; the result of a merge goes to the back of the list;
   rings that did not merge go back behind it in their old order. Kept with
   a `VecDeque` (`pop_front`, `push_back`, `append` for `splice`).
9. **Order of children and siblings** from `Normalize`: sub-loops are
   pushed to the end of `rl` in the order the recursion returns them;
   children are pushed to the end of `route1->children`. Merging appends
   `route2`'s children after `route1`'s. Same.
10. **The hole-masking loop in `Merge`** (`childrenmask`, `mergedchildren`)
    pops from the front and appends to the back; kept as it is, including
    the `goto remerge_children` that skips `delete r1` when a mask merged.
11. **Skip list start**: `ReduceClosePoints` rebuilds the skip list from the
    last point it kept and does not minimise latitude, so the head of a
    reduced ring is not its lowest point. Contains and the rest do not care.

### The `goto`s in `Normalize`

`reset`, `startnormalizing`, `skip`, `done`, `skipmerge`, `skippr` (and
`skipp`, `skipr`, `startingp`, `startingr`) are labelled loops and blocks
with the same names in comments. The working variables (`s`, `sx`, `sy`,
`state`, `rend`, ...) live at the top of the loop body like the C++
variables: at `done:` the C++ computes `state` from `sx`/`sy` that may not
belong to the current `s`. That is kept, because the results depend on it.

### Changes from upstream, and why

- **Work budget on every loop.** The classic code trusts its lists. Here
  every walk round a ring stops at the number of nodes in the pool, and
  `Normalize` spends from a budget (`3,000,000 + 20·n²` steps for `n`
  points) at every pass of its loops. When it runs out, one ring that was
  being normalised goes on as it stands (the result list gets it); two rings
  not yet joined stay as they were (`merge` says `Unmerged`).
- **`ReduceList` has two budgets** (attempts `64·n² + 10,000`, total
  `Normalize` work `2·10⁸ + 40·points²`). On some inputs the classic
  `ReduceList` never ends: merge gives two rings, the two merge back, and
  so on (`tests/golden_isoroute/endless_reduce*.loop`: the C++ is killed
  after 10 s). The port stops, puts everything left in the result and sets
  `Reduced::truncated`. A7 should treat that as a warning.
- **`exit(1)` on two inverted rings** is a refusal: `Unmerged`.
- **`RemovePosition` freed the rest of the ring** when it empties the skip
  list; the C++ leaks it.
- **Refused at entry:** NaN or infinite coordinates, fewer than 3 points, a
  direction other than ±1 (`RingError`). The classic code never builds such
  a ring (`Position::Propagate` drops fewer than 3 points).
- **Debug `printf`s** ("grandchild detected", "both have children", "cannot
  merge two inverted routes", "sp == ss.. this is bad", "degenerate case
  not handled properly") are dropped. The harness prints them, and the
  golden comparison skips those lines.
- **`TestAbort`** is a closure given to `reduce_list`. On abort every ring
  the reduction held is freed and the result is `Err(Aborted)`.
- **`ResetDrawnFlag`** is there but only calls the payload hook.

### What the merge really does (so nobody expects more)

The classic union joins existing vertices: where two segments cross it
swaps their tails (`p→s` and `r→q`); it does not insert the crossing point.
Two squares `[0,2]²` and `[1,3]²` give a 6-point ring of area 8, not 7.
It is an over-approximation at each crossing, and with jagged outlines it
can lose a spike's tip (the C++ does: see `stars_*` and the property test,
which therefore uses smooth blobs for the "every input point is kept" half).
One `merge` of two big overlapping rings returns two rings (the outline and
the overlap); `ReduceList` merges those again and the overlap is absorbed.
Holes (inverted regions) only come out of the second round, when a sub-loop
is normalised at level 1 (six circles round an island do it; two crescents
do not: the hole there comes out as a normal ring and is absorbed).
Direction 1 is **clockwise** with longitude to the right and latitude up;
the other winding makes `Normalize` swap the wrong crossings and gives odd
rings (`squares_wrong_winding`).

### The per-isochrone cap (not classic)

`Pool::thin_to_max_points(routes, max_points)` (`DEFAULT_MAX_POINTS` =
5,000), for A7 to call after `reduce_close_points`. If the rings of the
list and their holes hold more points than that together, each ring keeps
`n·max/total` of its points (at least 8, or all if it has fewer), at indices
`⌊i·n/k⌋` from the ring's head: gaps of `⌊n/k⌋` or `⌈n/k⌉` points. The skip
list is rebuilt, the ring starts at its lowest point again.

### Checks

- `tests/golden_isoroute/*.in` + `.out`: 47 scripts run through the classic
  code (`reference/isoroute_harness.cpp`, built by
  `reference/build-isoroute-harness.sh`, regenerated by
  `reference/run-isoroute-golden.sh`). The Rust port must print the same
  rings: same points in the same order, same skip lists, same bits.
- `updtable.out`: the `UPDATE_STATE` macro for 9 states × 4 quadrants × 25
  positions. `inttable.out`: 65,536 integer segment pairs plus near-miss
  and near-touching cases for `TestIntersectionXY`.
- A wider run, not in the normal test run: `DHRUVA_A6_FUZZ=<dir> cargo test
  -p isochrone --test a6_golden -- --ignored fuzz`. At the time of the
  port: 21,000 random scripts (pairs, reductions of 3 to 8 rings, 4 to 300
  points, some on a coarse grid so points touch, wrong windings,
  self-crossing rings, inverted regions on and off), all equal to the C++
  bit for bit.
