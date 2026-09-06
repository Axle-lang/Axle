//! `std/uuid` — RFC 4122 v4 (random) generation.
//!
//! Only generation stays native: it draws from the shared
//! wall-clock-seeded xoshiro256** / SplitMix64 global state. Validation
//! and normalisation are pure Axle in `axle/text/uuid.axle`.

use axle_runtime::marshal::AxleString;
use axle_runtime::os_time::{monotonic_nanos, wall_clock_millis};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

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

/// SplitMix64 state, empty until the first draw seeds it from the two clocks.
///
/// `Mutex<Option<_>>` rather than a lazily-initialised cell: the runtime's
/// mutex is `const`-constructible, so the `static` needs no first-use gate, and
/// the lock that already serialises the state's advance also serialises its
/// seeding. A `OnceLock` would add a second primitive whose initialisation is
/// an undefined `std` symbol in the object every compiled program links.
static SPLITMIX: Mutex<Option<u64>> = Mutex::new(None);

fn nano_seeded_u64() -> u64 {
    let mut slot = SPLITMIX.lock();
    let g = slot.get_or_insert_with(|| {
        // Two clocks rather than one: the wall clock differs between
        // runs and machines but only to the millisecond, the monotonic one
        // resolves nanoseconds but counts from boot. `| 1` keeps the
        // SplitMix state odd, which is what its stride assumes.
        let nanos = (wall_clock_millis() as u64)
            .wrapping_mul(1_000_000)
            .wrapping_add(monotonic_nanos() as u64);
        nanos | 1
    });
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
}
