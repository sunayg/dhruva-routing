// SPDX-License-Identifier: GPL-3.0-or-later
//! What the plugin keeps in its own folder (design §8.6, §5.1): the boats
//! (a copy of each polar file the person picked, several kept, one
//! chosen) and a mark that a run was going.
//!
//! The folder needs no permission. Everything is read through [`Files`], so
//! it runs natively in tests; the real one is in `plugin.rs`.

use crate::job::BoatSpec;
use crate::panel::SavedPlan;
use crate::text;
use crate::typical;
use polar::Polar;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The folder, as far as the plugin needs it.
pub trait Files {
    fn read(&self, name: &str) -> Result<Vec<u8>, String>;
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String>;
    fn remove(&self, name: &str) -> Result<(), String>;
    /// Every file's name and size.
    fn list(&self) -> Result<Vec<(String, u64)>, String>;
    fn exists(&self, name: &str) -> bool {
        self.read(name).is_ok()
    }
}

/// An in-memory folder, for tests.
#[derive(Default)]
pub struct MemFiles(RefCell<BTreeMap<String, Vec<u8>>>);

impl MemFiles {
    pub fn new() -> MemFiles {
        MemFiles::default()
    }

    pub fn names(&self) -> Vec<String> {
        self.0.borrow().keys().cloned().collect()
    }
}

impl Files for MemFiles {
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.0
            .borrow()
            .get(name)
            .cloned()
            .ok_or_else(|| "no file".to_string())
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<(), String> {
        self.0.borrow_mut().insert(name.to_string(), data.to_vec());
        Ok(())
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.0.borrow_mut().remove(name);
        Ok(())
    }
    fn list(&self) -> Result<Vec<(String, u64)>, String> {
        let all = self.0.borrow();
        Ok(all
            .iter()
            .map(|(n, d)| (n.clone(), d.len() as u64))
            .collect())
    }
}

const BOATS_FILE: &str = "boats.json";
const RUN_FILE: &str = "running";
const PLAN_FILE: &str = "plan.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Entry {
    /// What the person sees: the name of the file they picked.
    name: String,
    /// The copy in the folder.
    file: String,
}

#[derive(Default, Serialize, Deserialize)]
struct BoatsOnDisk {
    boats: Vec<Entry>,
    /// Where the chosen file was; lists from before have only this.
    #[serde(default)]
    chosen: usize,
    #[serde(default)]
    pick: Option<BoatSpec>,
}

/// The polar files kept, and the boat chosen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Boats {
    boats: Vec<Entry>,
    /// Never changed for the person: a chosen file that has gone stays
    /// chosen, and there is no boat until they pick one.
    pick: Option<BoatSpec>,
}

/// A name that is safe as a file in the folder.
fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let s: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_start_matches('.');
    let s: String = s.chars().take(60).collect();
    if s.is_empty() { "boat".to_string() } else { s }
}

impl Boats {
    /// What was kept. A missing or damaged list is an empty one; a boat
    /// whose file has gone is left out.
    pub fn load(files: &dyn Files) -> Boats {
        let disk: BoatsOnDisk = files
            .read(BOATS_FILE)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let pick = disk.pick.or_else(|| {
            let e = disk.boats.get(disk.chosen)?;
            Some(BoatSpec::File(e.file.clone()))
        });
        let boats = disk
            .boats
            .into_iter()
            .filter(|e| files.exists(&e.file))
            .collect();
        Boats { boats, pick }
    }

    fn save(&self, files: &dyn Files) -> Result<(), String> {
        let disk = BoatsOnDisk {
            boats: self.boats.clone(),
            chosen: self.chosen_index().unwrap_or(0),
            pick: self.pick.clone(),
        };
        let bytes = serde_json::to_vec(&disk).map_err(|e| e.to_string())?;
        files.write(BOATS_FILE, &bytes)
    }

    pub fn len(&self) -> usize {
        self.boats.len()
    }

    pub fn is_empty(&self) -> bool {
        self.boats.is_empty()
    }

    pub fn names(&self) -> Vec<&str> {
        self.boats.iter().map(|e| e.name.as_str()).collect()
    }

    /// The kept files: the copy's name and the name the person knows.
    pub fn kept(&self) -> impl Iterator<Item = (&str, &str)> {
        self.boats
            .iter()
            .map(|e| (e.file.as_str(), e.name.as_str()))
    }

