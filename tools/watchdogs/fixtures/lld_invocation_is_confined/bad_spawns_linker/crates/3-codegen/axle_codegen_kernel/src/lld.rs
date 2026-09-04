//! Linker invocation — the one door.

#[allow(unsafe_code)]
mod ffi {
    unsafe extern "C" {
        pub fn axle_lld_link_coff(argc: i32) -> i32;
    }
}

/// Link, through the poison check that makes a second call safe.
pub fn link(argc: i32) -> Result<(), String> {
    // SAFETY: the shim catches every C++ exception.
    #[allow(unsafe_code)]
    let code = unsafe { ffi::axle_lld_link_coff(argc) };
    if code == 0 {
        Ok(())
    } else {
        Err("refused".to_string())
    }
}
