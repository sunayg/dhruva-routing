<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Dhruva routing plugin

Weather routing for [Dhruva](https://github.com/sunayg/dhruva-nav), for sail
and power boats: an isochrone search ported from OpenCPN's
`weather_routing_pi` 1.x (classic engine, tag v1.15.45.7), checked against
chart land and depths, with multi-leg trips, stops and via marks. The result
is a draft route the user approves.

## Using it

1. Tap a place on the chart, then **Route here**.
2. Pick your boat (a typical one, or your polar file) and **Find route**.
3. Read when you arrive and whether the way was checked, then **Save as
   route**. You approve the draft before it becomes a route.

You can leave now or at any day and time, set the wind by hand, and compare
up to 6 routes of one trip. On the chart the picked route is bold, the others
thin, each with its letter; legs whose depth could not be checked are dashed.
A boat moves along the picked route with the time bar, and a chart button
says when it arrives. Not for primary navigation.

Design, in dhruva-nav under `docs/superpowers/`:
`specs/2026-12-22-routing-plugin-design.md` (the search) and
`specs/2026-12-29-simpler-routing-design.md` (the panel and the chart).
Licence: GPL-3.0-or-later.

- `crates/polar`: polar and boat files, power-boat profiles.
- `crates/isochrone`: the engine.
- `crates/trip`: trips, stops, via marks and gates.
- `crates/golden`: comparison against the C++ reference.
- `reference/`: the C++ reference runner.
