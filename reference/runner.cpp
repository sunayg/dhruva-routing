// SPDX-License-Identifier: GPL-3.0-or-later
//
// Reference runner: routes one scenario with the CLASSIC weather_routing_pi
// code (v1.15.45.7), without OpenCPN and without a display.
//
//   runner scenario.json out.json
//
// Weather approach (a): the runner reads a .wgrid file, and for each time the
// router asks for it builds a GribRecord pair (u, v) in memory, linearly
// interpolated in time between the two surrounding wgrid steps. The classic
// GribRecord code does the spatial interpolation, unchanged. So the router
// sees what the OpenCPN GRIB plugin would give it ("timeline record set").
//
// Scenario file (JSON, paths relative to the scenario file):
//   { "start": {"lat":50,"lon":-5}, "end": {"lat":..,"lon":..},
//     "departure_ms": 1767225600000,
//     "polar": "polars/flat-6kn.pol",   (or "boat": "polars/two-sail.xml")
//     "wind": "wind.wgrid",
//     "current": "optional.wgrid",
//     "settings": { keys below; every key optional },
//     "max_steps": 400 }
// Settings keys (defaults are the plugin's own): delta_time_s 3600,
// integrator "newton"|"runge_kutta", max_diverted_course_deg 90,
// max_course_angle_deg 180, max_search_angle_deg 120, max_true_wind_kn 50,
// max_apparent_wind_kn 50, max_swell_m 20, max_latitude_deg 90,
// tacking_time_s, jibing_time_s, sail_plan_change_time_s, wind_vs_current,
// upwind_efficiency, downwind_efficiency, night_efficiency, currents,
// optimize_tacking, inverted_regions, use_motor, motor_speed_threshold_kn 2,
// motor_speed_kn 5, from_deg 0, to_deg 180, by_deg 5.
// "boat" is a boat file with BOTH contour attributes on every polar (nothing
// is generated or rewritten); the file names in it are relative to its folder.
// Exit status: 0 done, 1 a bad scenario or weather file (nothing written), 2 usage.

#include <wx/wx.h>
#include <wx/datetime.h>
#include <wx/init.h>
#include <wx/filename.h>

#include <json/json.h>

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <algorithm>
#include <cstring>
#include <fstream>
#include <map>
#include <sstream>
#include <string>
#include <vector>

#include "Boat.h"
#include "ConstraintChecker.h"
#include "IsoRoute.h"
#include "Position.h"
#include "RouteMap.h"
#include "Utilities.h"
#include "WeatherDataProvider.h"
#include "georef.h"
#include "weather_routing_pi.h"

// Boat::OpenXML falls back to the plugin's data folder for a polar it cannot
// find; golden boats use paths that exist, so this is never reached.
wxString weather_routing_pi::StandardPath() { return wxString(); }

// ---------------------------------------------------------------- wgrid ----

struct WGrid {
  uint32_t quantity = 0, components = 0, columns = 0, rows = 0, steps = 0;
  double south = 0, west = 0, north = 0, east = 0;
  std::vector<int64_t> times_ms;
  std::vector<float> values;  // [step][component][row][col]

  size_t index(size_t step, size_t comp, size_t row, size_t col) const {
    return ((step * components + comp) * rows + row) * columns + col;
  }
};

