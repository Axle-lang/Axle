//! `std/path` — Path handle FFI.
//!
//! Backing store : `parking_lot::Mutex<PathBuf>` registered with
//! `crate::native::handles`. Each navigation method allocates a
//! new handle so the receiver stays immutable.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use crate::native::handles;
use axle_runtime::marshal::{AxleException, AxleString};
use axle_stdlib_macros::axle_native;
use parking_lot::Mutex;
use std::path::PathBuf;

type PathHandle = Mutex<PathBuf>;

fn raise_io(_err: *mut AxleException, msg: &str) -> bool {
    // `_err` is unused: codegen does not push the out-pointer at
    // the call site, so the value is garbage (often null) on entry.
    // The constructor handles propagation through `axle_native_throw`
    // — see `axle_runtime::marshal::raise`. Returning `false` keeps
    // the boolean-success contract for the writeText / readText
    // family.
    AxleException::io_exception(msg);
    false
}

/// Convenience — wrap a `PathBuf` in a fresh handle.
fn register(p: PathBuf) -> i64 {
    handles::register::<PathHandle>(Mutex::new(p))
}

/// Zero-arg synthetic constructor — required by sema's static
/// dispatch path (`Path.cwd()` etc. allocates a zero-state instance
/// before invoking the actual factory). The handle returned here
/// is a sentinel that no Path FFI method ever dereferences; only
/// the `from` / `cwd` / `exe` factories produce a real, usable
/// handle.
#[axle_native]
fn __axle_stdlib_path_Path_new() -> i64 {
    0
}

/// Static-style factory — build a `Path` from a string literal.
#[axle_native]
fn __axle_stdlib_path_Path_from(_handle: i64, s: AxleString) -> i64 {
    register(PathBuf::from(s.as_str()))
}

/// Static-style factory — current working directory. Falls back
/// to an empty `PathBuf` if the OS query fails.
#[axle_native]
fn __axle_stdlib_path_Path_cwd(_handle: i64) -> i64 {
    let path = std::env::current_dir().unwrap_or_default();
    register(path)
}

/// Static-style factory — path of the currently running
/// executable. Falls back to an empty `PathBuf` if the OS
/// refuses to disclose the path.
#[axle_native]
fn __axle_stdlib_path_Path_exe(_handle: i64) -> i64 {
    let path = std::env::current_exe().unwrap_or_default();
    register(path)
}

