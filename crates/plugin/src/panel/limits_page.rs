// SPDX-License-Identifier: GPL-3.0-or-later
//! The limits.

use super::*;

impl Model {
    pub(super) fn limits_tree(&self, _env: &Env) -> Node {
        column("root", vec![back(text::LIMITS)])
    }

    pub(super) fn act_limits(&mut self, _env: &Env, _id: &str, _a: UiAction) -> Vec<Effect> {
        Vec::new()
    }
}
