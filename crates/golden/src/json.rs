// SPDX-License-Identifier: GPL-3.0-or-later
//! A small JSON reader for the scenarios and the reference outputs (the
//! engine crate has no JSON dependency). It panics on malformed text: the
//! files are ours. Numbers are read with `str::parse::<f64>`, which rounds
//! correctly, so `%.17g` output reads back to the same double.

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    pub fn get(&self, key: &str) -> &J {
        static NULL: J = J::Null;
        match self {
            J::Obj(v) => v.iter().find(|(k, _)| k == key).map_or(&NULL, |(_, v)| v),
            _ => &NULL,
        }
    }
    pub fn num(&self) -> Option<f64> {
        match self {
            J::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn f(&self, key: &str) -> f64 {
        self.get(key).num().unwrap_or(f64::NAN)
    }
    pub fn str(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => "",
        }
    }
    pub fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => &[],
        }
    }
    pub fn bool_or(&self, d: bool) -> bool {
        match self {
            J::Bool(b) => *b,
            _ => d,
        }
    }
    pub fn has(&self, key: &str) -> bool {
        !matches!(self.get(key), J::Null)
            || matches!(self, J::Obj(v) if v.iter().any(|(k, _)| k == key))
    }
}

pub fn parse(text: &str) -> J {
    let b = text.as_bytes();
    let mut i = 0;
    let v = value(b, &mut i);
    ws(b, &mut i);
    assert_eq!(i, b.len(), "trailing text in JSON");
    v
}

fn ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn value(b: &[u8], i: &mut usize) -> J {
    ws(b, i);
    match b[*i] {
        b'{' => {
            *i += 1;
            let mut out = Vec::new();
            loop {
                ws(b, i);
                if b[*i] == b'}' {
                    *i += 1;
                    return J::Obj(out);
                }
                if b[*i] == b',' {
                    *i += 1;
                    continue;
                }
                let k = match value(b, i) {
                    J::Str(s) => s,
                    other => panic!("key {other:?}"),
                };
                ws(b, i);
                assert_eq!(b[*i], b':');
                *i += 1;
                out.push((k, value(b, i)));
            }
        }
        b'[' => {
            *i += 1;
            let mut out = Vec::new();
            loop {
                ws(b, i);
                if b[*i] == b']' {
                    *i += 1;
                    return J::Arr(out);
                }
                if b[*i] == b',' {
                    *i += 1;
                    continue;
                }
                out.push(value(b, i));
            }
        }
        b'"' => {
            *i += 1;
            let s = *i;
            while b[*i] != b'"' {
                if b[*i] == b'\\' {
                    *i += 1;
                }
                *i += 1;
            }
            let t = String::from_utf8_lossy(&b[s..*i]).into_owned();
            *i += 1;
            J::Str(t)
        }
        b't' => {
            *i += 4;
            J::Bool(true)
        }
        b'f' => {
            *i += 5;
            J::Bool(false)
        }
        b'n' => {
            *i += 4;
            J::Null
        }
        _ => {
            let s = *i;
            while *i < b.len() && matches!(b[*i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                *i += 1;
            }
            J::Num(
                std::str::from_utf8(&b[s..*i])
                    .unwrap()
                    .parse()
                    .unwrap_or_else(|_| panic!("number at {s}")),
            )
        }
    }
}
