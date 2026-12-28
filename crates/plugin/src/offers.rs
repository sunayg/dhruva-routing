// SPDX-License-Identifier: GPL-3.0-or-later
//! What the plugin offers the engine: one job, one panel and the field
//! events.

use dhruva_plugin_sdk::prelude::*;

/// The one panel.
pub const PANEL: &str = "routing";
/// The routing run (a job: it reads fields, asks the charts and computes).
pub const JOB_COMPUTE: &str = "compute";
/// The result's state: `none`, `fresh` or `stale`.
pub const COMMAND_STATUS: &str = "status";
/// Test only: publish a `.wgrid` wind as the plugin's own field.
pub const COMMAND_TEST_SEED: &str = "test-seed";
/// What the placeholder panel says, until the real panel (task B4).
pub const PANEL_PLACEHOLDER: &str = "Routing panel coming soon.";

/// The answer to `init`.
pub fn offers() -> Offers {
    #[allow(unused_mut)]
    let mut o = Offers {
        layers: Vec::new(),
        panels: vec![PanelInfo {
            id: PANEL.to_string(),
            title: "Routing".to_string(),
        }],
        commands: vec![
            CommandInfo {
                name: JOB_COMPUTE.to_string(),
                title: "Compute a route".to_string(),
                effect: EffectClass::Computes,
                is_job: true,
                takes_position: false,
            },
            // The result's state ("none", "fresh" or "stale"), for tests
            // and for the panel.
            CommandInfo {
                name: COMMAND_STATUS.to_string(),
                title: "Routing status".to_string(),
                effect: EffectClass::Reads,
                is_job: false,
                takes_position: false,
            },
        ],
        settings_schema: None,
        // Told when a field the run read is replaced or dropped.
        wants: vec![EventKind::FieldsChanged],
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
    ]);
    o
}

/// Test only: run a golden scenario and fingerprint it (the bit-identity
/// check). Offered by the `test-probe` component.
pub const JOB_TEST_GOLDEN: &str = "test-golden";

/// The placeholder panel: a line of text and a Compute button for testing.
/// The real panel waits for the user's OK on the prototype.
pub fn panel(status_line: &str) -> UiTree {
    Node::new(
        "root",
        UiKind::Column,
        vec![
            Node::new(
                "status",
                UiKind::Text(UiText {
                    text: status_line.to_string(),
                    style: TextStyle::Body,
                }),
                vec![],
            ),
            Node::new(
                "compute",
                UiKind::Button(UiButton {
                    label: "Compute".to_string(),
                    style: ButtonStyle::Primary,
                }),
                vec![],
            ),
        ],
    )
    .flatten()
}
