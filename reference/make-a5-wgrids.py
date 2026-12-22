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


def write(name, quantity, f, area=None, steps=None):
    comps = 2
    s_, w_, n_, e_ = area or (south, west, north, east)
    ts = steps or times
    with open(os.path.join(out, name), "wb") as fh:
        fh.write(b"WGRD")
        fh.write(struct.pack("<III", 1, quantity, comps))
        fh.write(struct.pack("<4d", s_, w_, n_, e_))
        fh.write(struct.pack("<III", cols, rows, len(ts)))
        fh.write(struct.pack("<%dq" % len(ts), *ts))
        for _ in ts:
            for c in range(comps):
                vals = []
                for r in range(rows):
                    lat = s_ + (n_ - s_) * r / (rows - 1)
                    for k in range(cols):
                        lon = w_ + (e_ - w_) * k / (cols - 1)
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

# --- places for the night and antimeridian cases (same wind everywhere:
# from 300 degrees at 5.8 m/s; 25 x 17 points over 4 degrees x 6 degrees)
uniform = lambda c, la, lo: uv_from(5.8, 300.0)[c]
write("wind-170e.wgrid", 1, uniform, area=(38.0, 167.0, 42.0, 173.0))
# 200 degrees east is 160 degrees west: the grid stores -163 ... -157
write("wind-200e.wgrid", 1, uniform, area=(38.0, -163.0, 42.0, -157.0))
# east edge exactly on 180: the point 179.98 east is inside
write("wind-180.wgrid", 1, uniform, area=(38.0, 174.0, 42.0, 180.0))
# 70 N, 21 June 2027 (midnight sun)
JUN21 = T0 + 171 * 86400_000
write("wind-70n-summer.wgrid", 1, uniform, area=(68.0, 3.0, 72.0, 9.0),
      steps=[JUN21, JUN21 + 12 * 3600_000])
# a current that flows toward 300 degrees (comes from 120, under 180), 0.5 m/s
# with a gentle gradient
write("current-nw.wgrid", 2,
      lambda c, la, lo: (0.5 * math.sin(math.radians(300.0)) + 0.02 * (lo + 5.0),
                         0.5 * math.cos(math.radians(300.0)) + 0.01 * (la - 50.0))[c])
