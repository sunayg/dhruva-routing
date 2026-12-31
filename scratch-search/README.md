<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Scratch: today's route search against a new one

Throwaway, not part of the plugin and not to be merged. `old` is
`isochrone::run::route` behind the plugin's own `ChartHazards`; `new` is
`src/new.rs` (sketch on a rough world map, refine in a strip with real chart
answers, check every leg at the end). Both ask `ChartQuery` behind the app's
limits (100 calls a second, the CPU budget). `synth` charts are the built-in
coast with made-up rocks and shoals; `cm93` reads `DHRUVA_TEST_CM93`.
The wind is made up in both.

    cargo run --release -- synth 2 both
