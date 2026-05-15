//! `std/checksum` — CRC32 (IEEE 802.3) + Adler-32 (RFC 1950).
//!
//! Pure-Rust, no `crc` / `flate2` dep. Table-driven CRC32 builds
//! the 256-entry lookup once (lazy `OnceLock`) so the hot loop is
//! a single byte-XOR + table-lookup per byte.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;
use std::sync::OnceLock;

const CRC32_POLY: u32 = 0xedb88320;

fn crc32_table() -> &'static [u32; 256] {
    static T: OnceLock<[u32; 256]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    (c >> 1) ^ CRC32_POLY
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    })
}

fn crc32_update_inner(seed: u32, data: &[u8]) -> u32 {
    let table = crc32_table();
    let mut c = !seed;
    for &b in data {
        c = table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

#[axle_native]
fn __axle_stdlib_checksum_crc32(data: AxleString) -> i64 {
    crc32_update_inner(0, data.as_str().as_bytes()) as i64
}

#[axle_native]
fn __axle_stdlib_checksum_crc32Update(seed: i64, data: AxleString) -> i64 {
    crc32_update_inner(seed as u32, data.as_str().as_bytes()) as i64
}

const ADLER_MOD: u32 = 65521;

fn adler32_inner(seed: u32, data: &[u8]) -> u32 {
    // Seed semantics : 0 means "start from 1 / 0" (the RFC initial
    // a=1, b=0). Any non-zero seed is split into high/low halves.
    let (mut a, mut b) = if seed == 0 {
        (1u32, 0u32)
    } else {
        (seed & 0xffff, (seed >> 16) & 0xffff)
    };
    for &byte in data {
        a = (a + byte as u32) % ADLER_MOD;
        b = (b + a) % ADLER_MOD;
    }
    (b << 16) | a
}

#[axle_native]
fn __axle_stdlib_checksum_adler32(data: AxleString) -> i64 {
    adler32_inner(0, data.as_str().as_bytes()) as i64
}

#[axle_native]
fn __axle_stdlib_checksum_adler32Update(seed: i64, data: AxleString) -> i64 {
    adler32_inner(seed as u32, data.as_str().as_bytes()) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn crc32_known_vectors() {
        // CRC32(IEEE) of empty input is 0.
        assert_eq!(__axle_stdlib_checksum_crc32(s("")), 0);
        // CRC32 of "123456789" is 0xCBF43926 — the canonical
        // "check value" published with the algorithm.
        assert_eq!(__axle_stdlib_checksum_crc32(s("123456789")), 0xCBF43926);
    }

    #[test]
    fn crc32_streaming_matches_one_shot() {
        let one_shot = __axle_stdlib_checksum_crc32(s("hello world"));
        let h = __axle_stdlib_checksum_crc32(s("hello "));
        let extended = __axle_stdlib_checksum_crc32Update(h, s("world"));
        assert_eq!(one_shot, extended);
    }

    #[test]
    fn adler32_known_vectors() {
        // Adler-32 of empty is 1 (a=1, b=0; combined = 0x00000001).
        assert_eq!(__axle_stdlib_checksum_adler32(s("")), 1);
        // Adler-32 of "Wikipedia" is 0x11E60398.
        assert_eq!(__axle_stdlib_checksum_adler32(s("Wikipedia")), 0x11E60398);
    }
}
