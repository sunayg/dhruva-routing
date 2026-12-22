# SPDX-License-Identifier: GPL-3.0-or-later
# Writes the input scripts for the IsoRoute golden tests (Task A6).
#   python3 -I reference/make-isoroute-cases.py crates/isochrone/tests/golden_isoroute
# Then, for each case: harness < NAME.in > NAME.out  (see
# build-isoroute-harness.sh and run-isoroute-golden.sh).
import math, os, random, sys

out = sys.argv[1]
os.makedirs(out, exist_ok=True)

def area(pts):  # pts are (x=lon, y=lat); positive = counter-clockwise
    a = 0.0
    for i in range(len(pts)):
        x1, y1 = pts[i]
        x2, y2 = pts[(i + 1) % len(pts)]
        a += x1 * y2 - x2 * y1
    return a / 2

def cw(pts):  # direction 1 is clockwise in (lon, lat)
    return pts if area(pts) < 0 else pts[::-1]

def ccw(pts):
    return pts if area(pts) > 0 else pts[::-1]

def ring(name, direction, pts):
    s = "ring %s %d %d\n" % (name, direction, len(pts))
    for x, y in pts:
        s += "%r %r\n" % (round(y, 9), round(x, 9))  # "lat lon"
    return s

def circle(cx, cy, r, n, phase=0.0):
    return [(cx + r * math.cos(phase + 2 * math.pi * i / n),
             cy + r * math.sin(phase + 2 * math.pi * i / n)) for i in range(n)]

def star(rng, cx, cy, rmin, rmax, n):
    angs = sorted(rng.uniform(0, 2 * math.pi) for _ in range(n))
    return [(cx + rng.uniform(rmin, rmax) * math.cos(a),
             cy + rng.uniform(rmin, rmax) * math.sin(a)) for a in angs]

def crescent(a0, a1, r_out, r_in, n):
    outer = [(r_out * math.cos(math.radians(a0 + (a1 - a0) * i / n)),
              r_out * math.sin(math.radians(a0 + (a1 - a0) * i / n))) for i in range(n + 1)]
    inner = [(r_in * math.cos(math.radians(a1 - (a1 - a0) * i / n)),
              r_in * math.sin(math.radians(a1 - (a1 - a0) * i / n))) for i in range(n + 1)]
    return outer + inner

cases = {}
sq = lambda x0, y0, x1, y1: [(x0, y0), (x0, y1), (x1, y1), (x1, y0)]  # clockwise
cases["squares_overlap"] = ring("A", 1, cw(sq(0, 0, 2, 2))) + ring("B", 1, cw(sq(1, 1, 3, 3))) + "merge A B 0\n"
cases["squares_disjoint"] = ring("A", 1, cw(sq(0, 0, 2, 2))) + ring("B", 1, cw(sq(5, 5, 7, 7))) + "merge A B 0\n"
cases["squares_nested_off"] = ring("A", 1, cw(sq(0, 0, 10, 10))) + ring("B", 1, cw(sq(3, 3, 5, 5))) + "merge A B 0\n"
cases["squares_nested_on"] = ring("A", 1, cw(sq(0, 0, 10, 10))) + ring("B", 1, cw(sq(3, 3, 5, 5))) + "merge A B 1\n"
cases["squares_nested_swapped"] = ring("A", 1, cw(sq(3, 3, 5, 5))) + ring("B", 1, cw(sq(0, 0, 10, 10))) + "merge A B 0\n"
cases["squares_edge_touch"] = ring("A", 1, cw(sq(0, 0, 2, 2))) + ring("B", 1, cw(sq(2, 0, 4, 2))) + "merge A B 0\n"
cases["squares_cross"] = ring("A", 1, cw(sq(0, 1, 6, 2))) + ring("B", 1, cw(sq(2, 0, 3, 5))) + "merge A B 0\n"
cases["squares_wrong_winding"] = ring("A", 1, ccw(sq(0, 0, 2, 2))) + ring("B", 1, ccw(sq(1, 1, 3, 3))) + "merge A B 0\n"
# a ring round an island: two crescents that overlap at both ends
crA = cw(crescent(70, 290, 3.0, 2.0, 24))
crB = cw(crescent(-110, 110, 3.0, 2.0, 24))
cases["annulus_on"] = ring("A", 1, crA) + ring("B", 1, crB) + "merge A B 1\n"
cases["annulus_off"] = ring("A", 1, crA) + ring("B", 1, crB) + "merge A B 0\n"
cases["annulus_reduce_on"] = ring("A", 1, crA) + ring("B", 1, crB) + "reduce 1 A B\n"
# bow tie and loops: self crossing rings
bow = [(0, 0), (2, 2), (2, 0), (0, 2)]
cases["bowtie_off"] = ring("A", 1, bow) + "normalize A 0\n"
cases["bowtie_rev_off"] = ring("A", 1, bow[::-1]) + "normalize A 0\n"
cases["bowtie_on"] = ring("A", 1, bow) + "normalize A 1\n"
loop = cw([(0, 0), (0, 4), (4, 4), (4, 0)])
# a ring with a small pigtail loop: a square whose top edge twists
pig = [(0, 0), (0, 4), (1.5, 4), (2.5, 5), (2.5, 3.5), (1.8, 4.8), (4, 4), (4, 0)]
cases["pigtail_off"] = ring("A", 1, pig) + "normalize A 0\n"
cases["pigtail_rev_off"] = ring("A", 1, pig[::-1]) + "normalize A 0\n"
# a big ring that crosses itself and leaves a hole of >= 24 points
big = cw(crescent(70, 290, 3.0, 2.0, 12)) + cw(crescent(-110, 110, 3.0, 2.0, 12))
cases["selfcross_hole_on"] = ring("A", 1, big) + "normalize A 1\n"
# three circles
c3 = [cw(circle(0, 0, 2, 40, 0.1)), cw(circle(1.5, 0.5, 2, 40, 0.3)), cw(circle(0.5, 1.8, 2, 40, 0.2))]
cases["circles3_reduce_off"] = "".join(ring("ABC"[i], 1, c3[i]) for i in range(3)) + "reduce 0 A B C\n"
cases["circles3_reduce_on"] = "".join(ring("ABC"[i], 1, c3[i]) for i in range(3)) + "reduce 1 A B C\n"
cases["circles3_reduce_cab"] = "".join(ring("ABC"[i], 1, c3[i]) for i in range(3)) + "reduce 0 C A B\n"
# six circles round an island
six = [cw(circle(2.5 * math.cos(2 * math.pi * k / 6), 2.5 * math.sin(2 * math.pi * k / 6), 1.6, 36, 0.05 * k)) for k in range(6)]
cases["circles6_island_on"] = "".join(ring("ABCDEF"[i], 1, six[i]) for i in range(6)) + "reduce 1 A B C D E F\n"
cases["circles6_island_off"] = "".join(ring("ABCDEF"[i], 1, six[i]) for i in range(6)) + "reduce 0 A B C D E F\n"
# random stars
rng = random.Random(20261223)
for k in range(12):
    a = cw(star(rng, 0, 0, 1.0, 3.0, 20 + k))
    b = cw(star(rng, rng.uniform(-1.5, 1.5), rng.uniform(-1.5, 1.5), 1.0, 3.0, 20 + 2 * k))
    cases["stars_pair_%02d" % k] = ring("A", 1, a) + ring("B", 1, b) + "merge A B %d\n" % (k % 2)
