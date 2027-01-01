// SPDX-License-Identifier: GPL-3.0-or-later
//! The GRIB files the person opened: Open file, what came of it, and the
//! Your files page (GRIB files design §2).

use super::*;
use crate::open_file::Say;
use crate::share_files::NotShared;

impl Model {
    /// Open file. None while a file is opened: its progress stands for it.
    pub(super) fn open_button(&self, style: ButtonStyle) -> Option<Node> {
        let off = self.open_off().map(str::to_string);
        let b = btn("openfile", text::OPEN_FILE, style).off_if(off);
        self.opening.is_none().then_some(b)
    }

    /// On the page Open file was pressed on: how far the opening is, or
    /// what came of it.
    pub(super) fn open_part(&self, env: &Env) -> Vec<Node> {
        if self.view != self.open_at {
            return Vec::new();
        }
        if let Some((job, fraction, said)) = &self.opening {
            // the job's id: Cancel is the host's
            let bar = UiProgress {
                job: Some(*job),
                fraction: *fraction,
                text: said.clone(),
            };
            return vec![node("opening", UiKind::Progress(bar))];
        }
        let Some(outcome) = &self.opened else {
            return Vec::new();
        };
        let with_wind = self.has_wind(env);
        // "used with the wind you picked" is no warning
        let fine = matches!(outcome, Outcome::Opened(d) if !d.wind) && with_wind;
        let level = if fine { Level::Info } else { Level::Warning };
        let lines = outcome.says(with_wind);
        let line = |(i, said): (usize, Say)| {
            let id = format!("opened{i}");
            match said {
                Say::Line(l) => status(&id, level, &l),
                Say::Timed { before, ms, after } => {
                    // the app puts its own comma between two cells
                    let after = after.trim_start_matches([',', '.', ' ']);
                    let detail = vec![Cell::Time(ms), words(after)];
                    let row = pick_row(&id, &before, detail, true);
                    facts(&id, "", vec![row])
                }
            }
        };
        lines.into_iter().enumerate().map(line).collect()
    }

    pub(super) fn files_tree(&self, env: &Env) -> Node {
        let mut c = vec![back(text::YOUR_FILES)];
        let start = start_of(&self.plan, env);
        for k in &env.opened {
            let holds = text::file_holds(k.wind, k.waves, k.currents);
            let mut detail = vec![words(holds), words(text::ENDS), Cell::Time(k.ends_ms)];
            let away = start.is_some_and(|p| !k.reaches(geo(p)));
            if away {
                detail.push(words(text::NOT_AT_YOUR_START));
            }
            if let Some(why) = k.out {
                let room = matches!(why, NotShared::NoRoom | NotShared::DiskFull);
                // "Remove another file" only where there is one
                let said = if room && env.opened.len() > 1 {
                    text::NOT_IN_USE_NO_ROOM
                } else {
                    text::NOT_IN_USE
                };
                detail.push(words(said));
            }
            let row = pick_row(&k.id, &k.name, detail, away || k.out.is_some());
            c.push(facts(&format!("file:{}", k.id), "", vec![row]));
            let id = format!("del:{}", k.id);
            c.push(btn(&id, text::REMOVE, ButtonStyle::Normal));
        }
        c.push(if env.opened.is_empty() {
            txt("nofiles", text::NO_FILES, TextStyle::Body)
        } else {
            caption("keeps", text::REMOVE_KEEPS_YOURS)
        });
        c.extend(self.open_part(env));
        c.extend(
            self.open_button(ButtonStyle::Primary)
                .map(|b| b.hint("pin", "bottom")),
        );
        if let Some((level, t)) = &self.note {
            c.push(status("note", *level, t));
        }
        column("root", c)
    }

    /// Remove, at once: the person's own file stays.
    pub(super) fn act_files(&mut self, env: &Env, id: &str, a: UiAction) -> Vec<Effect> {
        let Some(file) = id.strip_prefix("del:") else {
            return Vec::new();
        };
        if !matches!(a, UiAction::Press) || env.opened.iter().all(|k| k.id != file) {
            return Vec::new();
        }
        // the plan goes back to the automatic rule
        let used = self.sought.as_ref().is_some_and(|w| w.dataset == file);
        if used && matches!(self.plan.wind, WindPick::Field(_)) {
            self.plan.wind = WindPick::Auto;
            self.sought = None;
        }
        vec![Effect::RemoveFile(file.to_string())]
    }
}
