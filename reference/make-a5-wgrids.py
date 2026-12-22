#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Writes the small weather grids of the Task A5 propagate tests (docs/wgrid.md)
# into testdata/a5/. Run: python3 -I reference/make-a5-wgrids.py testdata/a5
# Both the C++ harness (reference/propagate-harness.cpp) and the Rust tests
# read these files.
import math, struct, sys, os

out = sys.argv[1]
T0 = 1798761600000            # 2027-01-01T00:00:00Z
south, north, west, east = 48.0, 52.0, -8.0, -2.0
cols, rows = 25, 17
times = [T0, T0 + 12 * 3600_000]


def write(name, quantity, f):
    comps = 2
    with open(os.path.join(out, name), "wb") as fh:
        fh.write(b"WGRD")
        fh.write(struct.pack("<III", 1, quantity, comps))
        fh.write(struct.pack("<4d", south, west, north, east))
        fh.write(struct.pack("<III", cols, rows, len(times)))
        fh.write(struct.pack("<%dq" % len(times), *times))
        for _ in times:
            for c in range(comps):
                vals = []
                for r in range(rows):
                    lat = south + (north - south) * r / (rows - 1)
                    for k in range(cols):
                        lon = west + (east - west) * k / (cols - 1)
                        vals.append(f(c, lat, lon))
                fh.write(struct.pack("<%df" % len(vals), *vals))


def uv_from(speed, from_deg):
    a = math.radians(from_deg)
    return -speed * math.sin(a), -speed * math.cos(a)


# wind from 270 at 6 m/s: u = +6, v = 0
write("wind-w270.wgrid", 1, lambda c, la, lo: (6.0, 0.0)[c])
# wind from 300 at 5.8 m/s
write("wind-uniform.wgrid", 1, lambda c, la, lo: uv_from(5.8, 300.0)[c])
# wind that veers 25 degrees per degree of latitude and of longitude
write("wind-veering.wgrid", 1,
      lambda c, la, lo: uv_from(7.0, 240.0 + 25.0 * (lo + 5.0) + 25.0 * (la - 50.0))[c])
# current
write("current.wgrid", 2,
      lambda c, la, lo: (0.4 + 0.1 * (lo + 5.0), 0.3 - 0.1 * (la - 50.0))[c])
