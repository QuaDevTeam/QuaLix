use std::alloc::{Layout, alloc, dealloc};
use std::ptr;

#[unsafe(no_mangle)]
pub extern "C" fn qlx_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len, 8) else {
        return ptr::null_mut();
    };
    unsafe { alloc(layout) }
}

/// # Safety
/// Supply one live qlx_alloc pointer and its exact original length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        unsafe {
            dealloc(ptr, Layout::from_size_align_unchecked(len, 8));
        }
    }
}
