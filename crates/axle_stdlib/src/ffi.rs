//! FFI (Foreign Function Interface) exports for LLVM codegen.
//!
//! Provides C-compatible exports (`extern "C"`) for Rust stdlib functions.
//! Convention: `__axle_stdlib_{module}_{function}`
//!
//! Example: `File::read_all()` → `__axle_stdlib_io_file_read_all()`

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_long, c_void};

// ============ std/io ============

/// Check if file exists
#[no_mangle]
pub extern "C" fn __axle_stdlib_io_file_exists(path_ptr: *const c_char) -> c_int {
    if path_ptr.is_null() {
        return 0;
    }
    let path = unsafe { CStr::from_ptr(path_ptr).to_string_lossy() };
    crate::io::File::new(path.as_ref()).exists() as c_int
}

/// Get file size in bytes
#[no_mangle]
pub extern "C" fn __axle_stdlib_io_file_length(path_ptr: *const c_char) -> c_long {
    if path_ptr.is_null() {
        return -1;
    }
    let path = unsafe { CStr::from_ptr(path_ptr).to_string_lossy() };
    crate::io::File::new(path.as_ref()).len().unwrap_or(0) as c_long
}

/// Read entire file as string (heap-allocated, must be freed)
#[no_mangle]
pub extern "C" fn __axle_stdlib_io_file_read_all(path_ptr: *const c_char) -> *mut c_char {
    if path_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let path = unsafe { CStr::from_ptr(path_ptr).to_string_lossy() };
    match crate::io::File::new(path.as_ref()).read_all() {
        Ok(content) => CString::new(content)
            .map(|s| s.into_raw())
            .unwrap_or_else(|_| std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Write content to file
#[no_mangle]
pub extern "C" fn __axle_stdlib_io_file_write_all(
    path_ptr: *const c_char,
    content_ptr: *const c_char,
) -> c_int {
    if path_ptr.is_null() || content_ptr.is_null() {
        return -1;
    }
    let path = unsafe { CStr::from_ptr(path_ptr).to_string_lossy() };
    let content = unsafe { CStr::from_ptr(content_ptr).to_string_lossy() };
    crate::io::File::new(path.as_ref())
        .write_all(content.as_ref())
        .map(|_| 0)
        .unwrap_or(-1)
}

/// Delete file
#[no_mangle]
pub extern "C" fn __axle_stdlib_io_file_delete(path_ptr: *const c_char) -> c_int {
    if path_ptr.is_null() {
        return -1;
    }
    let path = unsafe { CStr::from_ptr(path_ptr).to_string_lossy() };
    crate::io::File::new(path.as_ref())
        .delete()
        .map(|_| 0)
        .unwrap_or(-1)
}

// ============ std/net ============

/// HTTP GET request
#[no_mangle]
pub extern "C" fn __axle_stdlib_net_http_get(url_ptr: *const c_char) -> *mut c_char {
    if url_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let url = unsafe { CStr::from_ptr(url_ptr).to_string_lossy() };
    match crate::net::HttpClient::get(&url) {
        Ok(response) => CString::new(response)
            .map(|s| s.into_raw())
            .unwrap_or_else(|_| std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// HTTP POST request
#[no_mangle]
pub extern "C" fn __axle_stdlib_net_http_post(
    url_ptr: *const c_char,
    body_ptr: *const c_char,
) -> *mut c_char {
    if url_ptr.is_null() || body_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let url = unsafe { CStr::from_ptr(url_ptr).to_string_lossy() };
    let body = unsafe { CStr::from_ptr(body_ptr).to_string_lossy() };
    match crate::net::HttpClient::post(&url, &body) {
        Ok(response) => CString::new(response)
            .map(|s| s.into_raw())
            .unwrap_or_else(|_| std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// HTTP PUT request
#[no_mangle]
pub extern "C" fn __axle_stdlib_net_http_put(
    url_ptr: *const c_char,
    body_ptr: *const c_char,
) -> *mut c_char {
    if url_ptr.is_null() || body_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let url = unsafe { CStr::from_ptr(url_ptr).to_string_lossy() };
    let body = unsafe { CStr::from_ptr(body_ptr).to_string_lossy() };
    match crate::net::HttpClient::put(&url, &body) {
        Ok(response) => CString::new(response)
            .map(|s| s.into_raw())
            .unwrap_or_else(|_| std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// HTTP DELETE request
#[no_mangle]
pub extern "C" fn __axle_stdlib_net_http_delete(url_ptr: *const c_char) -> *mut c_char {
    if url_ptr.is_null() {
        return std::ptr::null_mut();
    }
    let url = unsafe { CStr::from_ptr(url_ptr).to_string_lossy() };
    match crate::net::HttpClient::delete(&url) {
        Ok(response) => CString::new(response)
            .map(|s| s.into_raw())
            .unwrap_or_else(|_| std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

// ============ std/concurrent ============

/// Create atomic integer
#[no_mangle]
pub extern "C" fn __axle_stdlib_concurrent_atomic_integer_new(initial: c_int) -> *mut c_void {
    Box::into_raw(Box::new(crate::concurrent::AtomicInteger::new(initial))) as *mut c_void
}

/// Get atomic integer value
#[no_mangle]
pub extern "C" fn __axle_stdlib_concurrent_atomic_integer_get(ptr: *mut c_void) -> c_int {
    if ptr.is_null() {
        return 0;
    }
    let atomic = unsafe { &*(ptr as *const crate::concurrent::AtomicInteger) };
    atomic.get()
}

/// Set atomic integer value
#[no_mangle]
pub extern "C" fn __axle_stdlib_concurrent_atomic_integer_set(
    ptr: *mut c_void,
    value: c_int,
) {
    if ptr.is_null() {
        return;
    }
    let atomic = unsafe { &*(ptr as *const crate::concurrent::AtomicInteger) };
    atomic.set(value);
}

/// Increment atomic integer
#[no_mangle]
pub extern "C" fn __axle_stdlib_concurrent_atomic_integer_increment(ptr: *mut c_void) -> c_int {
    if ptr.is_null() {
        return 0;
    }
    let atomic = unsafe { &*(ptr as *const crate::concurrent::AtomicInteger) };
    atomic.increment()
}

/// Decrement atomic integer
#[no_mangle]
pub extern "C" fn __axle_stdlib_concurrent_atomic_integer_decrement(ptr: *mut c_void) -> c_int {
    if ptr.is_null() {
        return 0;
    }
    let atomic = unsafe { &*(ptr as *const crate::concurrent::AtomicInteger) };
    atomic.decrement()
}
