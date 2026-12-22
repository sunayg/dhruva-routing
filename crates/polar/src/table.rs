// SPDX-License-Identifier: GPL-3.0-or-later
// Ported from weather_routing_pi src/Polar.cpp (`Polar::Open`, `strtok_polar`).
// Copyright (C) 2016 by Sean D'Epagnier (GPL-3.0-or-later).

//! The polar text file as a table of numbers, before any interpolation.

use crate::util::{interp_value, strtod};
use std::io::Read;

/// The most bytes a table file may have once unpacked (4 MiB). A polar is a
/// few kilobytes; this stops a packed file from filling memory.
pub const MAX_INPUT_BYTES: usize = 4 << 20;
const MAX_WIND_SPEEDS: usize = 200;
const MAX_ROWS: usize = 1000;
const MAX_LINE_BYTES: usize = 1023;
const MAX_WARNING_CHARS: usize = 512;

/// A reading error that names the file and the line, as
/// `polar.pol line 7: wind speeds must increase`. `line` is 0 when the
/// error is about the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// The name given to the reader (shown without its folder).
    pub file: String,
    pub line: usize,
    pub msg: String,
}

impl ParseError {
    pub(crate) fn new(file: &str, line: usize, msg: impl Into<String>) -> Self {
        ParseError {
            file: file.to_string(),
            line,
            msg: msg.into(),
        }
    }
}

pub(crate) fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

impl core::fmt::Display for ParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", base_name(&self.file))?;
        if self.line > 0 {
            write!(f, " line {}", self.line)?;
        }
        write!(f, ": {}", self.msg)
    }
}

impl std::error::Error for ParseError {}

/// What the table's header says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// `TWA/TWS`, `TWA\TWS` or `TWA`: rows are angles to the wind (0–180),
    /// columns are true wind speeds (kn), cells are boat speeds (kn).
    Sail,
    /// `Hs\ANGLE`: rows are wave heights (m), columns are angles off the
    /// bow (0–180), cells are speed factors.
    Wave,
    /// `Tws\ANGLE`: rows are true wind speeds (kn), columns are angles off
    /// the bow (0–180), cells are speed factors.
    Wind,
}

/// A polar file as read. `cells` hold what the file says; a blank cell is
/// NaN (a sail polar estimates those later).
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub name: String,
    pub kind: TableKind,
    /// Header values: wind speeds (sail) or angles (wave, wind tables).
    pub cols: Vec<f64>,
    /// First-column values: angles to the wind (sail), wave heights (wave)
    /// or wind speeds (wind).
    pub rows: Vec<f64>,
    cells: Vec<f64>,
    /// Things the classic reader only warns about (skipped rows, missing
    /// cells). Kept to about 512 characters in all, as the classic reader.
    pub warnings: Vec<String>,
}

/// Splits a line the way `strtok_polar` does: separators are space, `;`,
/// `,` and tab; runs of spaces count as one; two other separators in a row
/// give an empty token (a blank cell); `\r` or `\n` ends the line. The end
/// of the text also ends the line (the classic reader loses the last token
/// of a file with no final newline; this one does not).
struct Tok<'a> {
    s: &'a [u8],
    pos: usize,
    done: bool,
}

impl<'a> Tok<'a> {
    fn new(s: &'a [u8]) -> Self {
        Tok {
            s,
            pos: 0,
            done: false,
        }
    }

    fn next(&mut self) -> Option<&'a [u8]> {
        if self.done {
            return None;
        }
        let s = self.s;
        let mut start = self.pos;
        while start < s.len() && s[start] == b' ' {
            start += 1;
        }
        let mut c = start;
        while c < s.len() && !matches!(s[c], b' ' | b';' | b',' | b'\t' | b'\r' | b'\n') {
            c += 1;
        }
        if c >= s.len() || s[c] == b'\r' || s[c] == b'\n' {
            self.done = true;
            self.pos = s.len();
        } else {
            self.pos = c + 1;
        }
        Some(&s[start..c])
    }

    fn rest(&mut self) -> Vec<&'a [u8]> {
        let mut v = Vec::new();
        while let Some(t) = self.next() {
            v.push(t);
            if v.len() > 10_000 {
                break;
            }
        }
        v
    }
}

fn split_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

