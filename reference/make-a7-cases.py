#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Writes the weather grids and scenarios of the Task A7 whole-run comparison
# into testdata/a7/ (docs/wgrid.md, reference/runner.cpp). Run:
#   python3 -I reference/make-a7-cases.py testdata/a7
# Both the C++ runner and the Rust tests (crates/isochrone/tests/a7_golden.rs)
# read these files; `*.ref.json` is what the runner printed for each
# scenario (reference/README.md, "Whole-run references").
import json, math, os, struct, sys

out = sys.argv[1]
T0 = 1798761600000  # 2027-01-01T00:00:00Z
HOUR = 3600_000
south, north, west, east = 48.0, 52.0, -8.0, -2.0
cols, rows = 25, 17


def write_grid(name, quantity, f, steps):
    comps = 2
    times = [T0 + h * HOUR for h in steps]
    with open(os.path.join(out, name), "wb") as fh:
        fh.write(b"WGRD")
        fh.write(struct.pack("<III", 1, quantity, comps))
        fh.write(struct.pack("<4d", south, west, north, east))
        fh.write(struct.pack("<III", cols, rows, len(times)))
        fh.write(struct.pack("<%dq" % len(times), *times))
        for h in steps:
            for c in range(comps):
                vals = []
                for r in range(rows):
                    lat = south + (north - south) * r / (rows - 1)
                    for k in range(cols):
                        lon = west + (east - west) * k / (cols - 1)
                        vals.append(f(c, lat, lon, h))
                fh.write(struct.pack("<%df" % len(vals), *vals))


def uv_from(speed, from_deg):
    a = math.radians(from_deg)
    return -speed * math.sin(a), -speed * math.cos(a)


# 1. the spike: wind from 270 at 6 m/s everywhere (u = +6, v = 0)
write_grid("spike.wgrid", 1, lambda c, la, lo, h: (6.0, 0.0)[c], range(0, 25, 3))
# 2. a wind that veers with place and with time: 7 m/s from 240 + 20 degrees
#    per degree of longitude and latitude, and 2 degrees an hour
write_grid(
    "veering.wgrid", 1,
    lambda c, la, lo, h: uv_from(7.0, 240.0 + 20.0 * (lo + 5.0) + 20.0 * (la - 50.0) + 2.0 * h)[c],
    range(0, 25, 3))
# 3. a steady wind from 300 at 5.8 m/s, and a current that has a cross
#    component and changes with the place
write_grid("wind300.wgrid", 1, lambda c, la, lo, h: uv_from(5.8, 300.0)[c], range(0, 25, 3))
write_grid(
    "current.wgrid", 2,
    lambda c, la, lo, h: (0.5 * math.sin(math.radians(20.0)) + 0.05 * (lo + 5.0),
                          0.5 * math.cos(math.radians(20.0)) + 0.04 * (la - 50.0))[c],
    range(0, 25, 3))
# 4. wind from the north, for the "can't point inside 45 degrees" run
write_grid("north.wgrid", 1, lambda c, la, lo, h: (0.0, -6.0)[c], range(0, 25, 3))
# 5. the spike's wind, but a forecast of 6 hours only
write_grid("spike_short.wgrid", 1, lambda c, la, lo, h: (6.0, 0.0)[c], range(0, 7, 3))
# 6. a wind that turns by up to 100 degrees over a degree or so of latitude
#    and longitude and over the day: fronts fold over and leave inverted
#    regions (one in isochrone 9 of the "inverted" run)
write_grid(
    "chaos.wgrid", 1,
    lambda c, la, lo, h: uv_from(
        7.0, 270.0 + 100.0 * math.sin(5.0 * (lo + 5.0) + 0.3 * h) * math.cos(5.0 * (la - 50.0)))[c],
    range(0, 25, 3))


def scenario(name, desc, end, polar, wind, settings, current=None, steps=300, isochrones=None):
    sc = {
        "name": desc,
        "start": {"lat": 50.0, "lon": -5.0},
        "end": {"lat": end[0], "lon": end[1]},
        "departure_ms": T0,
        "polar": "../polars/" + polar,
        "wind": wind,
        "settings": settings,
        "max_steps": steps,
    }
    if current:
        sc["current"] = current
    if isochrones:
        # the runner counts the turns of its loop (some only fetch weather);
        # the Rust engine counts isochrones, the start included
        sc["max_isochrones"] = isochrones
    with open(os.path.join(out, name + ".json"), "w") as f:
        json.dump(sc, f, indent=1)
        f.write("\n")


