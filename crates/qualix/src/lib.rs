//! QuaLix game video. Pass a buffered file for streaming playback or a
//! `Cursor<&[u8]>` for a borrowed asset inside a pack or executable.
#![deny(unsafe_code)]

mod adaptive;
#[cfg(feature = "encode")]
mod block_search;
mod decode;
#[cfg(feature = "encode")]
mod encode;
mod entropy;
mod format;
mod parallel;
mod residual;
mod simd;

pub use decode::{Decoder, Frame, MemoryUsage};
#[cfg(feature = "encode")]
pub use encode::{Encoder, RateMode, RateReport};
pub use format::{
    ADAPTIVE_QUANTIZATION, ClipInfo, Color, DEFAULT_BUDGET, FORMAT_VERSION, MAX_FRAMES, SIGNATURE,
};

use std::io::{Error, ErrorKind};

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}
