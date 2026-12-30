// SPDX-License-Identifier: GPL-3.0-or-later
//! One stop of the plan: what to do there, move it or remove it.

use super::*;

const IDS: [&str; 5] = ["via", "stop", "port", "starboard", "gate"];
/// How long a stop may be, hours.
const STAY_H: (f64, f64, f64) = (0.0, 240.0, 0.5);
/// How far off a mark, nautical miles.
const CLEARANCE_NM: (f64, f64, f64) = (0.05, 20.0, 0.05);

impl Model {
    pub(super) fn stop_tree(&self, env: &Env, i: usize) -> Node {
        let Some(r) = self.plan.rows.get(i) else {
            return column("root", vec![back(text::THEN)]);
        };
        let names = [
            text::KIND_VIA,
            text::KIND_STOP,
            text::KIND_PORT,
            text::KIND_STARBOARD,
            text::KIND_GATE,
        ];
        let list = IDS
            .iter()
            .zip(names)
            .map(|(id, name)| pick_row(id, name, Vec::new(), false))
            .collect();
        let chosen = KINDS.iter().position(|k| *k == r.kind).map(|k| IDS[k]);
        // under the place that is at fault
        let said = |id: &str, at: Pos| {
            let line = env.move_line(env.verdict_at(r.kind, at));
            line.map(|l| status(id, Level::Warning, &l))
        };
        let mut c = vec![
            back(&r.name(i)),
            rows("kind", &r.name(i), list, chosen.map(str::to_string)),
        ];
        match r.kind {
            StopKind::Stop => c.push(number(
                "stay",
                text::STAY,
                r.stay_h,
                STAY_H,
                Quantity::DurationH,
            )),
            StopKind::Port | StopKind::Starboard => c.push(number(
                "clear",
                text::KEEP_OFF_BY,
                r.clearance_nm,
                CLEARANCE_NM,
                Quantity::DistanceNm,
            )),
            StopKind::Gate => {
                c.push(position(
                    "second",
                    text::SECOND_PLACE,
                    r.b,
                    r.b_name.as_deref(),
                ));
                c.extend(r.b.and_then(|b| said("secondLand", b)));
            }
            StopKind::Via => {}
        }
        c.push(position(
            "move",
            text::MOVE_IT,
            Some(r.at),
            r.at_name.as_deref(),
        ));
        c.extend(said("moveLand", r.at));
        c.push(quiet("rm", text::REMOVE));
        column("root", c)
    }

    pub(super) fn act_stop(&mut self, i: usize, id: &str, a: UiAction) {
        if i >= self.plan.rows.len() {
            return;
        }
        if id == "rm" {
            self.plan.rows.remove(i);
            self.view = View::Plan;
            return;
        }
        let r = &mut self.plan.rows[i];
        match (id, a) {
            ("kind", UiAction::PickRow(k)) => {
                if let Some(k) = IDS.iter().position(|id| *id == k) {
                    r.kind = KINDS[k];
                }
            }
            ("move", UiAction::SetPosition(p)) => {
                r.at = pos(p.at);
                r.at_name = clean_name(p.name);
            }
            ("second", UiAction::SetPosition(p)) => {
                r.b = Some(pos(p.at));
                r.b_name = clean_name(p.name);
            }
            ("stay", UiAction::SetNumber(h)) if h.is_finite() => {
                r.stay_h = h.clamp(STAY_H.0, STAY_H.1);
            }
            ("clear", UiAction::SetNumber(nm)) if nm.is_finite() => {
                r.clearance_nm = nm.clamp(CLEARANCE_NM.0, CLEARANCE_NM.1);
            }
            _ => {}
        }
    }
}
