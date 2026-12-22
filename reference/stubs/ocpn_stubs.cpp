// SPDX-License-Identifier: GPL-3.0-or-later
//
// Stand-ins for the OpenCPN functions the classic routing core calls.
// Reference runs have no chart, no waypoints and no plugin messages, and land
// detection is off, so every answer is "nothing there". None of this changes
// the numbers the router computes.

#include <wx/wx.h>
#include <json/json.h>

#include "ocpn_plugin.h"

// Land is off in reference runs (design §9.1): no segment ever crosses land.
extern "C" bool PlugIn_GSHHS_CrossesLand(double, double, double, double) {
  return false;
}

// The runner has no waypoints; start and end come from the scenario.
bool GetSingleWaypoint(wxString, PlugIn_Waypoint*) { return false; }
wxArrayString GetWaypointGUIDArray(void) { return wxArrayString(); }

PlugIn_Waypoint::PlugIn_Waypoint()
    : m_lat(0), m_lon(0), m_IsVisible(false), m_CreateTime(), m_HyperlinkList(nullptr) {}
PlugIn_Waypoint::~PlugIn_Waypoint() {}

// The GRIB plugin is asked for values through plugin messages. The runner
// never takes that path (it hands the router a record set), so nothing
// replies.
extern "C" void SendPluginMessage(wxString, wxString) {}
Json::Value g_ReceivedJSONMsg;
wxString g_ReceivedMessage;