/// Is this token `inf`, `infinity` or `nan` (any case, optional sign)? The
/// classic `strtod` reads them as numbers; here they are an error, so a
/// hand-edited file is not silently read as 0.
fn is_inf_nan(tok: &[u8]) -> bool {
    let mut t = tok;
    while let Some((&b, rest)) = t.split_first() {
        if b.is_ascii_whitespace() || b == 0x0b {
            t = rest;
        } else {
            break;
        }
    }
    if let Some((&(b'+' | b'-'), rest)) = t.split_first() {
        t = rest;
    }
    t.len() >= 3 && (t[..3].eq_ignore_ascii_case(b"inf") || t[..3].eq_ignore_ascii_case(b"nan"))
}

fn header_kind(tok: &[u8]) -> Option<TableKind> {
    // the classic reader skips bytes above 127 at the start (a UTF-8 BOM)
    let mut t = tok;
    while let Some((&b, rest)) = t.split_first() {
        if b >= 0x80 {
            t = rest;
        } else {
            break;
        }
    }
    let is = |w: &[u8]| t.eq_ignore_ascii_case(w);
    if is(b"twa/tws") || is(b"twa\\tws") || is(b"twa") {
        Some(TableKind::Sail)
    } else if is(b"hs\\angle") || is(b"hs/angle") {
        Some(TableKind::Wave)
    } else if is(b"tws\\angle") || is(b"tws/angle") {
        Some(TableKind::Wind)
    } else {
        None
    }
}

/// A number the whole token must be (for the power tables).
fn strict_number(tok: &[u8]) -> Option<f64> {
    let s = core::str::from_utf8(tok).ok()?.trim();
    if s.is_empty() || s.starts_with(['i', 'I', 'n', 'N']) || s.contains(['x', 'X']) {
        return None;
    }
    let v: f64 = s.parse().ok()?;
    v.is_finite().then_some(v)
}

struct Warnings<'a> {
    name: &'a str,
    list: Vec<String>,
    len: usize,
}

impl Warnings<'_> {
    fn add(&mut self, line: usize, msg: &str) {
        // like the classic: stop adding once 512 characters are used
        if self.len < MAX_WARNING_CHARS {
            let m = if line > 0 {
                format!("{} line {}: {}", base_name(self.name), line, msg)
            } else {
                format!("{}: {}", base_name(self.name), msg)
            };
            self.len += m.len();
            self.list.push(m);
        }
    }
}

impl Table {
    /// Reads a table from text. See [`Table::parse_bytes`].
    pub fn parse(name: &str, text: &str) -> Result<Table, ParseError> {
        Table::parse_bytes(name, text.as_bytes())
    }

    /// Reads a table from bytes that may be packed with gzip (`1f 8b`) or
    /// bzip2 (`BZh`); the kind is told from the first bytes, not the name.
    pub fn open_bytes(name: &str, bytes: &[u8]) -> Result<Table, ParseError> {
        let data = unpack(name, bytes)?;
        Table::parse_bytes(name, &data)
    }

