// SPDX-License-Identifier: GPL-3.0-or-later
//! One stop of the plan.

use super::*;

impl Model {
    pub(super) fn stop_tree(&self, i: usize) -> Node {
        let title = self.plan.rows.get(i).map(|r| r.name(i)).unwrap_or_default();
        column("root", vec![back(&title)])
    }

    pub(super) fn act_stop(&mut self, _i: usize, _id: &str, _a: UiAction) {}
}
