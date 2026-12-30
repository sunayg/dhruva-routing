// SPDX-License-Identifier: GPL-3.0-or-later
//! Boats a person can sail without a polar file. The speeds are typical
//! ones written for this project, not copied from a maker. The 35 ft one is
//! `testdata/polars/cruiser-35ft.pol` with a 30 kn column.

use crate::text;

/// A boat that comes with the plugin.
pub struct Typical {
    pub id: &'static str,
    pub name: &'static str,
    /// Its polar, as a `.pol` file.
    pub pol: &'static str,
}

pub const TYPICAL: [Typical; 4] = [
    Typical {
        id: "sail-30",
        name: text::BOAT_SAIL_30,
        pol: include_str!("../boats/sail-30ft.pol"),
    },
    Typical {
        id: "sail-35",
        name: text::BOAT_SAIL_35,
        pol: include_str!("../boats/sail-35ft.pol"),
    },
    Typical {
        id: "sail-40",
        name: text::BOAT_SAIL_40,
        pol: include_str!("../boats/sail-40ft.pol"),
    },
    Typical {
        id: "cat-40",
        name: text::BOAT_CAT_40,
        pol: include_str!("../boats/cat-40ft.pol"),
    },
];

/// The typical boat with this id.
pub fn by_id(id: &str) -> Option<&'static Typical> {
    TYPICAL.iter().find(|t| t.id == id)
}
