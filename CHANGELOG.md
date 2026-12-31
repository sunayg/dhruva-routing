<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Changelog

## Unreleased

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
- Keeps its own copy of the forecast, so it works with the weather plugin
  switched off.
- Stops, and marks passed to port or starboard.
- From, To and each stop are marked on the chart as soon as they are picked.
- A picked place that is on land, in too shallow water or too close to them
  is said at once, not only at Find route.
- A picked place can be dragged on the chart, in an app that can do that.
- Checked against chart land and depths. Legs with unchecked depth are dashed.
- Names the boat, stop or destination that is too close to land or in shallow
  water.
- Where the quick search finds no way, searches again closer to land. This can
  take minutes.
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
