// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from dhruva-nav libs/dhruva-grib/tests/common/mod.rs (rev 80670ede).

//! A small GRIB2 encoder for tests: simple packing, templates 4.0 and 4.8,
//! regular lat/lon grids. Reference time is 2026-12-21 00:00 UTC.

#![allow(dead_code)]

/// Reference time of every message built here, in ms since 1970.
pub const REF_MS: i64 = 1_797_811_200_000;
pub const HOUR_MS: i64 = 3_600_000;

#[derive(Clone)]
pub struct Msg {
    pub centre: u16,
    pub discipline: u8,
    pub category: u8,
    pub number: u8,
    /// Level type and value (scale 0).
    pub level: (u8, u32),
    /// Forecast hour; for an interval the hour where it starts.
    pub hour: u32,
    /// End of an accumulation interval, in forecast hours (template 4.8).
    pub interval_end: Option<u32>,
    pub ni: u32,
    pub nj: u32,
    pub lat1: f64,
    pub lon1: f64,
    pub lat2: f64,
    pub lon2: f64,
    pub step: f64,
    pub scan: u8,
    pub grid_template: u16,
    /// Section 5 template: 0 (simple) or another number (data is junk).
    pub packing: u16,
    pub values: Vec<f32>,
    /// Statistical process of template 4.8 (code table 4.10): 0 average,
    /// 1 accumulation.
    pub stat: u8,
    /// A constant field (nbits = 0) that claims all `ni * nj` points while
    /// the file stays a few hundred bytes. `values` is ignored.
    pub constant: Option<f32>,
}

