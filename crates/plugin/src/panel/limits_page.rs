// SPDX-License-Identifier: GPL-3.0-or-later
//! The limits: how far off land, how deep, and what is looked at. The
//! plugin keeps them.

use super::*;

/// Off land, nautical miles.
const OFF_LAND_NM: (f64, f64, f64) = (0.0, 5.0, 0.1);
/// Least depth, metres; 0 is the chart's safety depth.
const DEPTH_M: (f64, f64, f64) = (0.0, 50.0, 0.5);

pub(super) fn toggle(id: &str, label: &str, on: bool) -> Node {
    node(
        id,
        UiKind::Toggle(UiToggle {
            label: label.to_string(),
            on,
        }),
    )
}

impl Model {
    pub(super) fn limits_tree(&self, env: &Env) -> Node {
        let l = &env.limits;
        let depth_note = match l.min_depth_m {
            None => text::DEPTH_ZERO,
            Some(_) => text::NEVER_SHALLOWER,
        };
        column(
            "root",
            vec![
                back(text::LIMITS),
                number(
                    "off",
                    text::KEEP_OFF_LAND,
                    l.off_land_nm,
                    OFF_LAND_NM,
                    Quantity::DistanceNm,
                ),
                number(
                    "depth",
                    text::LEAST_DEPTH,
                    l.min_depth_m.unwrap_or(0.0),
                    DEPTH_M,
                    Quantity::DepthM,
                ),
                caption("depthNote", depth_note),
                toggle("unknown", text::AVOID_UNKNOWN, l.avoid_unknown),
                toggle("currents", text::USE_CURRENTS, l.currents),
                toggle("waves", text::USE_WAVES, l.waves),
            ],
        )
    }

    pub(super) fn act_limits(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        let mut l = env.limits;
        match (id, a) {
            ("off", UiAction::SetNumber(nm)) if nm.is_finite() => {
                l.off_land_nm = nm.clamp(OFF_LAND_NM.0, OFF_LAND_NM.1);
            }
            ("depth", UiAction::SetNumber(m)) if m.is_finite() => {
                l.min_depth_m = (m > 0.0).then(|| m.min(DEPTH_M.1));
            }
            ("unknown", UiAction::SetBool(on)) => l.avoid_unknown = on,
            ("currents", UiAction::SetBool(on)) => l.currents = on,
            ("waves", UiAction::SetBool(on)) => l.waves = on,
            _ => return Vec::new(),
        }
        l.unreadable = false;
        vec![Effect::SaveLimits(l)]
    }
}
