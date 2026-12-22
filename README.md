<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Dhruva routing plugin

Weather routing for [Dhruva](https://github.com/sunayg/dhruva-nav), for sail
and power boats: an isochrone search ported from OpenCPN's
`weather_routing_pi` 1.x (classic engine, tag v1.15.45.7), checked against
chart land and depths, with multi-leg trips, stops and via marks. The result
is a draft route the user approves.

Design: `docs/superpowers/specs/2026-12-22-routing-plugin-design.md` and
plan `docs/superpowers/plans/2026-12-23-routing-plugin.md` in dhruva-nav.
Licence: GPL-3.0-or-later.

- `crates/polar`: polar and boat files, power-boat profiles.
- `crates/isochrone`: the engine.
- `crates/trip`: trips, stops, via marks and gates.
- `crates/golden`: comparison against the C++ reference.
- `reference/`: the C++ reference runner.
