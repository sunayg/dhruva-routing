<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Run time and memory

## The new search (`passage`), 2027-01-01

Measured on a throwaway program before it was built, on a desktop with a real
CM93 set and made-up wind (design `2026-12-31-routing-method-design.md` §3).
**These are not timings of the code here.**

| Trip | Classic | New | Next leaving time |
|---|---|---|---|
| Harbour, 12 nm | 17 s | 1.2 s | 0.7 s |
| Mumbai coast, 142 nm | 200 s | 3.3 s | 0.5 s |
| Greek islands, 219 nm | not run | 24.5 s | 7.0 s |
| Mumbai to Muscat, 843 nm | not run | 14.7 s | 3.2 s |
| Mumbai to the Gulf, 1,131 nm | not run | 37.2 s | 3.2 s |
| Mumbai to Chennai, 1,457 nm | not run | 65.9 s | 13.8 s |

Peak memory there was 82.5 MiB. The targets for the code: on the desktop no
slower than this by more than half; on the Android emulator the Mumbai coast
within 30 s and Chennai within 10 min. `tools/trip-timer` runs such trips
through the plugin's own job. No phone has been timed.

Of the code here, on the build machine (release, native, drawn test charts,
whose chart queries cost next to nothing): the 200 random trips of
`passage/tests/many.rs`, 10–299 nm, all reached, median 1.5 s, 9 in 10 under
4.5 s, slowest 8.2 s, with four running side by side.

# The classic search

The rest of this file is about the classic isochrone search, which is no
longer shipped. It stays as the tests' yardstick.

Task A12, design §7.2, and the perf pass after it. **Only a guide.**
Measured natively, release build, on the build laptop (best of three, one at
a time, nothing else heavy running). A budget tablet (Snapdragon 680 class,
wasm in Wasmtime) is about **6–12 times slower** than this (design §7.1).
The code to repeat it:

    cargo run --release -p golden --example perf -- coastal|coast300|passage|ocean [min_step_min]
    PERF_OLD=1 ...    # as before the perf pass (see "What changed")

The boat is `testdata/polars/cruiser-35ft.pol` with Dhruva's new-route
defaults (26 headings, diverted 120°, exact arrival), step follows the
water (5 min to 3 h), wind about 14 kn from the WSW, veering a little with
place and time (synthetic `.wgrid`, built in the example). The hazards are
`FakeHazards` (geometry only, so a real chart query will cost more per
asked leg): `coastal` has an island, a headland, a shoal and a coast;
`coast300` a long coast with three headlands, two islets and a shoal, the
route 300 nm up it about 40 nm off.

## Classic: now

| Case | Wall (laptop) | At 6× | At 12× | Target | Isochrones | Candidates | Budget peak | Max RSS |
|---|---|---|---|---|---|---|---|---|
| Coastal, 40 nm, island + headland + shoal + coast, 7 h | 2.13 s | 13 s | 26 s | 15 s | 62 | 1,431,068 | 12.0 MiB | 11 MiB |
| Coast, 300 nm along a coast with headlands, 43 h | 4.21 s | 25 s | 51 s | 90 s | 124 | 2,520,540 | 22.0 MiB | 17 MiB |
| Passage, 300 nm, open water, 47 h | 0.11 s | 0.7 s | 1.3 s | 90 s | 23 | 80,496 | 4.1 MiB | 8 MiB |
| Ocean, 1,500 nm, open water, 9.2 days | 1.86 s | 11 s | 22 s | 5 min | 81 | 1,035,840 | 24.6 MiB | 23 MiB |

Memory targets (64, 128, 192 MiB) are met with room in all four.

Re-timed after the end lines and the open-uncharted mask value: the four
cases have the same work counts (isochrones, candidates, merged points,
legs asked and masked), the same budget peaks, and the same times to within
noise (coastal 2.05 s best of three, coast 4.0 s, passage 0.09 s, ocean
1.6 s). Their routes lie wholly inside the charted area, so no mask cell is
open-uncharted; the value is for runs that leave the vector charts.

## Before the perf pass

| Case | Wall (laptop) | At 6× | At 12× | Isochrones | Candidates |
|---|---|---|---|---|---|
| Coastal | 4.24 s | 25 s | 51 s | 62 | 2,828,400 |
| Coast, 300 nm | **out of the 256 MiB budget at isochrone 332, after 152 s** | | | | |

## Where the time went (coastal, before)

Temporary timers in a scratch copy (`perf` is not allowed here; `std::time`
is not allowed in the source). Of 4.9 s:

| Part | Time | Share |
|---|---|---|
| `reduce_list` (merge of the ring each point makes), nearly all in `normalize` (classic port) | 2.1–2.3 s | 47% |
| Propagate: weather, polar, destination, 2.83 M headings (0.6 µs each) | 1.7 s | 35% |
| Safety check, all in: mask filter 0.13 s, `FakeHazards::check_segments` 0.03 s | 0.17 s | 3% |
| Ring and node building, allocations | about 0.6 s | 12% |
| Close points, thinning, extract, `collect` | 0.01 s | 0% |
| `FollowWater`: speed bound sampling, distance grid | 0.015 s | 0% |
| Mask request (`FakeHazards::mask`) | 0.003 s | 0% |

