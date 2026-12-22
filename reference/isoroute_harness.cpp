// SPDX-License-Identifier: GPL-3.0-or-later
//
// Contains a verbatim copy of RouteMap::ReduceList and test fixtures from
// weather_routing_pi v1.15.45.7 (commit
// ed07e567c22e5c65d1711f7a4ded654101912043):
//   Copyright (C) 2015 by OpenCPN development team
//   This program is free software; you can redistribute it and/or modify
//   it under the terms of the GNU General Public License as published by
//   the Free Software Foundation; either version 3 of the License, or
//   (at your option) any later version.
//
// Reference harness for the isochrone merging port (Task A6): drives the
// CLASSIC IsoRoute code (weather_routing_pi v1.15.45.7) from a small script
// on stdin and prints every ring in full (points in order from the head of
// the skip list, skip list entries, children). The Rust golden tests
// compare against this output, point by point.
//
// Build: reference/build-isoroute-harness.sh
//
// Script (one command per line, numbers in plain text):
//   ring ID DIR N        then N lines "lat lon"      make a ring
//   child PARENT CHILD                                add a child ring
//   merge A B INV        classic Merge(rl, A, B, 0, INV)
//   normalize A INV      classic Normalize(rl, A, A, 0, INV)
//   reduce INV ID...     classic ReduceList, then ReduceClosePoints
//   closepts ID          ReduceClosePoints on one ring
//   contains ID LAT LON CH   Contains(pos, CH)
//   icount ID LAT LON    IntersectionCount
//   closest ID LAT LON   ClosestPosition
//   copy ID NEWID        copy constructor
//   bounds ID            FindIsoRouteBounds (moves the skip head)
//   dump ID
//   updtable             the UPDATE_STATE macro, every state and position
//   inttable             TestIntersectionXY on a grid: one result per line for
//                        the 4^8 integer grid in loop order (a outermost,
//                        h innermost), then "intf" lines for near misses
#include <wx/wx.h>

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <list>
#include <map>
#include <sstream>
#include <string>
#include <vector>

#include "IsoRoute.h"
#include "Position.h"
#include "RouteMap.h"

bool Normalize(IsoRouteList& rl, IsoRoute* route1, IsoRoute* route2, int level,
               bool inverted_regions);

// The macros and the segment test are private to IsoRoute.cpp: they are
// pulled in from the pinned source text (see build-isoroute-harness.sh).
enum { MINLON, MAXLON, MINLAT, MAXLAT };
#include "iso_macros.inc"

static int upd(int& state, int quadrant, double sx, double sy, double minx,
               double maxx, double miny, double maxy) {
  UPDATE_STATE(state, quadrant, skip, s, )
  return 0; /* the switch broke out: carry on with the segment test */
skip:
  return 1; /* goto skip */
}

static std::map<std::string, IsoRoute*> routes;

// Every Position gets a serial when the script makes it, kept in the
// otherwise unused `jibes` field (the classic copy constructor copies it, as
// the Rust payload is cloned). Printed with each point so the golden test
// sees WHICH point survives a merge or a close-points pass, not only where
// it is.
static int serial = 0;

static const char* pr(double v) {
  static char buf[8][64];
  static int k = 0;
  k = (k + 1) & 7;
  snprintf(buf[k], 64, "%.17g", v);
  return buf[k];
}

static void dump(IsoRoute* r, const char* tag) {
  if (!r->skippoints) {
    printf("%s empty dir=%d\n", tag, r->direction);
    return;
  }
  int n = r->Count();
  printf("%s dir=%d n=%d skips=%d children=%d\n", tag, r->direction, n,
         r->SkipCount(), (int)r->children.size());
  Position* head = r->skippoints->point;
  Position* p = head;
  do {
    printf(" p %s %s %d\n", pr(p->lat), pr(p->lon), p->jibes);
    p = p->next;
  } while (p != head);
  SkipPosition* s = r->skippoints;
  do {
    int idx = 0;
    Position* q = head;
    while (q != s->point) {
      q = q->next;
      idx++;
    }
    printf(" s %d %d\n", idx, s->quadrant);
    s = s->next;
  } while (s != r->skippoints);
  for (IsoRouteList::iterator it = r->children.begin(); it != r->children.end();
       ++it)
    dump(*it, "child");
}

static void dumplist(IsoRouteList& rl) {
  printf("list %d\n", (int)rl.size());
  for (IsoRouteList::iterator it = rl.begin(); it != rl.end(); ++it)
    dump(*it, "route");
}

static bool ReduceList(IsoRouteList& merged, IsoRouteList& routelist,
                       bool inv) {
  IsoRouteList unmerged;
  while (!routelist.empty()) {
    IsoRoute* r1 = routelist.front();
    routelist.pop_front();
    while (!routelist.empty()) {
      IsoRoute* r2 = routelist.front();
      routelist.pop_front();
      IsoRouteList rl;
      if (Merge(rl, r1, r2, 0, inv)) {
        routelist.splice(routelist.end(), rl);
        goto remerge;
      } else
        unmerged.push_back(r2);
    }
    merged.push_back(r1);
  remerge:
    routelist.splice(routelist.end(), unmerged);
  }
  return true;
}

