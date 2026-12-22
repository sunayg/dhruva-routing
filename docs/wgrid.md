<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# The `.wgrid` file (version 1)

A plain weather grid for tests and the reference runner. It holds one
quantity on a regular lat/lon grid over several time steps, in the same
layout and units as Dhruva's field store. Both the C++ reference runner
and the Rust tests read it, so they route on the very same numbers.

All numbers are little-endian.

| Field | Type | Notes |
|---|---|---|
| magic | 4 bytes | `WGRD` |
| version | u32 | 1 |
| quantity | u32 | 1 wind, 2 current, 3 significant wave height, 4 mean wave direction |
| components | u32 | 2 for wind and current (u, v), 1 otherwise |
| south_deg, west_deg, north_deg, east_deg | 4 × f64 | centres of the first and last rows and columns; `west_deg < east_deg`, both in −180…180 (no grid crosses 180° in v1) |
| columns, rows, steps | 3 × u32 | columns ≥ 2, rows ≥ 2, steps ≥ 1 |
| step times | steps × i64 | UTC milliseconds, strictly increasing |
| values | f32 | for each step, for each component, `rows × columns` values row by row, **row 0 is the south row**, column 0 the west column |

Units: wind and current in m/s, u towards east and v towards north; wave
height in m; wave direction in degrees true, the direction waves come
**from**. `NaN` means no data.

Limits (a reader refuses anything over them): columns and rows ≤ 10,000;
steps ≤ 2,000; columns × rows × steps × components ≤ 200,000,000. The file
length must match exactly. Spacing is `(north − south) / (rows − 1)` and
`(east − west) / (columns − 1)`.

Interpolation (both sides): bilinear in space between the four
surrounding grid points, linear in time between the two surrounding steps;
u and v are interpolated separately. Outside the grid or the time range,
or if any of the corners used is NaN: no value.
