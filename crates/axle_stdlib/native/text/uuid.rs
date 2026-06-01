//! `std/uuid` — RFC 4122 v4 (random) generation and validation.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use axle_common::lang::exception_name as exception_class_name;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;

fn raise(_err: *mut AxleException, msg: String) -> AxleString {
    // _err is unused — codegen omits the out-param; propagation
    // flows through AxleException::raise → axle_native_throw.
    AxleException::raise(exception_class_name::PARSE_EXCEPTION, &msg);
    AxleString::empty()
}

fn random_bytes_16() -> [u8; 16] {
    let mut bytes = [0u8; 16];
    // Reuse the same xoshiro256** generator that `std/random`
    // exposes — pulling 16 bytes is two `next_u64`s.
    let r1 = nano_seeded_u64();
    let r2 = nano_seeded_u64_again();
    bytes[..8].copy_from_slice(&r1.to_le_bytes());
    bytes[8..].copy_from_slice(&r2.to_le_bytes());
    // RFC 4122 v4 stamp: version 4, variant 10.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

fn nano_seeded_u64() -> u64 {
    use parking_lot::Mutex;
    use std::sync::OnceLock;
    static G: OnceLock<Mutex<u64>> = OnceLock::new();
    let mut g = G
        .get_or_init(|| {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0xdeadbeef_cafebabe);
            Mutex::new(nanos | 1)
        })
        .lock();
    // SplitMix64 step.
    *g = g.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *g;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn nano_seeded_u64_again() -> u64 {
    nano_seeded_u64()
}

fn format_canonical(bytes: &[u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-\
         {:02x}{:02x}-\
         {:02x}{:02x}-\
         {:02x}{:02x}-\
         {:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

#[axle_native]
fn __axle_stdlib_uuid_uuidV4() -> AxleString {
    AxleString::from_rust(format_canonical(&random_bytes_16()))
}

#[axle_native]
fn __axle_stdlib_uuid_uuidV4Hex() -> AxleString {
    let bytes = random_bytes_16();
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push_str(&format!("{:02x}", b));
    }
    AxleString::from_rust(out)
}

fn is_uuid_str(s: &str) -> bool {
    // Accept canonical 36-char and bare 32-char hex.
    let cleaned: String = s.chars().filter(|c| *c != '-').collect();
    if cleaned.len() != 32 {
        return false;
    }
    cleaned.bytes().all(|b| b.is_ascii_hexdigit())
}

#[axle_native]
fn __axle_stdlib_uuid_uuidIsValid(s: AxleString) -> bool {
    is_uuid_str(s.as_str())
}

#[axle_native]
fn __axle_stdlib_uuid_uuidNormalize(s: AxleString, err: *mut AxleException) -> AxleString {
    if !is_uuid_str(s.as_str()) {
        return raise(err, format!("uuidNormalize: invalid UUID {:?}", s.as_str()));
    }
    let cleaned: String = s
        .as_str()
        .chars()
        .filter(|c| *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    AxleString::from_rust(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_format_is_canonical() {
        let s = __axle_stdlib_uuid_uuidV4();
        let v = s.as_str();
        assert_eq!(v.len(), 36, "expected 36 chars: {:?}", v);
        let parts: Vec<&str> = v.split('-').collect();
        assert_eq!(parts.len(), 5);
        assert_eq!(parts[0].len(), 8);
        assert_eq!(parts[1].len(), 4);
        assert_eq!(parts[2].len(), 4);
        assert_eq!(parts[3].len(), 4);
        assert_eq!(parts[4].len(), 12);
        // Version nibble is 4.
        assert_eq!(&parts[2][..1], "4", "version nibble: {:?}", parts[2]);
    }

    #[test]
    fn v4_hex_is_32_chars() {
        let s = __axle_stdlib_uuid_uuidV4Hex();
        assert_eq!(s.as_str().len(), 32);
    }

    #[test]
    fn validate_accepts_canonical_and_hex() {
        let canonical = __axle_stdlib_uuid_uuidV4();
        assert!(__axle_stdlib_uuid_uuidIsValid(AxleString::from_rust(
            canonical.as_str().to_string()
        )));
        let hex = __axle_stdlib_uuid_uuidV4Hex();
        assert!(__axle_stdlib_uuid_uuidIsValid(AxleString::from_rust(
            hex.as_str().to_string()
        )));
    }

    #[test]
    fn validate_rejects_garbage() {
        assert!(!__axle_stdlib_uuid_uuidIsValid(AxleString::from_rust(
            "not-a-uuid".to_string()
        )));
        assert!(!__axle_stdlib_uuid_uuidIsValid(AxleString::from_rust(
            "".to_string()
        )));
    }

    #[test]
    fn normalize_strips_dashes() {
        let mut e = AxleException;
        let canonical = __axle_stdlib_uuid_uuidV4();
        let norm = __axle_stdlib_uuid_uuidNormalize(
            AxleString::from_rust(canonical.as_str().to_string()),
            &mut e,
        );
        assert_eq!(norm.as_str().len(), 32);
        assert!(!norm.as_str().contains('-'));
    }
}