int main() {
  std::string line;
  while (std::getline(std::cin, line)) {
    std::istringstream in(line);
    std::string cmd;
    in >> cmd;
    if (cmd.empty() || cmd[0] == '#') continue;
    if (cmd == "ring") {
      std::string id;
      int dir, n;
      in >> id >> dir >> n;
      std::vector<Position*> ps;
      for (int i = 0; i < n; i++) {
        double lat, lon;
        std::getline(std::cin, line);
        std::istringstream pl(line);
        pl >> lat >> lon;
        ps.push_back(new Position(lat, lon));
        ps.back()->jibes = ++serial;
      }
      for (int i = 0; i < n; i++) {
        ps[i]->prev = ps[(i + n - 1) % n];
        ps[i]->next = ps[(i + 1) % n];
      }
      routes[id] = new IsoRoute(ps[0]->BuildSkipList(), dir);
      dump(routes[id], "input");
    } else if (cmd == "child") {
      std::string a, b;
      in >> a >> b;
      routes[b]->parent = routes[a];
      routes[a]->children.push_back(routes[b]);
    } else if (cmd == "merge") {
      std::string a, b;
      int inv;
      in >> a >> b >> inv;
      IsoRouteList rl;
      bool ok = Merge(rl, routes[a], routes[b], 0, inv != 0);
      printf("merge %d\n", ok ? 1 : 0);
      if (ok)
        dumplist(rl);
      else {
        dump(routes[a], "a");
        dump(routes[b], "b");
      }
    } else if (cmd == "normalize") {
      std::string a;
      int inv;
      in >> a >> inv;
      IsoRouteList rl;
      bool ok = Normalize(rl, routes[a], routes[a], 0, inv != 0);
      printf("normalize %d\n", ok ? 1 : 0);
      dumplist(rl);
    } else if (cmd == "reduce") {
      int inv;
      in >> inv;
      IsoRouteList routelist, merged;
      std::string id;
      while (in >> id) routelist.push_back(routes[id]);
      ReduceList(merged, routelist, inv != 0);
      for (IsoRouteList::iterator it = merged.begin(); it != merged.end(); ++it)
        (*it)->ReduceClosePoints();
      printf("reduce\n");
      dumplist(merged);
    } else if (cmd == "closepts") {
      std::string a;
      in >> a;
      routes[a]->ReduceClosePoints();
      dump(routes[a], "closepts");
    } else if (cmd == "contains" || cmd == "icount") {
      std::string a;
      double lat, lon;
      int ch = 1;
      in >> a >> lat >> lon;
      if (cmd == "contains") in >> ch;
      Position p(lat, lon);
      if (cmd == "contains")
        printf("contains %d\n", routes[a]->Contains(p, ch != 0));
      else
        printf("icount %d\n", routes[a]->IntersectionCount(p));
    } else if (cmd == "closest") {
      std::string a;
      double lat, lon, d;
      in >> a >> lat >> lon;
      Position* p = routes[a]->ClosestPosition(lat, lon, &d);
      printf("closest %s %s %s %d\n", pr(p->lat), pr(p->lon), pr(d), p->jibes);
    } else if (cmd == "copy") {
      std::string a, b;
      in >> a >> b;
      routes[b] = new IsoRoute(routes[a], nullptr);
      dump(routes[b], "copy");
    } else if (cmd == "bounds") {
      std::string a;
      in >> a;
      double b[4];
      routes[a]->FindIsoRouteBounds(b);
      printf("bounds %s %s %s %s\n", pr(b[0]), pr(b[1]), pr(b[2]), pr(b[3]));
      dump(routes[a], "bounds");
    } else if (cmd == "dump") {
      std::string a;
      in >> a;
      dump(routes[a], "dump");
    } else if (cmd == "updtable") {
      /* state x quadrant x 5 x-places x 5 y-places (below, = min, inside,
         = max, above) for a box [10,20] x [100,200] */
      double xs[5] = {5, 10, 15, 20, 25}, ys[5] = {50, 100, 150, 200, 250};
      for (int st = 0; st <= 32; st += 4)
        for (int q = 0; q < 4; q++)
          for (int xi = 0; xi < 5; xi++)
            for (int yi = 0; yi < 5; yi++) {
              int state = st;
              int sk = upd(state, q, xs[xi], ys[yi], 10, 20, 100, 200);
              printf("upd %d %d %d %d -> %d %d\n", st, q, xi, yi, sk, state);
            }
    } else if (cmd == "inttable") {
      /* every segment pair on a small integer grid, plus near-parallel and
         near-touching cases */
      for (int a = 0; a < 4; a++)
        for (int b = 0; b < 4; b++)
          for (int c = 0; c < 4; c++)
            for (int d = 0; d < 4; d++)
              for (int e = 0; e < 4; e++)
                for (int f = 0; f < 4; f++)
                  for (int g = 0; g < 4; g++)
                    for (int h = 0; h < 4; h++) {
                      int r = TestIntersectionXY(a, b, c, d, e, f, g, h);
                      printf("%d\n", r);
                    }
      double eps[] = {1e-9, 1e-12, 1e-15, 3e-8, 1e-5};
      for (double ep : eps) {
        double t[][8] = {
            {0, 0, 1, 1, 0.5, 0.5 + ep, 1.5, 1.5 + ep},
            {0, 0, 1, 0, 0.5, ep, 0.5, 1},
            {0, 0, 1, 0, ep, -1, ep, 1},
            {0, 0, 1, 0, 1 - ep, -1, 1 - ep, 1},
            {0, 0, 1, 1, 0, ep, 1, 1 + ep},
            {0, 0, ep, ep, 0, 1, 1, 0},
            {0, 0, 1, 1, 0.5, 0.5, 0.5 + ep, 0.5},
        };
        for (auto& v : t) {
          int r = TestIntersectionXY(v[0], v[1], v[2], v[3], v[4], v[5], v[6],
                                     v[7]);
          printf("intf %s %s %s %s %s %s %s %s -> %d\n", pr(v[0]), pr(v[1]),
                 pr(v[2]), pr(v[3]), pr(v[4]), pr(v[5]), pr(v[6]), pr(v[7]), r);
        }
      }
    } else {
      printf("unknown command %s\n", cmd.c_str());
    }
  }
  return 0;
}
