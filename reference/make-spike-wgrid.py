#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Writes the spike scenario's wind grid (docs/wgrid.md) and prints the end
# point. Run: python3 -I reference/make-spike-wgrid.py reference/scenarios
import math, struct, sys, os

out = sys.argv[1]
M_PER_NM = 1852.0
R_NM = 3440.065
start = (50.0, -5.0)
dist_nm, brg = 60.0, math.radians(90.0)
lat1, lon1 = map(math.radians, start)
d = dist_nm / R_NM
lat2 = math.asin(math.sin(lat1) * math.cos(d) + math.cos(lat1) * math.sin(d) * math.cos(brg))
lon2 = lon1 + math.atan2(math.sin(brg) * math.sin(d) * math.cos(lat1),
                         math.cos(d) - math.sin(lat1) * math.sin(lat2))
end = (math.degrees(lat2), math.degrees(lon2))
print("end lat %.9f lon %.9f" % end)

dep_ms = 1798761600000  # 2027-01-01T00:00:00Z
south, north, west, east = 48.5, 51.5, -7.0, 0.0
cols, rows, steps = 71, 31, 36
u, v = 6.0, 0.0  # wind FROM 270 blows towards the east: u = +6 m/s
times = [dep_ms + h * 3600_000 for h in range(steps)]
with open(os.path.join(out, "spike-wind.wgrid"), "wb") as f:
    f.write(b"WGRD")
    f.write(struct.pack("<III", 1, 1, 2))
    f.write(struct.pack("<4d", south, west, north, east))
    f.write(struct.pack("<III", cols, rows, steps))
    f.write(struct.pack("<%dq" % steps, *times))
    for _ in range(steps):
        f.write(struct.pack("<%df" % (rows * cols), *([u] * (rows * cols))))
        f.write(struct.pack("<%df" % (rows * cols), *([v] * (rows * cols))))
