use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};

#[repr(C)]
pub struct Descriptor {
    pub size: u32,
    pub abi_version: u32,
    pub id: *const c_char,
    pub name: *const c_char,
    pub author: *const c_char,
    pub version: *const c_char,
    pub repository: *const c_char,
    pub description: *const c_char,
    pub invoke: extern "C" fn(*const c_char) -> *const c_char,
}

// All descriptor strings point to immutable, static C strings.
unsafe impl Sync for Descriptor {}

pub const DESCRIPTOR_SIZE: u32 = size_of::<Descriptor>() as u32;

thread_local! {
    static RESPONSE: RefCell<CString> = RefCell::new(CString::default());
}

/// # Safety
/// `request` must point to a valid, NUL-terminated UTF-8 request.
pub unsafe fn invoke(
    request: *const c_char,
    handler: fn(&serde_json::Value) -> Result<serde_json::Value, String>,
) -> *const c_char {
    let response = catch_unwind(AssertUnwindSafe(|| {
        if request.is_null() {
            return Err("Missing plugin request".to_owned());
        }
        let input = unsafe { CStr::from_ptr(request) };
        let request = serde_json::from_slice(input.to_bytes())
            .map_err(|error| format!("Invalid plugin request: {error}"))?;
        handler(&request)
    }))
    .unwrap_or_else(|_| Err("Plugin encountered an unexpected error".to_owned()))
    .unwrap_or_else(|error| serde_json::json!({"error": error}));
    RESPONSE.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        *buffer = CString::new(response.to_string())
            .expect("JSON serialization escapes embedded NUL characters");
        buffer.as_ptr()
    })
}
