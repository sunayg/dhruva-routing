// SPDX-License-Identifier: GPL-3.0-or-later
//! Your boat: a typical one, a motor boat or a polar file.

use super::*;
use crate::boat_limits::{
    ANCHOR_DEPTH_M, DOWNWIND_DEG, MOTOR_BELOW_KN, MOTOR_KN, TURN_MIN, WAVES_M, WIND_KN,
};
use crate::typical::TYPICAL;

const MOTOR: &str = "motor";
/// Before a kept file's name in a row id.
const FILE: &str = "file:";
/// The slowest and fastest motor boat the page sets, knots.
const SPEEDS_KN: (f64, f64, f64) = (1.0, 40.0, 0.5);

impl Model {
    /// The motor boat's speed: the chosen one's, else the last set.
    fn speed_kn(&self, env: &Env) -> f64 {
        match env.boats.chosen() {
            Some(BoatSpec::Motor { cruise_kn }) => cruise_kn,
            _ => self.motor_kn,
        }
    }

    pub(super) fn boat_tree(&self, env: &Env) -> Node {
        let mut list: Vec<UiRow> = TYPICAL
            .iter()
            .map(|t| pick_row(t.id, t.name, Vec::new(), false))
            .collect();
        list.push(pick_row(
            MOTOR,
            text::BOAT_MOTOR,
            vec![words(text::SAME_SPEED)],
            false,
        ));
        for (file, name) in env.boats.kept() {
            let id = format!("{FILE}{file}");
            list.push(pick_row(&id, name, vec![words(text::FROM_FILE)], false));
        }
        let chosen = env.boats.chosen().map(|b| match b {
            BoatSpec::Typical(id) => id,
            BoatSpec::Motor { .. } => MOTOR.to_string(),
            BoatSpec::File(f) => format!("{FILE}{f}"),
        });
        let mut c = vec![
            back(text::YOUR_BOAT),
            // the back line names the page
            rows("boats", "", list, chosen),
        ];
        if env.motor() {
            let v = self.speed_kn(env);
            c.push(number(
                "speed",
                text::SPEED,
                v,
                SPEEDS_KN,
                Quantity::SpeedKn,
            ));
        }
        c.push(caption("note_typical", text::TYPICAL_SPEEDS));
        c.push(quiet("open", text::OPEN_POLAR));
        if let Some(boat) = env.boats.chosen() {
            let l = env.boat_limits.of(&boat);
            c.push(number(
                "mostWind",
                text::MOST_WIND,
                l.most_wind_kn,
                WIND_KN,
                Quantity::SpeedKn,
            ));
            c.push(number(
                "highestWaves",
                text::HIGHEST_WAVES,
                l.highest_waves_m,
                WAVES_M,
                Quantity::HeightM,
            ));
            // a motor boat never tacks or gybes
            if !env.motor() {
                c.push(number(
                    "tackTime",
                    text::TACK_TIME,
                    l.tack_min,
                    TURN_MIN,
                    Quantity::DurationMin,
                ));
                c.push(number(
                    "gybeTime",
                    text::GYBE_TIME,
                    l.gybe_min,
                    TURN_MIN,
                    Quantity::DurationMin,
                ));
                c.push(number(
                    "downwindLimit",
                    text::DOWNWIND_LIMIT,
                    l.downwind_deg,
                    DOWNWIND_DEG,
                    Quantity::AngleRelDeg,
                ));
                c.push(limits_page::toggle("useMotor", text::USE_MOTOR, l.motor));
                if l.motor {
                    c.push(number(
                        "motorBelow",
                        text::MOTOR_BELOW,
                        l.motor_below_kn,
                        MOTOR_BELOW_KN,
                        Quantity::SpeedKn,
                    ));
                    c.push(number(
                        "motorKn",
                        text::MOTOR_SPEED,
                        l.motor_kn,
                        MOTOR_KN,
                        Quantity::SpeedKn,
                    ));
                }
                c.push(limits_page::toggle("useAnchor", text::USE_ANCHOR, l.anchor));
                if l.anchor {
                    c.push(number(
                        "anchorDepth",
                        text::ANCHOR_DEPTH,
                        l.anchor_deepest_m,
                        ANCHOR_DEPTH_M,
                        Quantity::DepthM,
                    ));
                }
            }
        }
        if env.boat_limits.unreadable {
            c.push(status("limitsBad", Level::Warning, text::LIMITS_UNREADABLE));
        }
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        column("root", c)
    }

    pub(super) fn act_boat(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        match (id, a) {
            ("boats", UiAction::PickRow(r)) => {
                let boat = if r == MOTOR {
                    BoatSpec::Motor {
                        cruise_kn: self.speed_kn(env),
                    }
                } else if let Some((file, _)) = env
                    .boats
                    .kept()
                    .find(|(f, _)| r.strip_prefix(FILE) == Some(*f))
                {
                    BoatSpec::File(file.to_string())
                } else if TYPICAL.iter().any(|t| t.id == r) {
                    BoatSpec::Typical(r)
                } else {
                    return Vec::new();
                };
                vec![Effect::ChooseBoat(boat)]
            }
            ("speed", UiAction::SetNumber(kn)) if kn.is_finite() => {
                self.motor_kn = kn.clamp(SPEEDS_KN.0, SPEEDS_KN.1);
                vec![Effect::ChooseBoat(BoatSpec::Motor {
                    cruise_kn: self.motor_kn,
                })]
            }
            ("useMotor" | "useAnchor", UiAction::SetBool(on)) => {
                let Some(boat) = env.boats.chosen() else {
                    return Vec::new();
                };
                let mut l = env.boat_limits.of(&boat);
                if id == "useMotor" {
                    l.motor = on;
                } else {
                    l.anchor = on;
                }
                vec![Effect::SaveBoatLimits(boat, l)]
            }
            (
                "mostWind" | "highestWaves" | "tackTime" | "gybeTime" | "downwindLimit"
                | "motorBelow" | "motorKn" | "anchorDepth",
                UiAction::SetNumber(v),
            ) if v.is_finite() => {
                let Some(boat) = env.boats.chosen() else {
                    return Vec::new();
                };
                let mut l = env.boat_limits.of(&boat);
                match id {
                    "mostWind" => l.most_wind_kn = v,
                    "highestWaves" => l.highest_waves_m = v,
                    "tackTime" => l.tack_min = v,
                    "downwindLimit" => l.downwind_deg = v,
                    "motorBelow" => l.motor_below_kn = v,
                    "motorKn" => l.motor_kn = v,
                    "anchorDepth" => l.anchor_deepest_m = v,
                    _ => l.gybe_min = v,
                }
                vec![Effect::SaveBoatLimits(boat, l.held())]
            }
            ("open", UiAction::Press) => vec![Effect::PickBoat],
            _ => Vec::new(),
        }
    }
}
