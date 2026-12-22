// SPDX-License-Identifier: GPL-3.0-or-later
//
// Reference harness for Task A5: calls the CLASSIC Position::Propagate
// (weather_routing_pi v1.15.45.7) on a few fixed cases and prints the
// children. The Rust tests (crates/isochrone/tests/a5_golden_data.rs, made
// by reference/make-a5-golden.py from this output) compare against it.
//
//   propagate-harness testdata-dir       # testdata/ of this repo
//
// Weather comes from testdata/a5/*.wgrid exactly as in runner.cpp (a
// GribRecord pair per time, classic spatial interpolation unchanged).
// Output, per case:
//   CASE name error=<PropagationError> n=<children> steps=<DegreeSteps>
//        bearing=<StartEndBearing>
//   P lat lon polar tacks jibes mask parent_heading parent_bearing propagated

#include <wx/wx.h>
#include <wx/datetime.h>
#include <wx/init.h>
#include <wx/filename.h>

#include <json/json.h>

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <functional>
#include <map>
#include <sstream>
#include <string>
#include <vector>

#include "Boat.h"
#include "ConstraintChecker.h"
#include "IsoRoute.h"
#include "Position.h"
#include "RouteMap.h"
#include "WeatherDataProvider.h"
#include "georef.h"
#include "weather_routing_pi.h"

