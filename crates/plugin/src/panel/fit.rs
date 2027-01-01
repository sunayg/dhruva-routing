// SPDX-License-Identifier: GPL-3.0-or-later
//! The host refuses a whole panel that is over one of its limits, and the
//! app then shows nothing new. Every tree goes through [`fit`] on its way
//! out: what is over is cut, and a tree within the limits is left as it is.
//! The numbers are the host's (`dhruva-plugin-protocol`, its `caps.rs`).

use crate::text;
use dhruva_plugin_sdk::prelude::*;
use std::collections::HashSet;

const NODES: usize = 2000;
const DEPTH: usize = 16;
const ID_BYTES: usize = 128;
const OFF_CHARS: usize = 80;
const HINTS: usize = 8;
const HINT_NAME_BYTES: usize = 32;
const HINT_VALUE_BYTES: usize = 64;
const NAME_CHARS: usize = 200;
const FIELD_CHARS: usize = 1000;
const ROWS: usize = 200;
const CELLS: usize = 6;
const FIELD_IDS: usize = 8;
const FACTS: usize = 500;
const COLUMNS: usize = 64;
const TABLE_ROWS: usize = 500;
const SERIES: usize = 4;
const POINTS: usize = 2000;
const OPTIONS: usize = 256;
/// A panel is at most 256 KiB as sent; what is counted here is never less
/// than that.
const ROOM: usize = 250 * 1024;
/// The last moment a panel may show.
const LAST_MS: i64 = 253_402_300_799_999;

/// `s` no longer than `max` bytes, cut between characters.
fn cut_bytes(s: &mut String, max: usize) {
    if s.len() > max {
        let end = (0..=max).rev().find(|&i| s.is_char_boundary(i));
        s.truncate(end.unwrap_or(0));
    }
}

fn cut_chars(s: &mut String, max: usize) {
    if let Some((i, _)) = s.char_indices().nth(max) {
        s.truncate(i);
    }
}

/// An id the host takes, and not one of `had`.
fn fix_id(id: &mut String, had: &mut HashSet<String>) {
    id.retain(|c| !c.is_control());
    if id.is_empty() {
        id.push('n');
    }
    cut_bytes(id, ID_BYTES);
    if had.contains(id) {
        let base = id.clone();
        for i in 2.. {
            *id = base.clone();
            cut_bytes(id, ID_BYTES - 12);
            id.push_str(&format!("~{i}"));
            if !had.contains(id) {
                break;
            }
        }
    }
    had.insert(id.clone());
}

fn time_ok(ms: i64) -> bool {
    (0..=LAST_MS).contains(&ms)
}

fn number_ok(v: f64, q: &Quantity) -> bool {
    v.is_finite() && (!matches!(q, Quantity::TimeUtc) || (0.0..=LAST_MS as f64).contains(&v))
}

fn place_ok(p: &LatLon) -> bool {
    p.lat_deg.abs() <= 90.0 && p.lon_deg.abs() <= 180.0
}

struct Fit {
    nodes: usize,
    ids: HashSet<String>,
    /// Bytes still free.
    room: usize,
}

impl Fit {
    /// Takes `n` bytes; false (and no room after) if they are not there.
    fn take(&mut self, n: usize) -> bool {
        let there = n <= self.room;
        self.room = if there { self.room - n } else { 0 };
        there
    }

    fn text(&mut self, s: &mut String) {
        cut_bytes(s, self.room.saturating_sub(3));
        self.take(s.len() + 3);
    }

    /// The first `max` of `list`, and no more than there is room for.
    fn list<T>(&mut self, list: &mut Vec<T>, max: usize, mut cost: impl FnMut(&mut T) -> usize) {
        list.truncate(max);
        list.retain_mut(|x| {
            let n = cost(x);
            self.take(n)
        });
    }

    fn node(&mut self, n: &mut Node, depth: usize) -> bool {
        if self.nodes == NODES || self.room < 64 {
            return false;
        }
        self.nodes += 1;
        fix_id(&mut n.id, &mut self.ids);
        self.take(n.id.len() + 16);
        if let Some(off) = &mut n.off {
            cut_chars(off, OFF_CHARS);
            self.text(off);
        }
        self.list(&mut n.hints, HINTS, |(name, value)| {
            cut_bytes(name, HINT_NAME_BYTES);
            cut_bytes(value, HINT_VALUE_BYTES);
            name.len() + value.len() + 4
        });
        self.kind(&mut n.kind);
        if depth == DEPTH {
            n.children.clear();
        }
        n.children.retain_mut(|c| self.node(c, depth + 1));
        true
    }

    fn cell(c: &mut Cell) -> usize {
        let ok = match c {
            Cell::Number((v, q)) => number_ok(*v, q),
            Cell::Time(ms) => time_ok(*ms),
            Cell::Age(a) => time_ok(a.since_ms),
            Cell::Position(p) => place_ok(p),
            Cell::Text(_) => true,
            Cell::FieldHere(ids) => {
                ids.truncate(FIELD_IDS);
                true
            }
        };
        if !ok {
            *c = Cell::Text(text::NONE_HERE.to_string());
        }
        match c {
            Cell::Text(t) => t.len() + 4,
            Cell::FieldHere(ids) => 4 + ids.iter().map(|i| i.len() + 3).sum::<usize>(),
            _ => 24,
        }
    }

