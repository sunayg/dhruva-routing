// SPDX-License-Identifier: GPL-3.0-or-later
//! What the plugin offers the engine: one job, one panel and the field
//! events.

use crate::layers;
use crate::text;
use dhruva_plugin_sdk::prelude::*;

/// The one panel.
pub const PANEL: &str = "routing";
/// The routing run (a job: it reads fields, asks the charts and computes).
pub const JOB_COMPUTE: &str = "compute";
/// Opening a GRIB file (a job: a big file takes a while to read).
pub const JOB_OPEN: &str = "open-file";
/// The button on a tapped place.
pub const COMMAND_ROUTE_HERE: &str = "route-here";
/// The name a press on a tapped place arrives under.
pub const PLACE_PANEL: &str = "chart-place";
/// The result's state: `none`, `fresh` or `stale`.
pub const COMMAND_STATUS: &str = "status";
/// Test only: publish a `.wgrid` wind as the plugin's own field.
pub const COMMAND_TEST_SEED: &str = "test-seed";
/// Test only: take one of the plugin's own fields out of the store.
pub const COMMAND_TEST_REMOVE: &str = "test-remove";
/// Test only: the last run's whole summary, as JSON.
pub const COMMAND_TEST_SUMMARY: &str = "test-summary";
/// Test only: send one front to the chart and leave it there (a run draws
/// over its fronts before it returns, so the kit cannot see them).
pub const COMMAND_TEST_ISOCHRONES: &str = "test-isochrones";

/// The answer to `init`.
pub fn offers() -> Offers {
    #[allow(unused_mut)]
    let mut o = Offers {
        layers: vec![
            LayerInfo {
                id: layers::ROUTE.to_string(),
                name: text::LAYER_ROUTE.to_string(),
            },
            LayerInfo {
                id: layers::LIMITS.to_string(),
                name: text::LAYER_LIMITS.to_string(),
            },
        ],
        panels: vec![PanelInfo {
            id: PANEL.to_string(),
            title: text::PANEL_TITLE.to_string(),
            menu: true,
        }],
        commands: vec![
            CommandInfo {
                name: JOB_COMPUTE.to_string(),
                title: text::CMD_COMPUTE.to_string(),
                effect: EffectClass::Computes,
                is_job: true,
                takes_position: false,
            },
            CommandInfo {
                name: JOB_OPEN.to_string(),
                title: text::PICK_GRIB.to_string(),
                effect: EffectClass::Computes,
                is_job: true,
                takes_position: false,
            },
            CommandInfo {
                name: COMMAND_ROUTE_HERE.to_string(),
                title: text::ROUTE_HERE.to_string(),
                effect: EffectClass::Reads,
                is_job: false,
                takes_position: true,
            },
            // The result's state ("none", "fresh" or "stale"), for tests
            // and for the panel.
            CommandInfo {
                name: COMMAND_STATUS.to_string(),
                title: text::CMD_STATUS.to_string(),
                effect: EffectClass::Reads,
                is_job: false,
                takes_position: false,
            },
        ],
        settings_schema: None,
        // Told when a field the run read is replaced or dropped, what became
        // of a draft, and where the boat is (for a panel drawn without it).
        wants: vec![
            EventKind::FieldsChanged,
            EventKind::DraftResult,
            EventKind::Fix,
        ],
    };
    // Test commands live in the `test-probe` component only.
    #[cfg(feature = "test-probe")]
    o.commands.extend([
        CommandInfo {
            name: JOB_TEST_GOLDEN.to_string(),
            title: "Test: run a golden scenario".to_string(),
            effect: EffectClass::Computes,
            is_job: true,
            takes_position: false,
        },
        CommandInfo {
            name: COMMAND_TEST_SEED.to_string(),
            title: "Test: publish a wind field".to_string(),
            effect: EffectClass::Computes,
            is_job: false,
            takes_position: false,
        },
        CommandInfo {
            name: COMMAND_TEST_REMOVE.to_string(),
            title: "Test: remove a field".to_string(),
            effect: EffectClass::Computes,
            is_job: false,
            takes_position: false,
        },
        CommandInfo {
            name: COMMAND_TEST_SUMMARY.to_string(),
            title: "Test: the last run's summary".to_string(),
            effect: EffectClass::Reads,
            is_job: false,
            takes_position: false,
        },
        CommandInfo {
            name: COMMAND_TEST_ISOCHRONES.to_string(),
            title: "Test: draw one isochrone".to_string(),
            effect: EffectClass::Computes,
            is_job: false,
            takes_position: false,
        },
        CommandInfo {
            name: COMMAND_TEST_BOUNDS.to_string(),
            title: "Test: set a panel over its limits".to_string(),
            effect: EffectClass::Computes,
            is_job: false,
            takes_position: false,
        },
    ]);
    o
}

/// Test only: set a panel over every limit, as it is and cut to fit.
pub const COMMAND_TEST_BOUNDS: &str = "test-bounds";
/// Test only: run a golden scenario and fingerprint it (the bit-identity
/// check). Offered by the `test-probe` component.
pub const JOB_TEST_GOLDEN: &str = "test-golden";