static bool read_wgrid(const std::string& path, WGrid& g, std::string& err) {
  std::ifstream f(path, std::ios::binary);
  if (!f) {
    err = path + ": cannot open";
    return false;
  }
  std::vector<char> buf((std::istreambuf_iterator<char>(f)),
                        std::istreambuf_iterator<char>());
  size_t pos = 0;
  auto need = [&](size_t n) {
    if (pos + n > buf.size()) {
      err = path + ": file too short";
      return false;
    }
    return true;
  };
  auto rd = [&](void* p, size_t n) {
    std::memcpy(p, buf.data() + pos, n);
    pos += n;
  };
  // This runner assumes a little-endian host (x86-64, arm64), like the format.
  if (!need(4 + 4 * 3 + 4 * 8 + 3 * 4)) return false;
  if (std::memcmp(buf.data(), "WGRD", 4) != 0) {
    err = path + ": bad magic";
    return false;
  }
  pos = 4;
  uint32_t version;
  rd(&version, 4);
  if (version != 1) {
    err = path + ": unsupported version";
    return false;
  }
  rd(&g.quantity, 4);
  rd(&g.components, 4);
  rd(&g.south, 8);
  rd(&g.west, 8);
  rd(&g.north, 8);
  rd(&g.east, 8);
  rd(&g.columns, 4);
  rd(&g.rows, 4);
  rd(&g.steps, 4);
  // The same checks as the Rust reader (crates/isochrone/src/wgrid.rs), so a
  // scenario that runs here also parses there.
  if (g.quantity < 1 || g.quantity > 4) {
    err = path + ": unknown quantity";
    return false;
  }
  if (g.components != (g.quantity <= 2 ? 2u : 1u)) {
    err = path + ": components do not fit quantity";
    return false;
  }
  {
    auto lat_ok = [](double v) { return std::isfinite(v) && v >= -90 && v <= 90; };
    auto lon_ok = [](double v) { return std::isfinite(v) && v >= -180 && v <= 180; };
    if (!lat_ok(g.south) || !lat_ok(g.north) || !lon_ok(g.west) ||
        !lon_ok(g.east) || !(g.south < g.north) || !(g.west < g.east)) {
      err = path + ": bad bounds";
      return false;
    }
  }
  if (g.columns < 2 || g.rows < 2 || g.steps < 1 || g.components < 1 ||
      g.components > 2 || g.columns > 10000 || g.rows > 10000 ||
      g.steps > 2000) {
    err = path + ": bad grid size";
    return false;
  }
  uint64_t n = (uint64_t)g.columns * g.rows * g.steps * g.components;
  if (n > 50000000ULL) {
    err = path + ": too big";
    return false;
  }
  if (!need((size_t)g.steps * 8 + n * 4)) return false;
  if (pos + (size_t)g.steps * 8 + n * 4 != buf.size()) {
    err = path + ": file length does not match";
    return false;
  }
  g.times_ms.resize(g.steps);
  rd(g.times_ms.data(), (size_t)g.steps * 8);
  for (uint32_t i = 1; i < g.steps; i++)
    if (g.times_ms[i] <= g.times_ms[i - 1]) {
      err = path + ": step times not increasing";
      return false;
    }
  g.values.resize(n);
  rd(g.values.data(), (size_t)n * 4);
  for (float v : g.values)
    if (std::isinf(v)) {
      err = path + ": infinite value (use NaN for no data)";
      return false;
    }
  return true;
}

// ----------------------------------------------- in-memory GRIB records ----

// GribRecord keeps its fields protected; this subclass fills them in.
class GridRecord : public GribRecord {
public:
  // comp: 0 = u, 1 = v. Returns false if t_ms is outside the grid's times.
  bool Fill(const WGrid& g, int comp, int64_t t_ms, time_t ref_s) {
    size_t i0 = 0, i1 = 0;
    double w = 0;
    if (t_ms < g.times_ms.front() || t_ms > g.times_ms.back()) return false;
    for (size_t i = 0; i < g.steps; i++) {
      if (g.times_ms[i] == t_ms) {
        i0 = i1 = i;
        break;
      }
      if (i + 1 < g.steps && g.times_ms[i] < t_ms && t_ms < g.times_ms[i + 1]) {
        i0 = i;
        i1 = i + 1;
        w = (double)(t_ms - g.times_ms[i0]) /
            (double)(g.times_ms[i1] - g.times_ms[i0]);
        break;
      }
    }
    Ni = g.columns;
    Nj = g.rows;
    La1 = g.south;
    Lo1 = g.west;
    La2 = g.north;
    Lo2 = g.east;
    Di = (g.east - g.west) / (g.columns - 1);
    Dj = (g.north - g.south) / (g.rows - 1);
    latMin = La1;
    latMax = La2;
    lonMin = Lo1;
    lonMax = Lo2;
    hasBMS = false;
    isUeastVnorth = true;
    isScanIpositive = true;
    isScanJpositive = true;
    isAdjacentI = true;
    hasDiDj = true;
    ok = true;
    knownData = true;
    refDate = curDate = ref_s;
    dataType = comp == 0 ? GRB_WIND_VX : GRB_WIND_VY;
    delete[] data;
    data = new double[(size_t)Ni * Nj];
    for (size_t r = 0; r < g.rows; r++)
      for (size_t c = 0; c < g.columns; c++) {
        double a = g.values[g.index(i0, comp, r, c)];
        double b = g.values[g.index(i1, comp, r, c)];
        double v = (i0 == i1) ? a : a * (1.0 - w) + b * w;
        data[r * Ni + c] = std::isnan(v) ? (double)GRIB_NOTDEF : v;
      }
    return true;
  }
};