So the safety check is cheap here (the mask clears 1.62 M of 1.76 M legs;
`FakeHazards` is 0.03 s of it) and `FollowWater` costs nothing. The time is
**the number of headings** (candidates) times the merge of them: both are
in proportion to the points on the front, the headings a point tries, and
the isochrones. A real chart query costs more than `FakeHazards`, but it is
asked for only about 5% of the legs (122k–139k), so it would have to cost
about 15 µs a leg to double the run.

Why so many candidates, and why 300 nm along a coast was worse:

* **The fine fan reached too far.** Design §3.3 says the 5° fan is for
  points within two longest steps' sailing of a hazard. The longest step is
  3 h, so that is 60 nm: every point of the 40 nm case got 50 headings
  instead of 26.
* **The shortest step holds all the way along a coast.** The step is
  `0.5 · d / v` for the *nearest* hazard to *any* front point, so with any
  point near the coast the whole front steps at 5 min (62 isochrones for
  7 h; 475+ for 300 nm). A smaller step also makes a denser front (the
  same fan, a shorter distance), so the work goes up with about the cube of
  the number of isochrones: 300 nm along a coast made 124 isochrones of
  about 1,000 points at 20 min (4 s), 241 of about 1,900 at 10 min (22 s) and
  ran out of memory at 5 min.

## What changed

Nothing here changes a golden result or a Work count (`golden/work.json`
scenarios use fixed steps; `work_counts` is green). Classic paths are
bit-identical.

1. **The fine fan reaches 4 steps, not two longest steps**
   (`Request::fine_reach_steps`, default `FINE_REACH_STEPS` = 4; the
   design's limit still caps it, `f64::INFINITY` gives the old reach). The
   step is the one being sailed, so with 5 min steps the 5° fan is within
   about 3 nm of a hazard, not 60. Coastal: 4.24 s → 2.2 s (2.0×),
   candidates 2.83 M → 1.43 M, arrival 7.1598 h → 7.1608 h (+0.01%). With
   the reach at 2 steps the run is 2.06 s but the arrival 0.16% later, so 4.
   Test: `perf_coastal.rs` (arrival within 1% of the old reach, at least
   25% fewer candidates, route check complete and clean).
2. **A longer shortest step for a long passage**
   (`Request::step_floor_isochrones`, default 200, `Warning::ShortestStepRaised`).
   With hazards active, the shortest step is held to at least the
   passage's estimated time (`distance / (0.6 · fastest speed)`) over 200.
   The 40 nm case (9 h) is under it and unchanged; 300 nm along a coast
   (68 h) gets 20 min. Coast, 300 nm: out of memory after 152 s → 4.2 s;
   the route arrives at 42.84 h (10 min steps: 42.86 h). Test: the second
   one in `perf_coastal.rs` and the `passage_floor_s` unit test.
3. **No list made to count a ring** (`Pool::count`, `tree_points` without
   holes): one `Vec` of every point per merge attempt, 313k attempts in the
   coastal run. About 0.1–0.2 s of 2 s; same numbers.

Tried and left: a finer mask (200 or 400 cells across instead of 100) saved
up to 17% here but makes the host's mask 4–16 times bigger, which I cannot
measure on a real chart; the per-isochrone point cap (600–1,500 points) made
the route worse (arrival +0.1–0.6%) and the run still 3–6× slower than the
step floor; no fine fan at all is 1.33 s with an arrival 0.3% later.
Allocation in `propagate_fan` (per point, 80k points) is not worth it. The
merge (`normalize`) is a classic port; its per-attempt cost is as the
classic's, and I did not touch it.

## What still misses at 12×

* **Coastal, 40 nm: 26 s against 15 s (1.7×).** At 6× it is 13 s, in
  target. It is under the 2× line of design §7.2, so no review is forced,
  but the target is missed on the slowest tablets. Cheap options, measured
  on the laptop (coastal, with the fixes above), none done because each
  is a choice for the design:
  * a shortest step of 10 min instead of 5: 0.67 s (×3.2 less), arrival
    +0.36%; 15 min: 0.31 s, arrival +1.6%;
  * a 7.5° fine fan: about 1.5 s, arrival +0.00%; no fine fan: 1.3 s,
    arrival +0.3% (the 5° fan is not buying much on this case);
  * a smaller `step_floor_isochrones` (50 would give about 8 min here).
  Parallelism is not available in wasm here, so the merge cannot be split
  over cores.
* **A real chart query** costs more than `FakeHazards`; the mask clears
  about 85% of the legs, so a query costs about 20 µs a leg or more before
  it is half the run; the spike must measure it.
* The 5 min shortest step, 5° fan and 3 h longest step are design
  defaults. A harbour-scale route (a few nm) is not measured.

## Guard

`golden/work.json` keeps the Work counts of the 25 golden scenarios, and
`crates/golden/tests/work_counts.rs` fails when one rises over 10% or falls
over 30% (and when two runs differ). Counts, not seconds, so it is the same
on any machine. These cases are not in that file.