def gc_dest(lat, lon, brg, nm):
    R = 3440.065
    la1, lo1, b, d = math.radians(lat), math.radians(lon), math.radians(brg), nm / R
    la2 = math.asin(math.sin(la1) * math.cos(d) + math.cos(la1) * math.sin(d) * math.cos(b))
    lo2 = lo1 + math.atan2(math.sin(b) * math.sin(d) * math.cos(la1),
                           math.cos(d) - math.sin(la1) * math.sin(la2))
    return math.degrees(la2), math.degrees(lo2)


scenario("spike", "spike: 60 nm due east, wind from 270 at 6 m/s, flat 6 kn polar, 1 h, Newton",
         gc_dest(50.0, -5.0, 90.0, 60.0), "flat-6kn.pol", "spike.wgrid",
         {"delta_time_s": 3600, "integrator": "newton"})
scenario("veering", "a veering wind, a cruiser polar, 80 nm to the north-east, 1 h, Newton",
         gc_dest(50.0, -5.0, 40.0, 80.0), "cruiser-35ft.pol", "veering.wgrid",
         {"delta_time_s": 3600, "integrator": "newton", "by_deg": 5})
scenario("current", "a cross current, a cruiser polar, 70 nm east, 1 h, Runge-Kutta",
         gc_dest(50.0, -5.0, 100.0, 70.0), "cruiser-35ft.pol", "wind300.wgrid",
         {"delta_time_s": 3600, "integrator": "runge_kutta", "currents": True},
         current="current.wgrid")
scenario("upwind45", "wind from the north, 60 nm north, no angle under 45, 1 h",
         gc_dest(50.0, -5.0, 0.0, 60.0), "flat-6kn.pol", "north.wgrid",
         {"delta_time_s": 3600, "integrator": "newton", "from_deg": 45, "to_deg": 180,
          "by_deg": 15, "max_diverted_course_deg": 180,
          "tacking_time_s": 90, "jibing_time_s": 60})
scenario("inverted", "chaotic wind, a cruiser polar, 70 nm east, inverted regions on (a hole in isochrone 9)",
         gc_dest(50.0, -5.0, 90.0, 70.0), "cruiser-35ft.pol", "chaos.wgrid",
         {"delta_time_s": 3600, "integrator": "newton", "inverted_regions": True,
          "max_search_angle_deg": 120, "by_deg": 5})
# the same run stopped by its step limit while the front has the hole: the
# route goes to the nearest point of a front with an inverted region
scenario("inverted_stop", "the inverted run, stopped at isochrone 9 (which has the hole)",
         gc_dest(50.0, -5.0, 90.0, 70.0), "cruiser-35ft.pol", "chaos.wgrid",
         {"delta_time_s": 3600, "integrator": "newton", "inverted_regions": True,
          "max_search_angle_deg": 120, "by_deg": 5}, steps=10, isochrones=10)
scenario("maneuvers", "chaotic wind, a cruiser polar, 70 nm east with a minute lost in every tack and jibe",
         gc_dest(50.0, -5.0, 90.0, 70.0), "cruiser-35ft.pol", "chaos.wgrid",
         {"delta_time_s": 3600, "integrator": "newton", "max_search_angle_deg": 120,
          "by_deg": 5, "tacking_time_s": 60, "jibing_time_s": 45})
scenario("blocked", "wind over the 5 kn limit: nothing can move, 60 nm east",
         gc_dest(50.0, -5.0, 90.0, 60.0), "flat-6kn.pol", "spike.wgrid",
         {"delta_time_s": 3600, "integrator": "newton", "max_true_wind_kn": 5})
scenario("forecast_ended", "60 nm east at 6 kn needs 10 h; the forecast has 6",
         gc_dest(50.0, -5.0, 90.0, 60.0), "flat-6kn.pol", "spike_short.wgrid",
         {"delta_time_s": 3600, "integrator": "newton"})