    /// Reads a table from plain bytes, as `Polar::Open` reads a file:
    ///
    /// - line 1 may be a description; the header must then be line 2;
    /// - the header starts `TWA/TWS`, `TWA\TWS` or `TWA` (sail polar),
    ///   `Hs\ANGLE` (wave table) or `Tws\ANGLE` (wind table), in any case;
    /// - wind speeds (or angles) increase along the header;
    /// - sail rows with an angle outside 0–180, or not above the one before,
    ///   are skipped with a warning; a blank cell is estimated later; the
    ///   first `0` cell is read as blank and warns (as the classic does),
    ///   later `0` cells are zero; speeds under 0.05 become 0;
    /// - the tables of power profiles are strict: every cell is a number
    ///   0 or more, and rows increase.
    pub fn parse_bytes(name: &str, data: &[u8]) -> Result<Table, ParseError> {
        if data.len() > MAX_INPUT_BYTES {
            return Err(ParseError::new(name, 0, "file too big"));
        }
        let lines = split_lines(data);
        let err = |line: usize, msg: &str| ParseError::new(name, line, msg);
        // The classic reads through a 1024-byte buffer and would split a
        // longer line into a bogus row; here it is refused.
        if let Some(i) = lines.iter().position(|l| l.len() > MAX_LINE_BYTES) {
            return Err(err(i + 1, "line too long"));
        }
        let mut warn = Warnings {
            name,
            list: Vec::new(),
            len: 0,
        };

        // The first line may describe the boat; the header is line 1 or 2.
        let mut linenum = 0usize;
        let mut idx = 0usize;
        let (kind, mut htok) = loop {
            let Some(line) = lines.get(idx) else {
                return Err(err(linenum, "failed to read"));
            };
            idx += 1;
            linenum += 1;
            let mut tok = Tok::new(line);
            let first = tok.next().unwrap_or(b"");
            if let Some(k) = header_kind(first) {
                break (k, tok);
            }
            if linenum == 2 {
                return Err(err(2, "unrecognized format"));
            }
        };
        let header_line = linenum;

        let mut cols: Vec<f64> = Vec::new();
        let mut rows: Vec<f64> = Vec::new();
        let mut cells: Vec<f64> = Vec::new();

        if kind == TableKind::Sail {
            let mut last = -1.0;
            while let Some(t) = htok.next() {
                if is_inf_nan(t) {
                    return Err(err(header_line, "not a number"));
                }
                let speed = strtod(t);
                if speed > last {
                    cols.push(speed);
                } else {
                    return Err(err(header_line, "wind speeds must increase"));
                }
                if cols.len() > MAX_WIND_SPEEDS {
                    return Err(err(header_line, "too many wind speeds"));
                }
                last = speed;
            }
            if cols.is_empty() {
                return Err(err(header_line, "no wind speeds"));
            }

            let mut last_w = -1.0;
            let mut warn_zeros = false;
            for line in &lines[idx..] {
                linenum += 1;
                let mut tok = Tok::new(line);
                let first = tok.next().unwrap_or(b"");
                // A blank line right after the header is a row at 0°, as in
                // the classic (strtod("") is 0); later blank lines are skipped.
                if first.is_empty() && tok.done && !rows.is_empty() {
                    continue; // blank line
                }
                if is_inf_nan(first) {
                    return Err(err(linenum, "not a number"));
                }
                let w = strtod(first);
                if !(0.0..=180.0).contains(&w) {
                    warn.add(linenum, "wind direction out of range");
                    continue;
                }
                if w <= last_w {
                    warn.add(linenum, "wind direction out of order");
                    continue;
                }
                if rows.len() >= MAX_ROWS {
                    return Err(err(linenum, "too many angles"));
                }
                rows.push(w);
                last_w = w;
                for _ in 0..cols.len() {
                    let mut s = f64::NAN;
                    match tok.next() {
                        Some(t) => {
                            if t == b"0" && !warn_zeros {
                                warn.add(
                                    linenum,
                                    "0 values found in polar; these cells are estimated. \
                                     Leave a cell blank to have it estimated; \
                                     write 0.0 to say the boat cannot sail there",
                                );
                                warn_zeros = true;
                            } else if !t.is_empty() {
                                if is_inf_nan(t) {
                                    return Err(err(linenum, "not a number"));
                                }
                                s = strtod(t);
                                if s < 0.05 {
                                    s = 0.0;
                                }
                            }
                        }
                        None => warn.add(linenum, "too few measurements"),
                    }
                    cells.push(s);
                }
                if tok.next().is_some() {
                    warn.add(linenum, "too many measurements");
                }
            }
            if rows.is_empty() {
                return Err(err(0, "no angles in table"));
            }
        } else {
            let (row_name, max_rows) = match kind {
                TableKind::Wave => ("wave heights", 200),
                _ => ("wind speeds", 200),
            };
            let mut toks = htok.rest();
            while toks.last().is_some_and(|t| t.is_empty()) {
                toks.pop();
            }
            for t in toks {
                let a = strict_number(t).ok_or_else(|| err(header_line, "not a number"))?;
                if !(0.0..=180.0).contains(&a) {
                    return Err(err(header_line, "angles must be between 0 and 180"));
                }
                if cols.last().is_some_and(|&l| a <= l) {
                    return Err(err(header_line, "angles must increase"));
                }
                if cols.len() >= MAX_WIND_SPEEDS {
                    return Err(err(header_line, "too many angles"));
                }
                cols.push(a);
            }
            if cols.is_empty() {
                return Err(err(header_line, "no angles"));
            }
            for line in &lines[idx..] {
                linenum += 1;
                let mut toks = Tok::new(line).rest();
                while toks.last().is_some_and(|t| t.is_empty()) {
                    toks.pop();
                }
                if toks.is_empty() {
                    continue;
                }
                let r = strict_number(toks[0]).ok_or_else(|| err(linenum, "not a number"))?;
                if r < 0.0 {
                    return Err(err(linenum, &format!("{row_name} must be 0 or more")));
                }
                if rows.last().is_some_and(|&l| r <= l) {
                    return Err(err(linenum, &format!("{row_name} must increase")));
                }
                if rows.len() >= max_rows {
                    return Err(err(linenum, &format!("too many {row_name}")));
                }
                if toks.len() - 1 < cols.len() {
                    return Err(err(linenum, "too few values"));
                }
                if toks.len() - 1 > cols.len() {
                    return Err(err(linenum, "too many values"));
                }
                let mut vals = Vec::with_capacity(cols.len());
                for t in &toks[1..] {
                    let v = strict_number(t).ok_or_else(|| err(linenum, "not a number"))?;
                    if v < 0.0 {
                        return Err(err(linenum, "factors must be 0 or more"));
                    }
                    vals.push(v);
                }
                rows.push(r);
                cells.extend(vals);
            }
            if rows.is_empty() {
                return Err(err(0, &format!("no {row_name} in table")));
            }
        }

        Ok(Table {
            name: name.to_string(),
            kind,
            cols,
            rows,
            cells,
            warnings: warn.list,
        })
    }