    fn cells(list: &mut Vec<Cell>, max: usize) -> usize {
        list.truncate(max);
        list.iter_mut().map(Self::cell).sum::<usize>() + 3
    }

    fn series(&mut self, series: &mut Vec<Series>, times: (bool, bool)) {
        series.truncate(SERIES);
        let ok =
            |v: f64, time: bool| v.is_finite() && (!time || (0.0..=LAST_MS as f64).contains(&v));
        for s in series {
            self.take(16);
            self.text(&mut s.name);
            s.points.retain(|p| ok(p.0, times.0) && ok(p.1, times.1));
            self.list(&mut s.points, POINTS, |_| 16);
        }
    }

    fn kind(&mut self, kind: &mut UiKind) {
        match kind {
            UiKind::Column | UiKind::Row | UiKind::Divider => {}
            UiKind::Section(s) => self.text(s),
            UiKind::Text(t) => self.text(&mut t.text),
            UiKind::Value(v) => {
                self.text(&mut v.label);
                if !number_ok(v.number, &v.quantity) {
                    v.number = 0.0;
                }
            }
            UiKind::Facts(list) => {
                self.list(list, FACTS, |(a, b)| a.len() + b.len() + 6);
            }
            UiKind::Table(t) => {
                self.list(&mut t.columns, COLUMNS, |c| c.len() + 3);
                self.list(&mut t.rows, TABLE_ROWS, |r| {
                    r.truncate(COLUMNS);
                    r.iter().map(|c| c.len() + 3).sum::<usize>() + 3
                });
            }
            UiKind::DataTable(t) => {
                self.list(&mut t.columns, COLUMNS, |c| c.len() + 3);
                self.list(&mut t.rows, TABLE_ROWS, |r| Self::cells(r, COLUMNS));
            }
            UiKind::Chart(c) => {
                let times = (matches!(c.x, Axis::Time), false);
                self.series(&mut c.series, times);
            }
            UiKind::DataChart(c) => {
                let times = (matches!(c.x, Axis::Time), matches!(c.y, Quantity::TimeUtc));
                self.series(&mut c.series, times);
            }
            UiKind::Rows(r) => {
                self.text(&mut r.label);
                let mut had = HashSet::new();
                self.list(&mut r.rows, ROWS, |row| {
                    fix_id(&mut row.id, &mut had);
                    let value = row.value.as_mut().map_or(1, Self::cell);
                    row.id.len() + row.title.len() + 8 + Self::cells(&mut row.detail, CELLS) + value
                });
                // a pick of a row that was cut, or renamed
                if r.selected.as_ref().is_some_and(|s| !had.contains(s)) {
                    r.selected = None;
                }
            }
            UiKind::Progress(p) => {
                self.text(&mut p.text);
                p.fraction = p
                    .fraction
                    .filter(|f| f.is_finite())
                    .map(|f| f.clamp(0.0, 1.0));
            }
            UiKind::Status(s) => self.text(&mut s.text),
            UiKind::Toggle(t) => self.text(&mut t.label),
            UiKind::Choice(c) => {
                self.text(&mut c.label);
                self.list(&mut c.options, OPTIONS, |o| o.len() + 3);
                let last = c.options.len().saturating_sub(1) as u32;
                c.selected = c.selected.min(last);
            }
            UiKind::Number(n) => {
                self.text(&mut n.label);
                for v in [&mut n.value, &mut n.min, &mut n.max, &mut n.step] {
                    if !number_ok(*v, &n.quantity) {
                        *v = 0.0;
                    }
                }
            }
            UiKind::TextField(t) => {
                self.text(&mut t.label);
                cut_chars(&mut t.value, FIELD_CHARS);
                self.text(&mut t.value);
            }
            UiKind::DateTime(d) => {
                self.text(&mut d.label);
                d.utc_ms = d.utc_ms.clamp(0, LAST_MS);
            }
            UiKind::Position(p) => {
                self.text(&mut p.label);
                if let Some(name) = &mut p.name {
                    cut_chars(name, NAME_CHARS);
                    self.text(name);
                }
                p.at = p.at.filter(place_ok);
            }
            UiKind::File(f) => {
                self.text(&mut f.label);
                if let Some(name) = &mut f.name {
                    self.text(name);
                }
            }
            UiKind::Button(b) => self.text(&mut b.label),
            UiKind::Area(a) => {
                self.text(&mut a.label);
                a.at = a.at.filter(|b| {
                    let on = |lat: f64, lon: f64| {
                        place_ok(&LatLon {
                            lat_deg: lat,
                            lon_deg: lon,
                        })
                    };
                    on(b.south_deg, b.west_deg)
                        && on(b.north_deg, b.east_deg)
                        && b.south_deg <= b.north_deg
                });
            }
        }
    }
}

/// `tree` within the host's limits for a panel.
pub fn fit(mut tree: Node) -> Node {
    let mut f = Fit {
        nodes: 0,
        ids: HashSet::new(),
        room: ROOM,
    };
    f.node(&mut tree, 1);
    tree
}
