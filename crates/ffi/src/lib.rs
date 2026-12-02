//! Borrowed-memory C ABI. See include/qualix.h for ownership and threading.
use qualix::{ClipInfo, Decoder, Frame};
mod range;
use range::{Member, ReadAt};
use std::ffi::c_void;
use std::io::{self, BufReader, Cursor};
use std::{ptr, slice};

type Input = Cursor<&'static [u8]>;
pub struct QlxDecoder(Backend);
enum Backend {
    Owned(Decoder<Input>),
    Shared(Decoder<Input, &'static mut [u8]>),
    Stream(Decoder<BufReader<Member>>),
    SharedStream(Decoder<BufReader<Member>, &'static mut [u8]>),
}

impl Backend {
    fn info(&self) -> ClipInfo {
        match self {
            Self::Owned(d) => d.info(),
            Self::Shared(d) => d.info(),
            Self::Stream(d) => d.info(),
            Self::SharedStream(d) => d.info(),
        }
    }
    fn decode(&mut self, frame: u32) -> std::io::Result<Frame<'_>> {
        match self {
            Self::Owned(d) => d.decode(frame),
            Self::Shared(d) => d.decode(frame),
            Self::Stream(d) => d.decode(frame),
            Self::SharedStream(d) => d.decode(frame),
        }
    }
}

#[repr(C)]
pub struct QlxInfo {
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    frames: u32,
    key_interval: u32,
    color: u32,
    drop_bits: u32,
}

#[repr(C)]
pub struct QlxFrame {
    pixels: *const u8,
    length: usize,
    first_row: u32,
    end_row: u32,
}

impl From<ClipInfo> for QlxInfo {
    fn from(h: ClipInfo) -> Self {
        Self {
            width: h.width,
            height: h.height,
            fps_num: h.fps_num,
            fps_den: h.fps_den,
            frames: h.frames,
            key_interval: h.key_interval,
            color: h.color as u32,
            drop_bits: h.drop_bits.into(),
        }
    }
}

/// # Safety
/// Supply readable input and an aligned disjoint writable metadata slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_probe(bytes: *const u8, length: usize, out: *mut QlxInfo) -> i32 {
    if bytes.is_null() || out.is_null() || length > isize::MAX as usize {
        return -1;
    }
    let mut data = unsafe { slice::from_raw_parts(bytes, length) };
    let Ok(h) = ClipInfo::read(&mut data) else {
        return -2;
    };
    unsafe {
        out.write(h.into());
    }
    0
}

/// # Safety
/// Input must stay readable and immutable until close. Output pointers must
/// point to distinct, writable, aligned slots outside the input span.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_open(
    bytes: *const u8,
    length: usize,
    budget: usize,
    out: *mut *mut QlxDecoder,
    info: *mut QlxInfo,
) -> i32 {
    unsafe { open_impl(bytes, length, budget, None, out, info) }
}

/// # Safety
/// As for qlx_open, plus an exclusively lent, initialized, writable surface
/// disjoint from every other argument. Complete GPU reads before decode/close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_open_into(
    bytes: *const u8,
    length: usize,
    budget: usize,
    pixels: *mut u8,
    size: usize,
    out: *mut *mut QlxDecoder,
    info: *mut QlxInfo,
) -> i32 {
    if pixels.is_null() || size > isize::MAX as usize {
        if !out.is_null() {
            unsafe {
                out.write(ptr::null_mut());
            }
        }
        return -1;
    }
    let pixels = unsafe { slice::from_raw_parts_mut(pixels, size) };
    unsafe { open_impl(bytes, length, budget, Some(pixels), out, info) }
}

unsafe fn open_impl(
    bytes: *const u8,
    length: usize,
    budget: usize,
    pixels: Option<&'static mut [u8]>,
    out: *mut *mut QlxDecoder,
    info: *mut QlxInfo,
) -> i32 {
    if out.is_null() || info.is_null() {
        return -1;
    }
    unsafe {
        out.write(ptr::null_mut());
    }
    if bytes.is_null() || length > isize::MAX as usize {
        return -1;
    }
    let data = unsafe { slice::from_raw_parts(bytes, length) };
    let reader = Cursor::new(data);
    let result = match pixels {
        Some(surface) => Decoder::open_into(reader, budget, surface).map(Backend::Shared),
        None => Decoder::open(reader, budget).map(Backend::Owned),
    };
    unsafe { finish_open(result, out, info) }
}

/// # Safety
/// The callback and context must remain live until close. Return at most the
/// requested number of initialized bytes. Calls are synchronous and must not
/// re-enter the decoder. A nonnull host surface follows qlx_open_into's rules.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_open_stream(
    read_at: Option<ReadAt>,
    context: *mut c_void,
    length: u64,
    budget: usize,
    pixels: *mut u8,
    size: usize,
    out: *mut *mut QlxDecoder,
    info: *mut QlxInfo,
) -> i32 {
    if out.is_null() || info.is_null() {
        return -1;
    }
    unsafe {
        out.write(ptr::null_mut());
    }
    let Some(read_at) = read_at else {
        return -1;
    };
    if size > isize::MAX as usize || (pixels.is_null() && size != 0) {
        return -1;
    }
    const BUFFER: usize = 65536;
    let Some(budget) = budget.checked_sub(BUFFER) else {
        return -2;
    };
    let reader = BufReader::with_capacity(
        BUFFER,
        Member {
            read_at,
            context,
            length,
            position: 0,
        },
    );
    let result = if pixels.is_null() {
        Decoder::open(reader, budget).map(Backend::Stream)
    } else {
        let surface = unsafe { slice::from_raw_parts_mut(pixels, size) };
        Decoder::open_into(reader, budget, surface).map(Backend::SharedStream)
    };
    unsafe { finish_open(result, out, info) }
}

unsafe fn finish_open(
    result: io::Result<Backend>,
    out: *mut *mut QlxDecoder,
    info: *mut QlxInfo,
) -> i32 {
    let Ok(decoder) = result else {
        return -2;
    };
    unsafe {
        info.write(decoder.info().into());
        out.write(Box::into_raw(Box::new(QlxDecoder(decoder))));
    }
    0
}

/// # Safety
/// Use an exclusively owned open decoder and a writable frame slot disjoint
/// from both decoder and asset. Borrow pixels only until the next decode/close.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_decode(
    decoder: *mut QlxDecoder,
    number: u32,
    out: *mut QlxFrame,
) -> i32 {
    if decoder.is_null() || out.is_null() {
        return -1;
    }
    let d = unsafe { &mut (*decoder).0 };
    unsafe {
        out.write(QlxFrame {
            pixels: ptr::null(),
            length: 0,
            first_row: 0,
            end_row: 0,
        });
    }
    if number >= d.info().frames {
        return -1;
    }
    let Ok(frame) = d.decode(number) else {
        return -2;
    };
    unsafe {
        out.write(QlxFrame {
            pixels: frame.pixels.as_ptr(),
            length: frame.pixels.len(),
            first_row: frame.dirty_rows.start,
            end_row: frame.dirty_rows.end,
        });
    }
    0
}

/// # Safety
/// Close a live, exclusively owned handle exactly once. Null is accepted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qlx_close(decoder: *mut QlxDecoder) {
    if !decoder.is_null() {
        drop(unsafe { Box::from_raw(decoder) });
    }
}

#[cfg(test)]
mod tests;

#[cfg(target_arch = "wasm32")]
mod wasm;
