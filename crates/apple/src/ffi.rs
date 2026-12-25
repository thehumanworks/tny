//! Private ABI shared with apps/apple. Swift serializes access on the main
//! actor. A panic poisons the handle instead of unwinding across the ABI.
use super::{Command, Reply, json};
use std::{
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
};

struct Handle(Option<Reply>);

/// SAFETY: source is a borrowed, NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
unsafe extern "C" fn tny_reply_open(
    source: *const c_char,
    complete: bool,
    standalone: bool,
) -> *mut Handle {
    catch_unwind(|| {
        let source = unsafe { CStr::from_ptr(source) }.to_str().ok()?;
        Some(Box::into_raw(Box::new(Handle(Some(if standalone {
            Reply::standalone(source)?
        } else {
            Reply::new(source, complete).ok()?
        })))))
    })
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

/// SAFETY: unique live handle and borrowed NUL-terminated JSON request.
/// The caller frees the returned JSON exactly once with tny_string_free.
#[unsafe(no_mangle)]
unsafe extern "C" fn tny_reply_call(handle: *mut Handle, request: *const c_char) -> *mut c_char {
    let state = unsafe { &mut *handle };
    catch_unwind(AssertUnwindSafe(|| {
        let mut reply = state.0.take()?;
        let bytes = unsafe { CStr::from_ptr(request) }.to_bytes();
        let result = serde_json::from_slice::<Command>(bytes)
            .map_err(|e| e.to_string())
            .and_then(|command| reply.dispatch(command))
            .unwrap_or_else(|error| json!({"error":error}));
        let string = CString::new(result.to_string()).ok()?;
        state.0 = Some(reply);
        Some(string.into_raw())
    }))
    .ok()
    .flatten()
    .unwrap_or(ptr::null_mut())
}

/// SAFETY: consume exactly one successful tny_reply_open.
#[unsafe(no_mangle)]
unsafe extern "C" fn tny_reply_close(handle: *mut Handle) {
    drop(unsafe { Box::from_raw(handle) });
}

/// SAFETY: consume exactly one non-null result from tny_reply_call.
#[unsafe(no_mangle)]
unsafe extern "C" fn tny_string_free(string: *mut c_char) {
    drop(unsafe { CString::from_raw(string) });
}
