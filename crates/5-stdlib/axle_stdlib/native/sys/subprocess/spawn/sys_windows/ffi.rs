//! The Win32 surface the spawn seam calls, declared rather than taken from
//! `windows-sys`: this module family exists to stop a dependency's object
//! from being dragged into every compiled program, and adding one whose crate
//! graph the linker must walk would be the opposite of that.
//!
//! Layouts are the SDK's, field for field. A field nothing here reads is
//! still declared, because a struct's *size* is part of what
//! `CreateProcessW` is promised.

use std::os::raw::c_void;

/// A Win32 kernel object handle.
pub(super) type Handle = *mut c_void;

/// What the handle-returning calls answer when they opened nothing.
pub(super) const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

/// `STARTUPINFOW::dwFlags` — read the three standard handles from the
/// structure rather than inheriting the parent's console.
pub(super) const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
/// `CreateProcessW` flag: the environment block is UTF-16, not ANSI.
pub(super) const CREATE_UNICODE_ENVIRONMENT: u32 = 0x0000_0400;

/// `SetHandleInformation` mask: whether a child inherits this handle.
pub(super) const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;

/// `WaitForSingleObject`: wait with no deadline.
pub(super) const INFINITE: u32 = 0xFFFF_FFFF;
/// `WaitForSingleObject`: the object was signalled.
pub(super) const WAIT_OBJECT_0: u32 = 0;
/// `WaitForSingleObject`: the deadline passed and the object is still
/// unsignalled — which for a process handle is the one answer that means
/// "still running", as against the failure the other codes report.
pub(super) const WAIT_TIMEOUT: u32 = 0x0000_0102;

/// Read access, and the sharing an already-open device expects.
pub(super) const GENERIC_READ: u32 = 0x8000_0000;
/// Readers and writers may both keep using the device this opens.
pub(super) const FILE_SHARE_READ_WRITE: u32 = 0x0000_0003;
/// `OPEN_EXISTING` — the null device is there or the open fails.
pub(super) const OPEN_EXISTING: u32 = 3;

/// `SECURITY_ATTRIBUTES`.
///
/// Written and handed over, never read back — which is why the fields carry
/// the allow: their presence and their order are the contract, not their
/// use here.
#[repr(C)]
#[allow(dead_code, reason = "declared so the structure is the SDK's")]
pub(super) struct SecurityAttributes {
    pub(super) length: u32,
    pub(super) descriptor: *mut c_void,
    /// Non-zero when a child created with `bInheritHandles` receives this
    /// handle. The pipe ends the child needs are created with it set, and the
    /// parent's own ends have it cleared afterwards.
    pub(super) inherit: i32,
}

/// `STARTUPINFOW`.
///
/// Four fields are set — the flag word and the three standard handles — and
/// the rest is declared because the structure's *size*, which its own `cb`
/// field announces, is part of what `CreateProcessW` is promised.
#[repr(C)]
#[allow(dead_code, reason = "declared so the structure's size is the SDK's")]
pub(super) struct StartupInfoW {
    pub(super) cb: u32,
    pub(super) reserved: *mut u16,
    pub(super) desktop: *mut u16,
    pub(super) title: *mut u16,
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) x_size: u32,
    pub(super) y_size: u32,
    pub(super) x_count_chars: u32,
    pub(super) y_count_chars: u32,
    pub(super) fill_attribute: u32,
    pub(super) flags: u32,
    pub(super) show_window: u16,
    pub(super) cb_reserved2: u16,
    pub(super) reserved2: *mut u8,
    pub(super) std_input: Handle,
    pub(super) std_output: Handle,
    pub(super) std_error: Handle,
}

impl Default for StartupInfoW {
    fn default() -> StartupInfoW {
        StartupInfoW {
            cb: core::mem::size_of::<StartupInfoW>() as u32,
            reserved: core::ptr::null_mut(),
            desktop: core::ptr::null_mut(),
            title: core::ptr::null_mut(),
            x: 0,
            y: 0,
            x_size: 0,
            y_size: 0,
            x_count_chars: 0,
            y_count_chars: 0,
            fill_attribute: 0,
            flags: 0,
            show_window: 0,
            cb_reserved2: 0,
            reserved2: core::ptr::null_mut(),
            std_input: core::ptr::null_mut(),
            std_output: core::ptr::null_mut(),
            std_error: core::ptr::null_mut(),
        }
    }
}

/// `PROCESS_INFORMATION`. Both handles it returns are owned by the caller;
/// the thread handle is closed at once, since nothing here waits on a thread.
#[repr(C)]
#[allow(
    dead_code,
    reason = "the thread id is part of the structure the call fills"
)]
pub(super) struct ProcessInformation {
    pub(super) process: Handle,
    pub(super) thread: Handle,
    pub(super) process_id: u32,
    pub(super) thread_id: u32,
}

impl Default for ProcessInformation {
    /// A null structure for `CreateProcessW` to fill. Null and not
    /// [`INVALID_HANDLE_VALUE`]: the call overwrites both handle fields on
    /// success, and null is what the failure path must not close.
    fn default() -> ProcessInformation {
        ProcessInformation {
            process: core::ptr::null_mut(),
            thread: core::ptr::null_mut(),
            process_id: 0,
            thread_id: 0,
        }
    }
}

extern "system" {
    pub(super) fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *mut SecurityAttributes,
        thread_attributes: *mut SecurityAttributes,
        inherit_handles: i32,
        creation_flags: u32,
        environment: *mut c_void,
        current_directory: *const u16,
        startup_info: *const StartupInfoW,
        process_information: *mut ProcessInformation,
    ) -> i32;
    pub(super) fn CreatePipe(
        read: *mut Handle,
        write: *mut Handle,
        attributes: *const SecurityAttributes,
        size: u32,
    ) -> i32;
    pub(super) fn CreateFileW(
        name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security: *const SecurityAttributes,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    pub(super) fn SetHandleInformation(object: Handle, mask: u32, flags: u32) -> i32;
    pub(super) fn Sleep(milliseconds: u32);
    pub(super) fn PeekNamedPipe(
        pipe: Handle,
        buffer: *mut u8,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left_this_message: *mut u32,
    ) -> i32;
    pub(super) fn ReadFile(
        file: Handle,
        buffer: *mut u8,
        to_read: u32,
        read: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
    pub(super) fn WaitForSingleObject(object: Handle, milliseconds: u32) -> u32;
    pub(super) fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    pub(super) fn TerminateProcess(process: Handle, exit_code: u32) -> i32;
    pub(super) fn CloseHandle(object: Handle) -> i32;
    pub(super) fn GetLastError() -> u32;
    pub(super) fn GetEnvironmentStringsW() -> *mut u16;
    pub(super) fn FreeEnvironmentStringsW(block: *mut u16) -> i32;
}