    /// The boat to route with. None until the person picks one.
    pub fn chosen(&self) -> Option<BoatSpec> {
        match self.pick.as_ref()? {
            BoatSpec::File(_) => self.chosen_file().map(|f| BoatSpec::File(f.to_string())),
            BoatSpec::Typical(id) => typical::by_id(id).map(|_| BoatSpec::Typical(id.clone())),
            motor @ BoatSpec::Motor { .. } => Some(motor.clone()),
        }
    }

    /// Chooses any boat: a kept file, a typical one or a motor boat.
    pub fn choose_spec(&mut self, files: &dyn Files, b: BoatSpec) -> Result<(), String> {
        let before = self.pick.replace(b);
        self.save(files).map_err(|_| {
            self.pick = before;
            text::POLAR_NOT_KEPT.to_string()
        })
    }

    /// The chosen file's place in the list, when a file is chosen.
    pub fn chosen_index(&self) -> Option<usize> {
        let Some(BoatSpec::File(f)) = &self.pick else {
            return None;
        };
        self.boats.iter().position(|e| &e.file == f)
    }

    pub fn chosen_name(&self) -> Option<&str> {
        self.chosen_index().map(|i| self.boats[i].name.as_str())
    }

    /// The copy of the chosen boat's polar in the folder.
    pub fn chosen_file(&self) -> Option<&str> {
        self.chosen_index().map(|i| self.boats[i].file.as_str())
    }

    /// What the person calls a boat.
    pub fn name_of(&self, boat: &BoatSpec) -> String {
        match boat {
            BoatSpec::File(f) => self
                .boats
                .iter()
                .find(|e| &e.file == f)
                .map_or_else(|| f.clone(), |e| e.name.clone()),
            BoatSpec::Typical(id) => {
                typical::by_id(id).map_or_else(|| id.clone(), |t| t.name.to_string())
            }
            BoatSpec::Motor { cruise_kn } => text::motor_boat(*cruise_kn),
        }
    }

    /// Keeps a copy of a picked polar and chooses it. The same name again
    /// replaces the boat. A file that is not a polar is refused and nothing
    /// is written. Returns the boat's place in the list.
    pub fn add(&mut self, files: &dyn Files, name: &str, bytes: &[u8]) -> Result<usize, String> {
        Polar::open_bytes(name, bytes).map_err(|_| text::POLAR_BAD.to_string())?;
        let at = match self.boats.iter().position(|e| e.name == name) {
            Some(i) => i,
            None => {
                let base = safe_name(name);
                let mut file = format!("polars/{base}");
                let mut n = 2;
                while self.boats.iter().any(|e| e.file == file) {
                    file = format!("polars/{n}-{base}");
                    n += 1;
                }
                self.boats.push(Entry {
                    name: name.to_string(),
                    file,
                });
                self.boats.len() - 1
            }
        };
        let file = self.boats[at].file.clone();
        let before = self.clone();
        let result = files.write(&file, bytes).and_then(|()| {
            self.pick = Some(BoatSpec::File(file.clone()));
            self.save(files)
        });
        if result.is_err() {
            *self = before;
            return Err(text::POLAR_NOT_KEPT.to_string());
        }
        Ok(at)
    }

    /// Chooses a kept file; a place past the end changes nothing.
    pub fn choose(&mut self, files: &dyn Files, i: usize) {
        if let Some(e) = self.boats.get(i) {
            let file = e.file.clone();
            let _ = self.choose_spec(files, BoatSpec::File(file));
        }
    }
}

/// A run has started. If the mark is still there at the next start, the
/// run was cut short (the app went to the background).
pub fn mark_running(files: &dyn Files) {
    let _ = files.write(RUN_FILE, b"1");
}

pub fn clear_running(files: &dyn Files) {
    let _ = files.remove(RUN_FILE);
}

pub fn was_running(files: &dyn Files) -> bool {
    files.exists(RUN_FILE)
}

/// Keeps the plan. A full disk only means it is not kept.
pub fn save_plan(files: &dyn Files, plan: &SavedPlan) {
    if let Ok(bytes) = serde_json::to_vec(plan) {
        let _ = files.write(PLAN_FILE, &bytes);
    }
}

/// The plan as it was when the app was closed.
pub fn load_plan(files: &dyn Files) -> Option<SavedPlan> {
    serde_json::from_slice(&files.read(PLAN_FILE).ok()?).ok()
}
