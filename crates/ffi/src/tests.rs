use super::*;
use std::mem::MaybeUninit;

unsafe extern "C" fn short_read(ctx: *mut c_void, off: u64, dst: *mut u8, size: usize) -> isize {
    let bytes = unsafe { &*ctx.cast::<Vec<u8>>() };
    let Some(rest) = bytes.get(off as usize..) else {
        return -1;
    };
    let count = rest.len().min(size).min(3);
    unsafe {
        ptr::copy_nonoverlapping(rest.as_ptr(), dst, count);
    }
    count as isize
}

#[test]
fn streaming_c_abi_borrows_or_owns_one_surface_and_handles_short_reads() {
    let mut bytes = b"QLX\x08\x20\x00\x01\x00".to_vec();
    for n in [2u32, 1, 60, 1, 1, 1] {
        bytes.extend(n.to_le_bytes());
    }
    bytes.extend([8, 0, 0, 0, 0, 0, 0, 0x11, 9, 8, 7, 6]); // fill two pixels
    bytes.extend(32u64.to_le_bytes());
    let context = ptr::from_mut(&mut bytes).cast();
    let mut host = [0u8; 8];
    for surface in [ptr::null_mut(), host.as_mut_ptr()] {
        let mut handle = ptr::null_mut();
        let mut info = MaybeUninit::uninit();
        let mut frame = MaybeUninit::uninit();
        unsafe {
            assert_eq!(
                qlx_open_stream(
                    Some(short_read),
                    context,
                    bytes.len() as u64,
                    // 64 KiB read buffer plus the decoder working set.
                    192 * 1024,
                    surface,
                    if surface.is_null() { 0 } else { 8 },
                    &mut handle,
                    info.as_mut_ptr()
                ),
                0
            );
            assert_eq!(info.assume_init().width, 2);
            assert_eq!(qlx_decode(handle, 0, frame.as_mut_ptr()), 0);
            let f = frame.assume_init();
            assert_eq!(
                slice::from_raw_parts(f.pixels, f.length),
                [9, 8, 7, 6, 9, 8, 7, 6]
            );
            if !surface.is_null() {
                assert_eq!(f.pixels, surface.cast_const());
            }
            qlx_close(handle);
        }
    }
}
