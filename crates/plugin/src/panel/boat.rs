// SPDX-License-Identifier: GPL-3.0-or-later
//! Your boat.

use super::*;

impl Model {
    pub(super) fn boat_tree(&self, _env: &Env) -> Node {
        let open = btn("open", text::OPEN_POLAR, ButtonStyle::Normal);
        let mut c = vec![back(text::YOUR_BOAT), open];
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        column("root", c)
    }

    pub(super) fn act_boat(&mut self, _env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        match (id, a) {
            ("open", UiAction::Press) => vec![Effect::PickBoat],
            _ => Vec::new(),
        }
    }
}
