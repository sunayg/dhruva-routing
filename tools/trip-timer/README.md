# trip-timer

Times real trips through the routing plugin's own job (`run_batch`, so
`trip::plan` and `passage`) over Dhruva's real chart service with its
limits: 100 requests a second and the CPU budget. Then it checks every route
again: each leg (and each leg of the draft route) by the exact chart check,
and each leg sailed in 300 s slices by `Motion::leg`.

Its own Cargo workspace: not part of the plugin's build. CI builds it and
runs one tiny trip, so that it does not fall behind the job. The wind is made up by formula. Times are of native code; the
plugin runs as WebAssembly, which is slower.

## Run

From this folder:

```sh
cargo run --release -- synth harbour
cargo run --release -- synth all --out synth.jsonl

DHRUVA_TEST_CM93=/path/to/cm93 cargo run --release -- cm93 all --out cm93.jsonl
```

`synth` is the built-in base map with made-up rocks and shoals. `cm93` reads
your own CM93 set; no chart files belong in this repository.

Options: `--leaving N` (leaving times 6 h apart, 1 to 6, default 3),
`--boat sail|motor|both`, `--anchor M` (a sailing boat may anchor in water no
deeper than M metres), `--time-limit S` (for each trip, all its leaving times,
default 900), `--out FILE` (one JSON line a trip), `--tile-ms MS` (how long
a `synth` chart tile takes to load, default 6.5), `--where`.

`breakwater` (run by name, with `--depth 10` and `--wind-from DEG`) is the
narrow way of dhruva-nav #293. Lines on stderr that start with `way:` say how
much room a known way has, and `trace:` what each search came to. Neither
tells a position.

Without `--where` no positions of dangers are printed or written, only trip
names and counts. `--where` is for your own machine.

Trips: `harbour mumbai-coast islands muscat hormuz chennai beat-harbour
run-harbour beat-strait run-strait beat-narrows run-narrows newport
newport-stop tide over-limit`.

## Reading the table

`first_s` is the first leaving time, `next_s` the later ones (they reuse
chart blocks). `check`, `mask`, `depth` are chart calls of all leaving times;
`busy` and `rate` the ones turned away. `peakMiB` is the most memory the
search counted. `nm`, `hours`, `turns` (tacks and gybes) and `points` are of
the first leaving time. At the end: the result, `clear` or `BAD <class>`,
`sailable` or `NOT`.

The exit code is 1 if anything is `BAD` or `NOT`, or if any leaving time of
any trip was not reached (no route, part of one, a time limit); a route over
the limits counts as reached. It is 2 if a trip could not be run and
nothing else was wrong.

The search's tally (sketches, fine searches, chart failures) is not shown:
the job does not hand it out.
