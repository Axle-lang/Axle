//! Stage 2 — a second caller that reaches the shim on its own.

unsafe extern "C" {
    fn axle_lld_link_coff(argc: i32) -> i32;
}

/// Skips the door, and with it the poison flag.
pub fn link_fast(argc: i32) -> i32 {
    #[allow(unsafe_code)]
    unsafe {
        axle_lld_link_coff(argc)
    }
}
