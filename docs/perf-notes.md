<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Run time and memory: first numbers

Task A12, design §7.2. **Only a guide.** Measured natively, release build,
on the build laptop (one run each, one at a time, nothing else heavy
running). A budget tablet (Snapdragon 680 class, wasm in Wasmtime) is
about **6–12 times slower** than this (design §7.1). The code to repeat it:

    cargo run --release -p golden --example perf -- coastal|passage|ocean

The boat is `testdata/polars/cruiser-35ft.pol` with Dhruva's new-route
defaults (26 headings, diverted 120°, exact arrival), step follows the
water (5 min to 3 h), wind about 14 kn from the WSW, veering a little with
place and time (synthetic `.wgrid`, built in the example).

| Case | Wall (laptop) | At 6× | At 12× | Target | Isochrones | Candidates | Points merged | Budget peak | Max RSS | Memory target |
|---|---|---|---|---|---|---|---|---|---|---|
| Coastal, 40 nm, island + headland + shoal + coast (FakeHazards, 7 h trip) | 4.80 s | 29 s | 58 s | 15 s | 62 | 2,828,400 | 1,851,881 | 22.7 MiB | 15.6 MiB | 64 MiB |
| Passage, 300 nm, open water, no hazards, 47 h | 0.11 s | 0.7 s | 1.3 s | 90 s | 23 | 80,496 | 63,088 | 4.1 MiB | 7.6 MiB | 128 MiB |
| Ocean, 1,500 nm, open water, no hazards, 9.2 days | 1.82 s | 11 s | 22 s | 5 min | 81 | 1,035,840 | 836,828 | 24.6 MiB | 23.3 MiB | 192 MiB |

Coastal also asked the safety check about 138,876 legs and the mask cleared
1,624,120 without asking (an engine call costs more on a real chart than
in `FakeHazards`, which is geometry only).

## What would miss the targets at 12×

- **Coastal misses, at 6× as well.** 58 s against 15 s (about 4×; the
  design's "more than 2× over means a design review" line, §7.2). It makes
  62 isochrones for a 7 h trip, probably because the water-following step shrinks to
  5 min near the island, headland and shoal, and the candidates add up to
  2.8 million. Real chart queries will cost more than `FakeHazards`.
  Ideas to measure first: a larger minimum step, fewer headings near land,
  a tighter point cap. Not done here.
- Passage and ocean are far inside their targets, but both ran in open
  water with no hazards, so the step stayed at its 3 h maximum. A 300 nm
  passage along a coast will look more like the coastal case and is the
  case to measure next (a real-chart run in the spike).
- Memory is fine in all three (budget peak 25 MiB at most, against 64, 128
  and 192 MiB). The budget figure is the run's own count and tracks the
  heap within 25% (A7 test); max RSS here includes the weather grid and the
  process, on the host.

## Guard

`golden/work.json` keeps the Work counts of the 25 golden scenarios, and
`crates/golden/tests/work_counts.rs` fails when one rises over 10% or falls
over 30% (and when two runs differ). Counts, not seconds, so it is the same
on any machine. These three cases are not in that file.