    /// The cell at `row` and `col`, NaN if blank or outside the table.
    pub fn cell(&self, row: usize, col: usize) -> f64 {
        if col >= self.cols.len() || row >= self.rows.len() {
            return f64::NAN;
        }
        self.cells
            .get(row * self.cols.len() + col)
            .copied()
            .unwrap_or(f64::NAN)
    }

    /// Bilinear interpolation in a wave or wind table (the factor at this
    /// row value and column value).
    ///
    /// - Past the last row: `None` (the boat may not go).
    /// - Before the first row, or outside the first and last column: the
    ///   edge is used.
    /// - Not a number, or a blank cell on the way: `None`.
    pub fn interpolate(&self, row_value: f64, col_value: f64) -> Option<f64> {
        if !row_value.is_finite() || !col_value.is_finite() {
            return None;
        }
        let (nr, nc) = (self.rows.len(), self.cols.len());
        if nr == 0 || nc == 0 || row_value > self.rows[nr - 1] {
            return None;
        }
        let (r0, r1) = bracket(&self.rows, row_value);
        let (c0, c1) = bracket(&self.cols, col_value);
        let at_row = |r: usize| {
            interp_value(
                col_value.clamp(self.cols[0], self.cols[nc - 1]),
                self.cols[c0],
                self.cols[c1],
                self.cell(r, c0),
                self.cell(r, c1),
            )
        };
        let rv = row_value.max(self.rows[0]);
        let v = interp_value(rv, self.rows[r0], self.rows[r1], at_row(r0), at_row(r1));
        v.is_finite().then_some(v)
    }
}

/// The two neighbouring entries of an increasing list around `v`
/// (the same entry twice at either end).
fn bracket(list: &[f64], v: f64) -> (usize, usize) {
    let n = list.len();
    if v <= list[0] {
        return (0, 0);
    }
    if v >= list[n - 1] {
        return (n - 1, n - 1);
    }
    let mut i = 0;
    while i + 1 < n - 1 && list[i + 1] <= v {
        i += 1;
    }
    (i, i + 1)
}

/// Unpacks gzip or bzip2 input; other input is returned as is.
fn unpack(name: &str, bytes: &[u8]) -> Result<Vec<u8>, ParseError> {
    let limit = MAX_INPUT_BYTES as u64 + 1;
    let mut out = Vec::new();
    let res = if bytes.starts_with(&[0x1f, 0x8b]) {
        flate2::read::MultiGzDecoder::new(bytes)
            .take(limit)
            .read_to_end(&mut out)
    } else if bytes.starts_with(b"BZh") {
        bzip2::read::MultiBzDecoder::new(bytes)
            .take(limit)
            .read_to_end(&mut out)
    } else {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(ParseError::new(name, 0, "file too big"));
        }
        return Ok(bytes.to_vec());
    };
    match res {
        Ok(_) if out.len() > MAX_INPUT_BYTES => Err(ParseError::new(
            name,
            0,
            "file too big once unpacked (over 4 MiB)",
        )),
        Ok(_) => Ok(out),
        Err(e) => Err(ParseError::new(
            name,
            0,
            format!("cannot unpack the file: {e}"),
        )),
    }
}
