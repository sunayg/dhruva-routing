#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Writes the golden scenarios (design §9.2) into scenarios/. Run:
#   python3 -I reference/make-a8-scenarios.py scenarios
# The weather they name is written by tools/make-wgrid into testdata/wgrid/.
# All paths in a scenario are relative to the scenario file. Every scenario
# uses a fixed step and the classic's default settings except for the keys it
# lists; scenarios/README.md describes the format.
import json, math, os, sys

out = sys.argv[1]
T0 = 1798761600000  # 2027-01-01T00:00:00Z
START = (50.0, -5.0)
W = "../testdata/wgrid/"
P = "../testdata/polars/"


def gc_dest(lat, lon, brg, nm):
    R = 3440.065
    la1, lo1, b, d = math.radians(lat), math.radians(lon), math.radians(brg), nm / R
    la2 = math.asin(math.sin(la1) * math.cos(d) + math.cos(la1) * math.sin(d) * math.cos(b))
    lo2 = lo1 + math.atan2(math.sin(b) * math.sin(d) * math.cos(la1),
                           math.cos(d) - math.sin(la1) * math.sin(la2))
    return round(math.degrees(la2), 9), round(math.degrees(lo2), 9)


def scenario(name, desc, brg, nm, wind, settings, polar="cruiser-35ft.pol", boat=None,
             current=None, steps=300):
    end = gc_dest(START[0], START[1], brg, nm)
    sc = {
        "name": desc,
        "start": {"lat": START[0], "lon": START[1]},
        "end": {"lat": end[0], "lon": end[1]},
        "departure_ms": T0,
    }
    if boat:
        sc["boat"] = P + boat
    else:
        sc["polar"] = P + polar
    sc["wind"] = W + wind
    if current:
        sc["current"] = W + current
    sc["settings"] = dict(delta_time_s=3600, **settings)
    sc["max_steps"] = steps
    with open(os.path.join(out, name + ".json"), "w") as f:
        json.dump(sc, f, indent=1)
        f.write("\n")


NEWTON = {"integrator": "newton"}
RK4 = {"integrator": "runge_kutta"}

# uniform wind, 6 m/s, from each compass point; 60 nm east, a 35 ft cruiser
for d in ["n", "ne", "e", "se", "s", "sw", "w", "nw"]:
    scenario("uniform-" + d, f"uniform wind from the {d.upper()}, 60 nm east, cruiser, Newton",
             90, 60, f"uniform-{d}.wgrid", NEWTON)
scenario("uniform-w-rk4", "uniform wind from the W, 60 nm east, cruiser, Runge-Kutta",
         90, 60, "uniform-w.wgrid", RK4)
for tag, integ, label in [("", NEWTON, "Newton"), ("-rk4", RK4, "Runge-Kutta")]:
    scenario("veering" + tag, f"a wind that veers in place and time, 80 nm north-east, {label}",
             40, 80, "veering.wgrid", dict(integ, by_deg=5))
    scenario("gradient" + tag, f"wind from 250 degrees growing from 3 to 12 m/s eastwards, 70 nm east, {label}",
             90, 70, "gradient.wgrid", integ)
    scenario("hole" + tag, f"a calm patch across the way, 60 nm east, {label}",
             90, 60, "hole.wgrid", integ)
    scenario("current" + tag, f"a cross current, wind from 300, 70 nm east-south-east, {label}",
             100, 70, "wind-300.wgrid", dict(integ, currents=True), current="current-cross.wgrid")
PEN = dict(NEWTON, max_search_angle_deg=120, by_deg=5, tacking_time_s=60, jibing_time_s=45,
           upwind_efficiency=0.95, downwind_efficiency=0.9, night_efficiency=0.9)
scenario("penalties-tack", "chaotic wind, 60 nm west into it: a minute lost in every tack; efficiencies below 1",
         290, 60, "chaos.wgrid", PEN)
scenario("penalties-jibe", "chaotic wind, 70 nm east: 45 s lost in every jibe; efficiencies below 1",
         80, 70, "chaos.wgrid", PEN)
scenario("motor", "a calm patch; the engine runs below 4 kn of boat speed at 5 kn",
         90, 60, "hole.wgrid",
         dict(NEWTON, use_motor=True, motor_speed_threshold_kn=4, motor_speed_kn=5))
scenario("inverted", "chaotic wind with inverted regions on (a hole in isochrone 9)",
         90, 70, "chaos.wgrid",
         dict(NEWTON, inverted_regions=True, max_search_angle_deg=120, by_deg=5))
scenario("max-wind", "wind grows to the north; a 17 kn limit binds in the north only",
         65, 60, "northly-gale.wgrid", dict(NEWTON, max_true_wind_kn=17))
scenario("two-polars", "a boat with a racer and a cruiser polar, 2 minutes per sail change, chaotic wind",
         90, 70, "chaos.wgrid",
         dict(NEWTON, sail_plan_change_time_s=120), boat="two-sail.xml")
scenario("power-7kn", "a flat 7 kn polar, headings 0 to 180 by 10",
         90, 60, "uniform-w.wgrid", dict(NEWTON, from_deg=0, to_deg=180, by_deg=10), polar="flat-7kn.pol")
# the classic's arrival quirk (RoutePoint.cpp:512, PropagateToPoint): an end
# clockwise of the wind-from direction is never solved, and the arrival is the
# end of the step. A flat 6 kn polar makes the true arrival simple: distance
# over 6 kn. `crates/golden/tests/upstream_bugs.rs` holds the hand-worked value.
scenario("arrival-quirk", "60 nm due north in a west wind, flat 6 kn polar: the classic's arrival is the end of the step",
         0, 60, "uniform-w.wgrid", NEWTON, polar="flat-6kn.pol")