for k in range(6):
    rs = [cw(star(rng, rng.uniform(-2, 2), rng.uniform(-2, 2), 0.8, 2.5, 24)) for _ in range(5)]
    cases["stars_reduce_%02d" % k] = "".join(ring("ABCDE"[i], 1, rs[i]) for i in range(5)) + "reduce %d A B C D E\n" % (k % 2)
# duplicate and collinear points
dup = [(0, 0), (0, 0), (0, 2), (1, 2), (2, 2), (2, 0), (2, 0), (1, 0)]
cases["dup_points_merge"] = ring("A", 1, cw(dup)) + ring("B", 1, cw(sq(1, 1, 3, 3))) + "merge A B 0\n"
cases["dup_points_normalize"] = ring("A", 1, cw(dup)) + "normalize A 0\n"
# close points
cp = [(0, 0), (1e-6, 0), (0, 2), (0, 2 + 1e-6), (2, 2), (2, 0), (2, 1e-7)]
cases["close_points"] = ring("A", 1, cp) + "closepts A\n"
# the upstream test fixture: lat=i, lon=i*i / lat=i+1, lon=-(i*i+1)
fx = []
fx1 = []
for i in range(0, 8, 2):
    fx += [(i * i, i), (-(i * i + 1), i + 1)]
    fx1 += [(i * i + 1, i + 1), (-(i * i + 2), i + 2)]
fixture = ring("A", 1, fx) + ring("B", 1, fx1) + "child A B\n"
cases["fixture_queries"] = fixture + "".join(
    "contains A %r %r 1\nicount A %r %r\n" % (la, lo, la, lo)
    for (la, lo) in [(0.1, -0.2), (100.0, 100.0), (2.0, 3.0)]) + \
    "closest A 0 0\nclosest A 10 10\ncopy A C\nbounds A\ndump A\n"
cases["fixture_vertices"] = fixture + "".join(
    "icount A %r %r\n" % (y, x) for (x, y) in fx) + "".join(
    "icount A %r %r\n" % ((fx[i][1] + fx[(i + 1) % 8][1]) / 2, (fx[i][0] + fx[(i + 1) % 8][0]) / 2) for i in range(8)) + \
    "".join("contains A %r %r 1\n" % (y, x) for (x, y) in [((fx[a][0] + fx[b][0]) / 2, (fx[a][1] + fx[b][1]) / 2) for a, b in [(0, 1), (1, 2), (2, 0)]])
cases["fixture_normalize"] = ring("A", 1, fx) + "normalize A 0\n"
cases["fixture_merge"] = ring("A", 1, fx) + ring("B", 1, fx1) + "merge A B 0\n"
for name, text in cases.items():
    with open(os.path.join(out, name + ".in"), "w") as f:
        f.write(text)
print(len(cases), "cases")
