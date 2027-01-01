<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Changelog

## Unreleased

- **Open file** on the plan and the Wind page: open a GRIB file you already
  have and find routes with it, with or without a weather plugin. **Your
  files** lists them, with **Remove**.
- A sailing boat can be set to wait at anchor: **Use anchor** on Your boat.
  A route with a wait says how long it is at anchor, and marks where.
- A missing wind forecast is offered at the top of the plan: **Download** it
  from a weather plugin without leaving Routing, or **Set by hand**. The Wind
  page has **Get forecast**. Needs a Dhruva with forecasts between plugins.
- The time slider runs from leaving to arriving of the picked route, and a
  click on the route moves it there (needs a newer Dhruva).
- While Routing is open, the chart shows the wind a route was found with,
  whatever Weather shows, and says so if that forecast is gone (needs a newer
  Dhruva).
- A sailing boat can use its motor in light wind: **Use motor** on Your boat.
  The route's page says how long it is **Under motor**, and marks those legs.
- Routes are found through narrower channels near the start and the end, and
  "No way found" comes much sooner.
- Set a **Downwind limit** for each sailing boat. Where a channel is too narrow
  to sail inside it, the route motors that stretch and says where. With **Use
  motor** off it never does: it says where the boat **Needs the motor**.
- Tacks and gybes in a narrow channel are never closer together than a boat can
  make them.
- With **Use currents** on, a trip longer than the currents forecast goes on
  without them, and says from when, where it used to stop short.
- Fixed: comparing routes could leave the panel stuck, and blank after a
  restart, when one route had many things to say.
- Fixed: after a restart the plan could say **Forecast gone** for a forecast
  that is still on the device.
- A route over your limits says so on a low panel too, and lists every stretch
  over them. **Strongest wind** counts the wind between the route's points.
- A single route found with other limits than your boat's now says so.
- Set how long a tack and a gybe take, for each boat.
- From, To and the stops are kept when the app is closed.
- Find route comes on as soon as GPS has a fix, also right after a start.
- A stop added after Change is kept when the app is closed.
- On a phone, routes compared are brought into view (needs a newer Dhruva).
- **Undo** right after Clear or Clear all brings the routes back.
- A route's page says the result first, then its settings.
- Routes, places and chart buttons show only while the Routing panel is open, in
  an app that can do that.
- Has its own icon in Dhruva: a path that splits in two. Needs a Dhruva
  with dhruva-nav 4909dec or later; test builds before it say that the
  plugin file is not valid.
- Fastest route from the forecast or a wind you set, for a typical boat, your
  own polar or a motor boat.
- Leave now or at any later time. Compare up to six routes in one trip.
- Uses only the forecasts on this device now: one you delete is gone from
  Routing too. It no longer keeps copies, so with the weather plugin switched
  off there is no forecast; you can still set the wind by hand.
- Stops, and marks passed to port or starboard.
- From, To and each stop are marked on the chart as soon as they are picked.
- A picked place that is on land, in too shallow water or too close to them
  is said at once, not only at Find route.
- A picked place can be dragged on the chart, in an app that can do that.
- Checked against chart land and depths. Legs with unchecked depth are dashed.
- Names the boat, stop or destination that is too close to land or in shallow
  water.
- A new way to find routes. Routes come sooner, and long trips work. It
  replaces the port of OpenCPN's search, its fixed step length and its second
  run closer to land.
- Reads only the charts near the route.
- Tacks and gybes are drawn, and each one is checked against the charts.
- Goes up rivers and long inlets that the charts show.
- **Most wind** and **Highest waves** for each boat, on Your boat. A route
  stays under them when there is a way. When there is none, it says so, for
  how long and how much, and those legs look different on the chart.
- The search's lines lie mostly toward the destination, not all round the
  start.
- The result is a draft route for you to approve.
- Works offline.
- Long passages no longer fail with "Charts unchecked: busy": the charts'
  safety mask is asked in small blocks.
- The next routes in the same area are found sooner: chart checks already
  done are used again (needs a Dhruva that keeps them).
- Shows the search on the chart while a route is found.
- An Isochrones switch: the search's lines stay under the route picked once
  it is found, and can be taken off.
- Signed packages, attached to each release.
- The trip time is the real one, as in the saved route. Arrivals, rounded up
  to 5 minutes, say "about".
- A saved route is named after its start and end, or where it goes.
- The app may save a route as soon as Save is pressed, and can undo it.