// Weather for one instant; nullptr when the time is outside the wind grid.
static WR_GribRecordSet* make_set(const WGrid& wind, const WGrid* cur,
                                  int64_t t_ms) {
  time_t ref_s = (time_t)(t_ms / 1000);
  GridRecord* u = new GridRecord();
  GridRecord* v = new GridRecord();
  if (!u->Fill(wind, 0, t_ms, ref_s) || !v->Fill(wind, 1, t_ms, ref_s)) {
    delete u;
    delete v;
    return nullptr;
  }
  WR_GribRecordSet* set = new WR_GribRecordSet((unsigned)(ref_s & 0x7fffffff));
  set->m_Reference_Time = ref_s;
  set->SetUnRefGribRecord(Idx_WIND_VX, u);
  set->SetUnRefGribRecord(Idx_WIND_VY, v);
  if (cur) {
    GridRecord* cu = new GridRecord();
    GridRecord* cv = new GridRecord();
    if (cu->Fill(*cur, 0, t_ms, ref_s) && cv->Fill(*cur, 1, t_ms, ref_s)) {
      set->SetUnRefGribRecord(Idx_SEACURRENT_VX, cu);
      set->SetUnRefGribRecord(Idx_SEACURRENT_VY, cv);
    } else {
      delete cu;
      delete cv;
    }
  }
  return set;
}

// ------------------------------------------------------------ the router ----

// The plugin's RouteMapOverlay supplies locking and a thread; the runner is
// single-threaded, so the hooks do nothing.
class RunnerMap : public RouteMap {
public:
  void Lock() override {}
  void Unlock() override {}
  bool TestAbort() override { return false; }

  const IsoChronList& Origin() const { return origin; }
  Position* Closest(double lat, double lon) { return ClosestPosition(lat, lon); }
};

static std::string join_path(const std::string& dir, const std::string& p) {
  if (!p.empty() && p[0] == '/') return p;
  return dir.empty() ? p : dir + "/" + p;
}

static double jd(const Json::Value& v, const char* k, double def) {
  return v.isMember(k) ? v[k].asDouble() : def;
}
static bool jb(const Json::Value& v, const char* k, bool def) {
  return v.isMember(k) ? v[k].asBool() : def;
}

static int64_t to_ms(const wxDateTime& t) {
  return (int64_t)t.GetValue().GetValue();
}

static void put_ring(FILE* o, Position* first) {
  fputs("[", o);
  Position* p = first;
  bool firstpt = true;
  do {
    fprintf(o, "%s[%.17g,%.17g]", firstpt ? "" : ",", p->lat, p->lon);
    firstpt = false;
    p = p->next;
  } while (p && p != first);
  fputs("]", o);
}

