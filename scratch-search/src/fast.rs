// SPDX-License-Identifier: GPL-3.0-or-later
//! A cheap hasher for our own integer keys.
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default)]
pub struct Mix(u64);
impl Hasher for Mix {
    fn finish(&self) -> u64 { let x = self.0; (x ^ (x >> 32)).wrapping_mul(0xD6E8FEB86659FD93) ^ (x >> 29) }
    fn write(&mut self, b: &[u8]) { for &v in b { self.write_u64(u64::from(v)) } }
    fn write_u64(&mut self, v: u64) { self.0 = (self.0.rotate_left(23) ^ v).wrapping_mul(0x9E3779B97F4A7C15) }
    fn write_u32(&mut self, v: u32) { self.write_u64(u64::from(v)) }
    fn write_i32(&mut self, v: i32) { self.write_u64(v as u32 as u64) }
}
pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Mix>>;