impl Msg {
    /// A 10 m wind-style field on a 3 x 2 grid, 50-49 N, 10-8 W.
    pub fn new(d: u8, c: u8, n: u8, hour: u32, values: Vec<f32>) -> Msg {
        Msg {
            centre: 7,
            discipline: d,
            category: c,
            number: n,
            level: (103, 10),
            hour,
            interval_end: None,
            ni: 3,
            nj: 2,
            lat1: 49.0,
            lon1: -10.0,
            lat2: 50.0,
            lon2: -8.0,
            step: 1.0,
            scan: 0x40,
            grid_template: 0,
            packing: 0,
            values,
            stat: 0,
            constant: None,
        }
    }
    pub fn u(hour: u32, values: Vec<f32>) -> Msg {
        Msg::new(0, 2, 2, hour, values)
    }
    pub fn v(hour: u32, values: Vec<f32>) -> Msg {
        Msg::new(0, 2, 3, hour, values)
    }
    pub fn at_level(mut self, kind: u8, value: u32) -> Msg {
        self.level = (kind, value);
        self
    }
    pub fn grid(mut self, ni: u32, nj: u32, lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Msg {
        self.ni = ni;
        self.nj = nj;
        self.lat1 = lat1;
        self.lon1 = lon1;
        self.lat2 = lat2;
        self.lon2 = lon2;
        self.step = if ni > 1 {
            (lon2 - lon1) / f64::from(ni - 1)
        } else {
            1.0
        };
        self
    }
    pub fn scan(mut self, scan: u8) -> Msg {
        self.scan = scan;
        self
    }
    /// An accumulation from forecast hour `from` to hour `to`.
    pub fn interval(mut self, from: u32, to: u32) -> Msg {
        self.hour = from;
        self.interval_end = Some(to);
        self
    }
    pub fn stat(mut self, stat: u8) -> Msg {
        self.stat = stat;
        self
    }
    pub fn centre(mut self, centre: u16) -> Msg {
        self.centre = centre;
        self
    }
    /// A constant field over the whole grid, stored with nbits = 0.
    pub fn constant(mut self, v: f32) -> Msg {
        self.constant = Some(v);
        self
    }
    pub fn build(&self) -> Vec<u8> {
        grib2(self)
    }
}

fn sec(num: u8, body: &[u8]) -> Vec<u8> {
    let mut s = ((body.len() + 5) as u32).to_be_bytes().to_vec();
    s.push(num);
    s.extend_from_slice(body);
    s
}

/// GRIB2 signed integers are sign and magnitude.
fn sm32(v: i64) -> [u8; 4] {
    let mag = u32::try_from(v.unsigned_abs()).unwrap();
    (if v < 0 { mag | 0x8000_0000 } else { mag }).to_be_bytes()
}

fn micro(deg: f64) -> i64 {
    (deg * 1e6).round() as i64
}

/// Date and time of the reference time plus `hours`: year, month, day, hour.
fn time_after(hours: u32) -> (u16, u8, u8, u8) {
    let day = 21 + hours / 24;
    assert!(day <= 31, "tests stay inside December");
    (2026, 12, day as u8, (hours % 24) as u8)
}

pub fn grib2(m: &Msg) -> Vec<u8> {
    let mut s1 = vec![0u8; 16];
    s1[0..2].copy_from_slice(&m.centre.to_be_bytes());
    s1[7..9].copy_from_slice(&2026u16.to_be_bytes());
    s1[9..14].copy_from_slice(&[12, 21, 0, 0, 0]);

    let mut s3 = vec![0u8; 67];
    s3[7..9].copy_from_slice(&m.grid_template.to_be_bytes());
    s3[25..29].copy_from_slice(&m.ni.to_be_bytes());
    s3[29..33].copy_from_slice(&m.nj.to_be_bytes());
    s3[41..45].copy_from_slice(&sm32(micro(m.lat1)));
    s3[45..49].copy_from_slice(&sm32(micro(m.lon1)));
    s3[50..54].copy_from_slice(&sm32(micro(m.lat2)));
    s3[54..58].copy_from_slice(&sm32(micro(m.lon2)));
    s3[58..62].copy_from_slice(&sm32(micro(m.step)));
    s3[62..66].copy_from_slice(&sm32(micro(m.step)));
    s3[66] = m.scan;

    let len4 = if m.interval_end.is_some() { 53 } else { 29 };
    let mut s4 = vec![0u8; len4];
    let template: u16 = if m.interval_end.is_some() { 8 } else { 0 };
    s4[2..4].copy_from_slice(&template.to_be_bytes());
    s4[4] = m.category;
    s4[5] = m.number;
    s4[12] = 1; // hours
    s4[13..17].copy_from_slice(&m.hour.to_be_bytes());
    s4[17] = m.level.0;
    s4[19..23].copy_from_slice(&m.level.1.to_be_bytes());
    if let Some(end) = m.interval_end {
        let (y, mo, d, h) = time_after(end);
        s4[29..31].copy_from_slice(&y.to_be_bytes());
        s4[31..35].copy_from_slice(&[mo, d, h, 0]);
        s4[35] = 0;
        s4[36] = 1; // one time range
        s4[41] = m.stat; // octet 47: statistical process
    }

    // Simple packing: Y = (R + X) / 10^2, X in 16 bits.
    let present: Vec<f32> = if m.constant.is_some() {
        Vec::new()
    } else {
        m.values.iter().copied().filter(|v| !v.is_nan()).collect()
    };
    let r = present.iter().copied().fold(f32::INFINITY, f32::min);
    let r = m.constant.unwrap_or(if r.is_finite() { r } else { 0.0 });
    let mut data = Vec::new();
    for &v in &present {
        let x = ((f64::from(v) - f64::from(r)) * 100.0).round();
        assert!((0.0..65536.0).contains(&x), "test value out of range");
        data.extend_from_slice(&(x as u16).to_be_bytes());
    }
    // R is stored scaled by 10^D too: Y = (R + X*2^E) / 10^D.
    let r_stored = r * 100.0;
    let npoints = if m.constant.is_some() {
        m.ni * m.nj
    } else {
        present.len() as u32
    };
    let mut s5 = npoints.to_be_bytes().to_vec();
    s5.extend_from_slice(&m.packing.to_be_bytes());
    s5.extend_from_slice(&r_stored.to_be_bytes());
    s5.extend_from_slice(&[0, 0]); // E = 0
    s5.extend_from_slice(&[0, 2]); // D = 2
    s5.push(if m.constant.is_some() { 0 } else { 16 });
    s5.push(0);

    let s6 = if m.constant.is_some() || present.len() == m.values.len() {
        sec(6, &[255])
    } else {
        let mut bits = vec![0u8; m.values.len().div_ceil(8)];
        for (i, v) in m.values.iter().enumerate() {
            if !v.is_nan() {
                bits[i / 8] |= 0x80 >> (i % 8);
            }
        }
        let mut b = vec![0];
        b.extend(bits);
        sec(6, &b)
    };

    let mut body = Vec::new();
    for s in [
        sec(1, &s1),
        sec(3, &s3),
        sec(4, &s4),
        sec(5, &s5),
        s6,
        sec(7, &data),
    ] {
        body.extend_from_slice(&s);
    }
    let total = 16 + body.len() + 4;
    let mut out = b"GRIB\0\0".to_vec();
    out.push(m.discipline);
    out.push(2);
    out.extend_from_slice(&(total as u64).to_be_bytes());
    out.extend_from_slice(&body);
    out.extend_from_slice(b"7777");
    out
}

pub fn file(msgs: &[Msg]) -> Vec<u8> {
    msgs.iter().flat_map(grib2).collect()
}