int main(int argc, char** argv) {
  if (argc != 3) {
    fprintf(stderr, "usage: %s scenario.json out.json\n", argv[0]);
    return 2;
  }
  setenv("TZ", "UTC", 1);  // wxDateTime formats in local time; keep it UTC
  wxInitializer wxinit;
  if (!wxinit.IsOk()) {
    fprintf(stderr, "wxBase init failed\n");
    return 1;
  }

  std::string scen_path = argv[1];
  std::string dir = scen_path.find('/') == std::string::npos
                        ? std::string()
                        : scen_path.substr(0, scen_path.rfind('/'));
  std::ifstream sf(scen_path);
  if (!sf) {
    fprintf(stderr, "%s: cannot open\n", scen_path.c_str());
    return 1;
  }
  Json::Value sc;
  Json::Reader reader;
  if (!reader.parse(sf, sc)) {
    fprintf(stderr, "%s: %s\n", scen_path.c_str(),
            reader.getFormatedErrorMessages().c_str());
    return 1;
  }

  WGrid wind, cur;
  std::string err;
  if (!read_wgrid(join_path(dir, sc["wind"].asString()), wind, err)) {
    fprintf(stderr, "%s\n", err.c_str());
    return 1;
  }
  bool have_cur = sc.isMember("current");
  if (have_cur &&
      !read_wgrid(join_path(dir, sc["current"].asString()), cur, err)) {
    fprintf(stderr, "%s\n", err.c_str());
    return 1;
  }

  const Json::Value& st = sc["settings"];
  RouteMapConfiguration cfg;
  // The plugin's own defaults (WeatherRouting::DefaultConfiguration), with
  // land, boundaries and climatology switched off.
  cfg.Start = "Start";
  cfg.End = "End";
  cfg.StartType = RouteMapConfiguration::START_FROM_POSITION;
  cfg.StartLat = sc["start"]["lat"].asDouble();
  cfg.StartLon = sc["start"]["lon"].asDouble();
  cfg.EndLat = sc["end"]["lat"].asDouble();
  cfg.EndLon = sc["end"]["lon"].asDouble();
  RouteMap::Positions.push_back(
      RouteMapPosition("Start", cfg.StartLat, cfg.StartLon));
  RouteMap::Positions.push_back(RouteMapPosition("End", cfg.EndLat, cfg.EndLon));

  int64_t dep_ms = (int64_t)sc["departure_ms"].asDouble();
  cfg.StartTime = wxDateTime((time_t)(dep_ms / 1000));
  cfg.StartTime += wxTimeSpan::Milliseconds(dep_ms % 1000);
  cfg.UseCurrentTime = false;
  cfg.DeltaTime = jd(st, "delta_time_s", 3600);
  cfg.UsedDeltaTime = cfg.DeltaTime;
  std::string integ =
      st.isMember("integrator") ? st["integrator"].asString() : "newton";
  cfg.Integrator = integ == "runge_kutta" ? RouteMapConfiguration::RUNGE_KUTTA
                                          : RouteMapConfiguration::NEWTON;
  cfg.MaxDivertedCourse = jd(st, "max_diverted_course_deg", 90);
  cfg.MaxCourseAngle = jd(st, "max_course_angle_deg", 180);
  cfg.MaxSearchAngle = jd(st, "max_search_angle_deg", 120);
  cfg.MaxTrueWindKnots = jd(st, "max_true_wind_kn", 50);
  cfg.MaxApparentWindKnots = jd(st, "max_apparent_wind_kn", 50);
  cfg.MaxSwellMeters = jd(st, "max_swell_m", 20);
  cfg.MaxLatitude = jd(st, "max_latitude_deg", 90);
  cfg.TackingTime = jd(st, "tacking_time_s", 0);
  cfg.JibingTime = jd(st, "jibing_time_s", 0);
  cfg.SailPlanChangeTime = jd(st, "sail_plan_change_time_s", 0);
  cfg.WindVSCurrent = jd(st, "wind_vs_current", 0);
  cfg.AvoidCycloneTracks = false;
  cfg.CycloneMonths = 1;
  cfg.CycloneDays = 0;
  cfg.UseGrib = true;
  cfg.ClimatologyType = RouteMapConfiguration::DISABLED;
  cfg.AllowDataDeficient = false;
  cfg.WindStrength = 1;
  cfg.UpwindEfficiency = jd(st, "upwind_efficiency", 1);
  cfg.DownwindEfficiency = jd(st, "downwind_efficiency", 1);
  cfg.NightCumulativeEfficiency = jd(st, "night_efficiency", 1);
  cfg.DetectLand = false;  // reference runs have land off
  cfg.SafetyMarginLand = 0;
  cfg.DetectBoundary = false;
  cfg.Currents = have_cur && jb(st, "currents", true);
  cfg.OptimizeTacking = jb(st, "optimize_tacking", false);
  cfg.InvertedRegions = jb(st, "inverted_regions", false);
  cfg.Anchoring = false;
  cfg.FromDegree = jd(st, "from_deg", 0);
  cfg.ToDegree = jd(st, "to_deg", 180);
  cfg.ByDegrees = jd(st, "by_deg", 5);
  cfg.UseMotor = jb(st, "use_motor", false);
  cfg.MotorSpeedThreshold = jd(st, "motor_speed_threshold_kn", 2);
  cfg.MotorSpeed = jd(st, "motor_speed_kn", 5);
  cfg.positive_longitudes = false;
  cfg.StartEndBearing = 0;
  cfg.time = cfg.StartTime;
  cfg.grib_is_data_deficient = false;
  cfg.polar_status = POLAR_SPEED_SUCCESS;
  cfg.land_crossing = false;
  cfg.boundary_crossing = false;

  // Boat: either a boat file ("boat": a two-polar boat with BOTH contour
  // attributes on every polar, so nothing is generated or rewritten; its
  // file names are relative to the boat file's folder), or one polar,
  // loaded as Boat::OpenXML does, then the crossover chart.
  if (sc.isMember("boat")) {
    std::string bpath = join_path(dir, sc["boat"].asString());
    std::string bdir = bpath.find('/') == std::string::npos
                           ? std::string(".")
                           : bpath.substr(0, bpath.rfind('/'));
    std::string bfile = bpath.substr(bpath.rfind('/') + 1);
    wxString cwd = wxGetCwd();
    wxSetWorkingDirectory(wxString::FromUTF8(bdir.c_str()));
    wxString msg = cfg.boat.OpenXML(wxString::FromUTF8(bfile.c_str()), false);
    wxSetWorkingDirectory(cwd);
    if (!msg.IsEmpty()) {
      fprintf(stderr, "boat: %s\n", (const char*)msg.mb_str());
      return 1;
    }
  } else {
    Polar polar;
    wxString msg;
    wxString pfile =
        wxString::FromUTF8(join_path(dir, sc["polar"].asString()).c_str());
    if (!polar.Open(pfile, msg)) {
      fprintf(stderr, "polar: %s\n", (const char*)msg.mb_str());
      return 1;
    }
    polar.m_crossoverpercentage = 0;
    cfg.boat.Polars.push_back(polar);
    cfg.boat.GenerateCrossOverChart();
  }

  RunnerMap map;
  map.SetConfiguration(cfg);
  if (!map.Valid()) {
    fprintf(stderr, "configuration invalid (start/end not found)\n");
    return 1;
  }
  map.Reset();

  int max_steps = sc.isMember("max_steps") ? sc["max_steps"].asInt() : 400;
  int steps = 0;
  while (!map.Finished() && steps < max_steps) {
    if (map.NeedsGrib()) {
      int64_t t = to_ms(map.NewTime());
      WR_GribRecordSet* set = make_set(wind, have_cur ? &cur : nullptr, t);
      if (set) {
        map.SetNewGrib(set);  // copies what it needs
        delete set;
      }
      map.RequestedGrib();
    }
    if (!map.Propagate() && !map.Finished() && !map.NeedsGrib())
      break;  // stuck
    steps++;
  }
  bool reached = map.ReachedDestination();
  const IsoChronList& origin = map.Origin();

  // Destination, as RouteMapOverlay::UpdateDestination does it: from the
  // second-last isochrone, find the fastest way to the end point.
  RouteMapConfiguration rc = map.GetConfiguration();
  Position* dest = nullptr;
  double end_mindt = NAN;
  bool end_tacked = false, end_jibed = false, end_spc = false;
  int64_t end_ms = -1;
  size_t dest_parent_iso = 0;
  if (reached && origin.size() >= 2) {
    auto iit = origin.end();
    --iit;
    --iit;
    IsoChron* iso = *iit;
    dest_parent_iso = origin.size() - 2;
    double mindt = INFINITY, minH = 0;
    Position* endp = nullptr;
    bool tacked = false, jibed = false, spc = false;
    DataMask mask = DataMask::NONE;
    // (what UpdateDestination hands to `new Position(...)`)
    for (auto it = iso->routes.begin(); it != iso->routes.end(); ++it) {
      rc.grib = iso->m_Grib;
      rc.grib_is_data_deficient = iso->m_Grib_is_data_deficient;
      rc.time = iso->time;
      rc.UsedDeltaTime = iso->delta;
      (*it)->PropagateToEnd(rc, mindt, endp, minH, tacked, jibed, spc, mask);
    }
    // Truncated, as the plugin does: wxTimeSpan::Milliseconds(1000 * mindt)
    // and wxTimeSpan(0, 0, delta) both take a wxLongLong made from a double.
    if (!std::isinf(mindt) && endp) {
      dest = endp;  // the parent of the arrival; the arrival itself is the end
      end_tacked = tacked;
      end_jibed = jibed;
      end_spc = spc;
      end_mindt = mindt;
      end_ms = to_ms(iso->time) + (int64_t)(mindt * 1000.0);
    } else {
      end_ms = to_ms(iso->time) + 1000 * (int64_t)iso->delta;
    }
  }

  // ---- write JSON ----
  FILE* o = fopen(argv[2], "w");
  if (!o) {
    fprintf(stderr, "%s: cannot write\n", argv[2]);
    return 1;
  }
  fprintf(o, "{\n \"tool\": \"weather_routing_pi v1.15.45.7 (classic)\",\n");
  fprintf(o, " \"reached_destination\": %s,\n", reached ? "true" : "false");
  fprintf(o, " \"isochrone_count\": %zu,\n", origin.size());
  fprintf(o, " \"arrival_ms\": %lld,\n", (long long)end_ms);
  fprintf(o, " \"departure_ms\": %lld,\n", (long long)dep_ms);
  fprintf(o, " \"weather_status\": %d,\n", (int)map.GetWeatherForecastStatus());
  fprintf(o, " \"weather_error\": \"%s\",\n",
          (const char*)map.GetWeatherForecastError().mb_str());

  int isos = 0, routes = 0, invroutes = 0, skip = 0, positions = 0;
  map.GetStatistics(isos, routes, invroutes, skip, positions);
  fprintf(o,
          " \"statistics\": {\"isochrones\": %d, \"routes\": %d, "
          "\"inverted_routes\": %d, \"skip_positions\": %d, "
          "\"positions\": %d},\n",
          isos, routes, invroutes, skip, positions);

  // Rejections: classic keeps the last propagation error on each position.
  std::map<int, long> rej;
  for (IsoChron* iso : origin)
    for (IsoRoute* r : iso->routes) {
      Position* p = r->skippoints->point;
      do {
        rej[(int)p->propagation_error]++;
        p = p->next;
      } while (p != r->skippoints->point);
    }
  fputs(" \"propagation_error_counts\": {", o);
  bool first = true;
  for (auto& kv : rej) {
    fprintf(o, "%s\"%d\": %ld", first ? "" : ", ", kv.first, kv.second);
    first = false;
  }
  fputs("},\n", o);

  fputs(" \"isochrones\": [\n", o);
  size_t k = 0;
  for (IsoChron* iso : origin) {
    fprintf(o, "  {\"time_ms\": %lld, \"delta_s\": %.17g, \"rings\": [",
            (long long)to_ms(iso->time), iso->delta);
    bool fr = true;
    for (IsoRoute* r : iso->routes) {
      if (!fr) fputs(",", o);
      fr = false;
      fputs("{\"inverted\": false, \"points\": ", o);
      put_ring(o, r->skippoints->point);
      fputs("}", o);
      for (IsoRoute* c : r->children) {
        fputs(",{\"inverted\": true, \"points\": ", o);
        put_ring(o, c->skippoints->point);
        fputs("}", o);
      }
    }
    fprintf(o, "]}%s\n", ++k < origin.size() ? "," : "");
  }
  fputs(" ],\n", o);

  // Best route: along parents, as RouteMapOverlay::GetPlotData walks it. A
  // position's isochrone is its depth (parents from the start); a copy of a
  // point in a later isochrone has the depth of the original, so the time of
  // a route point is the time of the isochrone of its depth. Each point but
  // the last carries what RoutePoint::GetPlotData says about the leg to the
  // next one, in the weather of its own isochrone.
  std::vector<const IsoChron*> isov(origin.begin(), origin.end());
  std::vector<Position*> chain;  // newest first
  if (dest) {
    for (Position* p = dest; p; p = p->parent) chain.push_back(p);
  } else if (!origin.empty()) {
    Position* best = map.Closest(rc.EndLat, rc.EndLon);
    for (Position* p = best; p; p = p->parent) chain.push_back(p);
  }
  std::reverse(chain.begin(), chain.end());  // the start first
  auto num = [&](double v) -> std::string {
    if (!std::isfinite(v)) return "null";
    char b[64];
    snprintf(b, sizeof b, "%.17g", v);
    return b;
  };
  Position endpos(rc.EndLat, rc.EndLon);
  fputs(" \"route\": [", o);
  bool fr = true;
  for (size_t i = 0; i < chain.size(); i++) {
    Position* p = chain[i];
    size_t depth = i;  // parents from the start
    const IsoChron* iso = depth < isov.size() ? isov[depth] : nullptr;
    int64_t t = iso ? to_ms(iso->time) : -1;
    std::string leg = "null";
    RoutePoint* next = nullptr;
    double dt = NAN;
    if (i + 1 < chain.size()) {
      next = chain[i + 1];
      dt = iso ? iso->delta : NAN;
    } else if (dest) {
      next = &endpos;  // the last chain point is `dest`, its leg goes to the end
      dt = end_mindt;
    }
    if (next && iso) {
      RouteMapConfiguration c2 = rc;
      c2.grib = iso->m_Grib;
      c2.grib_is_data_deficient = iso->m_Grib_is_data_deficient;
      c2.time = iso->time;
      c2.UsedDeltaTime = iso->delta;
      PlotData data;
      if (p->GetPlotData(next, dt, c2, data)) {
        double twa = heading_resolve(data.ctw - data.twdOverWater);
        leg = "{\"cog\": " + num(data.cog) + ", \"sog\": " + num(data.sog) +
              ", \"ctw\": " + num(data.ctw) + ", \"stw\": " + num(data.stw) +
              ", \"tws\": " + num(data.twsOverWater) + ", \"twd\": " +
              num(data.twdOverWater) + ", \"twa\": " + num(twa) +
              ", \"current_kn\": " + num(data.currentSpeed) +
              ", \"current_dir\": " + num(data.currentDir) + ", \"dt_s\": " +
              num(dt) + "}";
      }
    }
    fprintf(o,
            "%s\n  {\"time_ms\": %lld, \"lat\": %.17g, \"lon\": %.17g, "
            "\"depth\": %zu, \"tacks\": %d, \"jibes\": %d, \"spc\": %d, "
            "\"leg\": %s}",
            fr ? "" : ",", (long long)t, p->lat, p->lon, i, p->tacks, p->jibes,
            p->sail_plan_changes, leg.c_str());
    fr = false;
  }
  // `dest` is the parent of the arrival: the arrival is the end point itself
  if (dest)
    fprintf(o,
            "%s\n  {\"time_ms\": %lld, \"lat\": %.17g, \"lon\": %.17g, "
            "\"depth\": %zu, \"tacks\": %d, \"jibes\": %d, \"spc\": %d, "
            "\"leg\": null}",
            fr ? "" : ",", (long long)end_ms, rc.EndLat, rc.EndLon,
            chain.size(), dest->tacks + (int)end_tacked,
            dest->jibes + (int)end_jibed, dest->sail_plan_changes + (int)end_spc);
  fputs("\n ]\n}\n", o);
  fclose(o);

  fprintf(stderr, "reached=%d isochrones=%zu arrival_ms=%lld\n", (int)reached,
          origin.size(), (long long)end_ms);
  return 0;
}