#[axle_native]
fn __axle_stdlib_path_Path_parent(handle: i64) -> i64 {
    handles::with::<PathHandle, i64>(handle, |p| {
        let parent = p.lock().parent().map(PathBuf::from).unwrap_or_default();
        register(parent)
    })
    .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_path_Path_join(handle: i64, part: AxleString) -> i64 {
    handles::with::<PathHandle, i64>(handle, |p| {
        let joined = p.lock().join(part.as_str());
        register(joined)
    })
    .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_path_Path_fileName(handle: i64) -> AxleString {
    let s = handles::with::<PathHandle, String>(handle, |p| {
        p.lock()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
    .unwrap_or_default();
    AxleString::from_rust(s)
}

#[axle_native]
fn __axle_stdlib_path_Path_extension(handle: i64) -> AxleString {
    let s = handles::with::<PathHandle, String>(handle, |p| {
        p.lock()
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default()
    })
    .unwrap_or_default();
    AxleString::from_rust(s)
}

#[axle_native]
fn __axle_stdlib_path_Path_isAbsolute(handle: i64) -> bool {
    handles::with_locked::<PathBuf, bool>(handle, false, |p| p.is_absolute())
}

#[axle_native]
fn __axle_stdlib_path_Path_toString(handle: i64) -> AxleString {
    handles::with_string::<PathHandle>(handle, |p| p.lock().to_string_lossy().into_owned())
}

#[axle_native]
fn __axle_stdlib_path_Path_exists(handle: i64) -> bool {
    handles::with_locked::<PathBuf, bool>(handle, false, |p| p.exists())
}

#[axle_native]
fn __axle_stdlib_path_Path_isFile(handle: i64) -> bool {
    handles::with_locked::<PathBuf, bool>(handle, false, |p| p.is_file())
}

#[axle_native]
fn __axle_stdlib_path_Path_isDirectory(handle: i64) -> bool {
    handles::with_locked::<PathBuf, bool>(handle, false, |p| p.is_dir())
}

#[axle_native]
fn __axle_stdlib_path_Path_readText(handle: i64, err: *mut AxleException) -> AxleString {
    let result = handles::with::<PathHandle, std::io::Result<String>>(handle, |p| {
        std::fs::read_to_string(&*p.lock())
    });
    match result.and_then(|r| r.ok()) {
        Some(s) => AxleString::from_rust(s),
        None => {
            raise_io(err, "Path.readText failed");
            AxleString::empty()
        }
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_writeText(
    handle: i64,
    content: AxleString,
    err: *mut AxleException,
) -> bool {
    let result = handles::with::<PathHandle, std::io::Result<()>>(handle, |p| {
        std::fs::write(&*p.lock(), content.as_str())
    });
    match result {
        Some(Ok(())) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.writeText: {}", e)),
        None => raise_io(err, "Path.writeText: invalid handle"),
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_appendText(
    handle: i64,
    content: AxleString,
    err: *mut AxleException,
) -> bool {
    use std::io::Write;
    let result = handles::with::<PathHandle, std::io::Result<()>>(handle, |p| {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&*p.lock())?;
        f.write_all(content.as_str().as_bytes())
    });
    match result {
        Some(Ok(())) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.appendText: {}", e)),
        None => raise_io(err, "Path.appendText: invalid handle"),
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_delete(handle: i64, err: *mut AxleException) -> bool {
    let result = handles::with::<PathHandle, std::io::Result<()>>(handle, |p| {
        let path = p.lock();
        if path.is_dir() {
            std::fs::remove_dir_all(&*path)
        } else {
            std::fs::remove_file(&*path)
        }
    });
    match result {
        Some(Ok(())) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.delete: {}", e)),
        None => raise_io(err, "Path.delete: invalid handle"),
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_stripExtension(handle: i64) -> i64 {
    handles::with_or_default::<PathHandle, i64>(handle, 0, |p| {
        register(p.lock().with_extension(""))
    })
}

#[axle_native]
fn __axle_stdlib_path_Path_normalize(handle: i64) -> i64 {
    handles::with::<PathHandle, i64>(handle, |p| {
        let guard = p.lock();
        let mut out: Vec<std::path::Component> = Vec::new();
        for c in guard.components() {
            use std::path::Component::*;
            match c {
                CurDir => {}
                ParentDir => match out.last() {
                    Some(Normal(_)) => {
                        out.pop();
                    }
                    _ => out.push(c),
                },
                other => out.push(other),
            }
        }
        let mut buf = PathBuf::new();
        for c in out {
            buf.push(c.as_os_str());
        }
        if buf.as_os_str().is_empty() {
            buf.push(".");
        }
        register(buf)
    })
    .unwrap_or(0)
}

#[axle_native]
fn __axle_stdlib_path_Path_size(handle: i64, err: *mut AxleException) -> i64 {
    let result = handles::with::<PathHandle, std::io::Result<u64>>(handle, |p| {
        std::fs::metadata(&*p.lock()).map(|m| m.len())
    });
    match result {
        Some(Ok(n)) => n as i64,
        Some(Err(e)) => {
            raise_io(err, &format!("Path.size: {}", e));
            0
        }
        None => {
            raise_io(err, "Path.size: invalid handle");
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_lastModified(handle: i64, err: *mut AxleException) -> i64 {
    let result = handles::with::<PathHandle, std::io::Result<i64>>(handle, |p| {
        let m = std::fs::metadata(&*p.lock())?;
        let t = m.modified()?;
        Ok(t.duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0))
    });
    match result {
        Some(Ok(n)) => n,
        Some(Err(e)) => {
            raise_io(err, &format!("Path.lastModified: {}", e));
            0
        }
        None => {
            raise_io(err, "Path.lastModified: invalid handle");
            0
        }
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_mkdir(handle: i64, err: *mut AxleException) -> bool {
    let result = handles::with::<PathHandle, std::io::Result<()>>(handle, |p| {
        std::fs::create_dir(&*p.lock())
    });
    match result {
        Some(Ok(())) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.mkdir: {}", e)),
        None => raise_io(err, "Path.mkdir: invalid handle"),
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_mkdirs(handle: i64, err: *mut AxleException) -> bool {
    let result = handles::with::<PathHandle, std::io::Result<()>>(handle, |p| {
        std::fs::create_dir_all(&*p.lock())
    });
    match result {
        Some(Ok(())) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.mkdirs: {}", e)),
        None => raise_io(err, "Path.mkdirs: invalid handle"),
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_rename(handle: i64, to: AxleString, err: *mut AxleException) -> bool {
    let dest = to.as_str().to_string();
    let result = handles::with::<PathHandle, std::io::Result<()>>(handle, |p| {
        std::fs::rename(&*p.lock(), &dest)
    });
    match result {
        Some(Ok(())) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.rename: {}", e)),
        None => raise_io(err, "Path.rename: invalid handle"),
    }
}

#[axle_native]
fn __axle_stdlib_path_Path_copy(handle: i64, to: AxleString, err: *mut AxleException) -> bool {
    let dest = to.as_str().to_string();
    let result = handles::with::<PathHandle, std::io::Result<u64>>(handle, |p| {
        std::fs::copy(&*p.lock(), &dest)
    });
    match result {
        Some(Ok(_)) => true,
        Some(Err(e)) => raise_io(err, &format!("Path.copy: {}", e)),
        None => raise_io(err, "Path.copy: invalid handle"),
    }
}