// Boat::OpenXML falls back to the plugin's data folder for a polar it cannot
// find; the harness boats use paths that exist, so this is never reached.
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
  if (g.columns < 2 || g.rows < 2 || g.steps < 1 || g.components < 1 ||
      g.components > 2 || g.columns > 10000 || g.rows > 10000 ||
      g.steps > 2000) {
    err = path + ": bad grid size";
    return false;
  }
  uint64_t n = (uint64_t)g.columns * g.rows * g.steps * g.components;
  if (n > 200000000ULL) {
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


// ------------------------------------------------------------ the cases ----

static const int64_t T0 = 1798761600000LL;  // 2027-01-01T00:00:00Z

struct Spec {
  std::string name;
  std::string wind = "wind-uniform.wgrid";
  std::string current;                // "" = none
  std::string polar = "cruiser-35ft.pol";
  double lat = 50, lon = -5;       // the point stepped from
  // the route: start and end (the point is usually the start)
  double slat = 50, slon = -5, elat = 50, elon = -3;
  std::string boat_xml;               // "" = one polar from `polar`
  int64_t t_ms = T0;
  double dt = 3600;
  // parent (for the search-angle rule and the tack penalties)
  bool has_parent = false;
  double parent_lat = 50, parent_lon = -5.1;
  double parent_heading = NAN, parent_bearing = NAN;
  int polar_idx = -1;
  bool classic_limits = false;        // keep 90 / 120 for diverted / search
  std::function<void(RouteMapConfiguration&)> tweak;
};

static std::string g_dir;

static void run_case(const Spec& s) {
  WGrid wind, cur;
  std::string err;
  if (!read_wgrid(g_dir + "/a5/" + s.wind, wind, err)) {
    fprintf(stderr, "%s\n", err.c_str());
    exit(1);
  }
  bool have_cur = !s.current.empty();
  if (have_cur && !read_wgrid(g_dir + "/a5/" + s.current, cur, err)) {
    fprintf(stderr, "%s\n", err.c_str());
    exit(1);
  }
  RouteMapConfiguration cfg;
  cfg.Start = "Start";
  cfg.End = "End";
  cfg.StartType = RouteMapConfiguration::START_FROM_POSITION;
  cfg.StartLat = s.slat;
  cfg.StartLon = s.slon;
  cfg.EndLat = s.elat;
  cfg.EndLon = s.elon;
  RouteMap::Positions.clear();
  RouteMap::Positions.push_back(RouteMapPosition("Start", cfg.StartLat, cfg.StartLon));
  RouteMap::Positions.push_back(RouteMapPosition("End", cfg.EndLat, cfg.EndLon));
  cfg.StartTime = wxDateTime((time_t)(s.t_ms / 1000));
  cfg.UseCurrentTime = false;
  cfg.DeltaTime = s.dt;
  cfg.UsedDeltaTime = s.dt;
  cfg.Integrator = RouteMapConfiguration::NEWTON;
  // The cases switch the course limits off (180) unless they test them, so
  // each shows one rule. classic_limits keeps the plugin's 90 and 120.
  cfg.MaxDivertedCourse = s.classic_limits ? 90 : 180;
  cfg.MaxCourseAngle = 180;
  cfg.MaxSearchAngle = s.classic_limits ? 120 : 180;
  cfg.MaxTrueWindKnots = 50;
  cfg.MaxApparentWindKnots = 50;
  cfg.MaxSwellMeters = 20;
  cfg.MaxLatitude = 90;
  cfg.TackingTime = 0;
  cfg.JibingTime = 0;
  cfg.SailPlanChangeTime = 0;
  cfg.WindVSCurrent = 0;
  cfg.AvoidCycloneTracks = false;
  cfg.CycloneMonths = 1;
  cfg.CycloneDays = 0;
  cfg.UseGrib = true;
  cfg.ClimatologyType = RouteMapConfiguration::DISABLED;
  cfg.AllowDataDeficient = false;
  cfg.WindStrength = 1;
  cfg.UpwindEfficiency = 1;
  cfg.DownwindEfficiency = 1;
  cfg.NightCumulativeEfficiency = 1;
  cfg.DetectLand = false;
  cfg.SafetyMarginLand = 0;
  cfg.DetectBoundary = false;
  cfg.Currents = have_cur;
  cfg.OptimizeTacking = false;
  cfg.InvertedRegions = false;
  cfg.Anchoring = false;
  cfg.FromDegree = 0;
  cfg.ToDegree = 180;
  cfg.ByDegrees = 5;
  cfg.UseMotor = false;
  cfg.MotorSpeedThreshold = 2;
  cfg.MotorSpeed = 5;
  cfg.positive_longitudes = false;
  cfg.time = cfg.StartTime;
  cfg.grib_is_data_deficient = false;
  cfg.land_crossing = false;
  cfg.boundary_crossing = false;
  if (!s.boat_xml.empty()) {
    // A boat file with both contour attributes on every polar: nothing is
    // generated or rewritten. Its file names are relative to polars/.
    wxString cwd = wxGetCwd();
    wxSetWorkingDirectory(wxString::FromUTF8((g_dir + "/polars").c_str()));
    wxString msg = cfg.boat.OpenXML(wxString::FromUTF8(s.boat_xml.c_str()), false);
    wxSetWorkingDirectory(cwd);
    if (!msg.IsEmpty()) {
      fprintf(stderr, "boat: %s\n", (const char*)msg.mb_str());
      exit(1);
    }
  } else {
    Polar polar;
    wxString msg;
    wxString pfile = wxString::FromUTF8((g_dir + "/polars/" + s.polar).c_str());
    if (!polar.Open(pfile, msg)) {
      fprintf(stderr, "polar: %s\n", (const char*)msg.mb_str());
      exit(1);
    }
    polar.m_crossoverpercentage = 0;
    cfg.boat.Polars.push_back(polar);
    cfg.boat.GenerateCrossOverChart();
  }
  if (s.tweak) s.tweak(cfg);
  if (!cfg.Update()) {
    fprintf(stderr, "%s: configuration invalid\n", s.name.c_str());
    exit(1);
  }
  WR_GribRecordSet* set = make_set(wind, have_cur ? &cur : nullptr, s.t_ms);
  if (!set) {
    fprintf(stderr, "%s: no weather at that time\n", s.name.c_str());
    exit(1);
  }
  cfg.grib = set;

  Position* parent = nullptr;
  if (s.has_parent)
    parent = new Position(s.parent_lat, s.parent_lon);
  Position* p = new Position(s.lat, s.lon, parent, s.parent_heading,
                             s.parent_bearing, s.polar_idx);
  IsoRouteList routes;
  bool ok = p->Propagate(routes, cfg);
  printf("CASE %s error=%d n=%d steps=%d bearing=%.17g\n", s.name.c_str(),
         (int)p->propagation_error, 0, (int)cfg.DegreeSteps.size(),
         cfg.StartEndBearing);
  int n = 0;
  if (ok && !routes.empty()) {
    Position* first = routes.front()->skippoints->point;
    Position* q = first;
    do {
      printf("P %.17g %.17g %d %d %d %u %.17g %.17g %d\n", q->lat, q->lon,
             q->polar, q->tacks, q->jibes, (unsigned)q->data_mask,
             q->parent_heading, q->parent_bearing, (int)q->propagated);
      n++;
      q = q->next;
    } while (q != first);
  }
  printf("N %d\n", n);
}

int main(int argc, char** argv) {
  if (argc != 2) {
    fprintf(stderr, "usage: %s testdata-dir\n", argv[0]);
    return 2;
  }
  g_dir = argv[1];
  setenv("TZ", "UTC", 1);
  tzset();
  wxInitializer wxinit;
  if (!wxinit.IsOk()) return 1;
  // The night rule reads the UTC hour through the machine's zone: refuse
  // to run if TZ=UTC did not take effect.
  if (wxDateTime(12, 0).GetHour(wxDateTime::UTC) != 12) {
    fprintf(stderr, "TZ=UTC did not take effect\n");
    abort();
  }

  std::vector<Spec> cases;
  auto add = [&](Spec s) { cases.push_back(s); };
  Spec s;

  s = Spec(); s.name = "fan_flat_w270"; s.wind = "wind-w270.wgrid"; s.polar = "flat-6kn.pol";
  s.tweak = [](RouteMapConfiguration& c) { c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "fan_cruiser_by5";
  add(s);
  s = Spec(); s.name = "classic_defaults"; s.classic_limits = true; s.has_parent = true;
  s.parent_heading = 60; s.parent_bearing = 100; s.polar_idx = 0;
  add(s);
  s = Spec(); s.name = "newton_veering"; s.wind = "wind-veering.wgrid";
  add(s);
  s = Spec(); s.name = "rk_veering"; s.wind = "wind-veering.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.Integrator = RouteMapConfiguration::RUNGE_KUTTA; };
  add(s);
  s = Spec(); s.name = "rk_uniform";
  s.tweak = [](RouteMapConfiguration& c) { c.Integrator = RouteMapConfiguration::RUNGE_KUTTA; };
  add(s);
  s = Spec(); s.name = "newton_uniform";
  add(s);
  s = Spec(); s.name = "current_newton"; s.current = "current.wgrid";
  add(s);
  s = Spec(); s.name = "current_rk"; s.current = "current.wgrid"; s.wind = "wind-veering.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.Integrator = RouteMapConfiguration::RUNGE_KUTTA; };
  add(s);
  s = Spec(); s.name = "tack_penalty"; s.has_parent = true; s.parent_heading = -50;
  s.parent_bearing = 60; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) { c.TackingTime = 60; c.JibingTime = 90; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "tack_none"; s.has_parent = true; s.parent_heading = -50;
  s.parent_bearing = 60; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) { c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "motor";
  s.tweak = [](RouteMapConfiguration& c) { c.UseMotor = true; c.MotorSpeedThreshold = 6; c.MotorSpeed = 5; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "efficiency_day"; s.t_ms = T0 + 12 * 3600000LL;
  s.tweak = [](RouteMapConfiguration& c) { c.UpwindEfficiency = 0.9; c.DownwindEfficiency = 0.8; c.NightCumulativeEfficiency = 0.7; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "efficiency_night";
  s.tweak = [](RouteMapConfiguration& c) { c.UpwindEfficiency = 0.9; c.DownwindEfficiency = 0.8; c.NightCumulativeEfficiency = 0.7; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "optimize_tacking";
  s.tweak = [](RouteMapConfiguration& c) { c.OptimizeTacking = true; c.ByDegrees = 15; };
  add(s);
  // constraints
  s = Spec(); s.name = "c_max_true_wind";
  s.tweak = [](RouteMapConfiguration& c) { c.MaxTrueWindKnots = 5; };
  add(s);
  s = Spec(); s.name = "c_max_latitude";
  s.tweak = [](RouteMapConfiguration& c) { c.MaxLatitude = 40; };
  add(s);
  s = Spec(); s.name = "c_wind_vs_current"; s.current = "current.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.WindVSCurrent = -50; };
  add(s);
  s = Spec(); s.name = "c_max_course_angle"; s.wind = "wind-w270.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.MaxCourseAngle = 40; c.EndLon = -3; c.EndLat = 50; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "c_max_diverted_course"; s.wind = "wind-w270.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.MaxDivertedCourse = 30; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "c_max_apparent_wind";
  s.tweak = [](RouteMapConfiguration& c) { c.MaxApparentWindKnots = 16; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "c_search_angle"; s.has_parent = true; s.parent_heading = 60;
  s.parent_bearing = 90; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) { c.MaxSearchAngle = 60; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "c_search_angle_wrap"; s.has_parent = true; s.parent_heading = 60;
  s.parent_bearing = 350; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) { c.MaxSearchAngle = 60; c.ByDegrees = 15; };
  add(s);
  // three polars not needed; polar choice by a single polar, wind too strong
  // wind under the polar's first column (4 kn): the "best compromise" polar
  // search and bound = false
  s = Spec(); s.name = "light_no_parent";
  s.tweak = [](RouteMapConfiguration& c) { c.WindStrength = 0.15; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "light_parent"; s.has_parent = true; s.parent_heading = -50;
  s.parent_bearing = 60; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) { c.WindStrength = 0.15; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "wind_above_polar"; s.wind = "wind-w270.wgrid"; s.polar = "racer-light.pol";
  s.tweak = [](RouteMapConfiguration& c) { c.ByDegrees = 15; };
  add(s);

  // ---- wind against current, with a positive threshold -------------------
  // current-nw.wgrid flows toward 300 degrees (from 120, under 180), 0.5 m/s,
  // against the wind from 300. At the start point the classic's
  // wind . current is -11.9024 (kn^2): a threshold of 11.9 leaves the sum
  // negative (refused), 11.91 makes it positive (allowed).
  s = Spec(); s.name = "c_wind_vs_current_refuse"; s.current = "current-nw.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.WindVSCurrent = 11.9; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "c_wind_vs_current_pass"; s.current = "current-nw.wgrid";
  s.tweak = [](RouteMapConfiguration& c) { c.WindVSCurrent = 11.91; c.ByDegrees = 15; };
  add(s);

  // ---- night: other longitudes, positive longitudes, midnight sun, motor ---
  auto night_eff = [](RouteMapConfiguration& c) {
    c.UpwindEfficiency = 0.9; c.DownwindEfficiency = 0.8;
    c.NightCumulativeEfficiency = 0.7; c.ByDegrees = 15;
  };
  s = Spec(); s.name = "night_170e"; s.wind = "wind-170e.wgrid";
  s.lat = s.slat = 40; s.lon = s.slon = 170; s.elat = 40; s.elon = 172;
  s.t_ms = T0 + 12 * 3600000LL; s.tweak = night_eff;
  add(s);
  s = Spec(); s.name = "day_170e"; s.wind = "wind-170e.wgrid";
  s.lat = s.slat = 40; s.lon = s.slon = 170; s.elat = 40; s.elon = 172;
  s.tweak = night_eff;
  add(s);
  // 200 E = 160 W: the route is given in west longitudes, the classic turns
  // it to 0..360 (positive_longitudes) and the point is at 200
  s = Spec(); s.name = "night_200e_positive"; s.wind = "wind-200e.wgrid";
  s.lat = 40; s.lon = 200; s.slat = 40; s.slon = -160; s.elat = 40; s.elon = -158;
  s.t_ms = T0 + 12 * 3600000LL; s.tweak = night_eff;
  add(s);
  s = Spec(); s.name = "night_70n_midnight_sun"; s.wind = "wind-70n-summer.wgrid";
  s.lat = s.slat = 70; s.lon = s.slon = 6; s.elat = 70; s.elon = 8;
  s.t_ms = T0 + 171 * 86400000LL + 6 * 3600000LL; s.tweak = night_eff;
  add(s);
  s = Spec(); s.name = "motor_night";
  s.tweak = [](RouteMapConfiguration& c) {
    c.UseMotor = true; c.MotorSpeedThreshold = 6; c.MotorSpeed = 5;
    c.UpwindEfficiency = 0.9; c.DownwindEfficiency = 0.8;
    c.NightCumulativeEfficiency = 0.7; c.ByDegrees = 15;
  };
  add(s);

  // ---- more coverage -------------------------------------------------------
  // near the end the diverted-course limit relaxes (term grows)
  s = Spec(); s.name = "c_diverted_course_near_end"; s.lon = -3.08;
  s.tweak = [](RouteMapConfiguration& c) { c.MaxDivertedCourse = 30; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "c_max_course_angle_near_end"; s.lat = 50.01; s.lon = -3.3;
  s.tweak = [](RouteMapConfiguration& c) { c.MaxCourseAngle = 30; c.ByDegrees = 15; };
  add(s);
  // two polars, racer under 100 degrees to the wind and cruiser over; the
  // parent was on polar 1 (cruiser), so the racer headings pay the change
  s = Spec(); s.name = "sail_plan_change_two_polars"; s.boat_xml = "two-sail.xml";
  s.has_parent = true; s.parent_heading = 60; s.parent_bearing = 90; s.polar_idx = 1;
  s.tweak = [](RouteMapConfiguration& c) { c.SailPlanChangeTime = 300; c.ByDegrees = 15; };
  add(s);
  // crossing 180 degrees: start and end either side, point just west of it
  s = Spec(); s.name = "antimeridian"; s.wind = "wind-180.wgrid";
  s.lat = 40; s.lon = 179.98; s.slat = 40; s.slon = 179.5; s.elat = 40; s.elon = -179.5;
  s.tweak = [](RouteMapConfiguration& c) { c.ByDegrees = 15; };
  add(s);
  // a search angle of 10 degrees leaves the behind-the-lines point and one
  // heading: fewer than three, the point is dropped
  s = Spec(); s.name = "fewer_than_three"; s.wind = "wind-w270.wgrid"; s.polar = "flat-6kn.pol";
  s.has_parent = true; s.parent_heading = 0; s.parent_bearing = 270; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) { c.MaxSearchAngle = 10; c.ByDegrees = 15; };
  add(s);
  s = Spec(); s.name = "rk_tack_penalty"; s.wind = "wind-veering.wgrid";
  s.has_parent = true; s.parent_heading = -50; s.parent_bearing = 60; s.polar_idx = 0;
  s.tweak = [](RouteMapConfiguration& c) {
    c.Integrator = RouteMapConfiguration::RUNGE_KUTTA;
    c.TackingTime = 60; c.JibingTime = 90; c.ByDegrees = 15;
  };
  add(s);
  s = Spec(); s.name = "rk_optimize_tacking"; s.wind = "wind-veering.wgrid";
  s.tweak = [](RouteMapConfiguration& c) {
    c.Integrator = RouteMapConfiguration::RUNGE_KUTTA;
    c.OptimizeTacking = true; c.ByDegrees = 15;
  };
  add(s);

  for (auto& c : cases) run_case(c);
  return 0;
}
