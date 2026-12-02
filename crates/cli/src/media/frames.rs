use crate::Result;
use qualix::{ClipInfo, Color};
use std::io::{BufRead, Read};

/// PAM frames carry the actual filtered dimensions, independent of container
/// hints, stream orientation and rounding of non-square samples.
fn header(input: &mut impl BufRead, hdr: bool) -> Result<Option<(u32, u32)>> {
    if input.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut line = String::new();
    let mut read_line = |line: &mut String| -> Result<()> {
        line.clear();
        input.by_ref().take(256).read_line(line)?;
        if !line.ends_with('\n') {
            return Err("truncated PAM header from ffmpeg".into());
        }
        Ok(())
    };
    read_line(&mut line)?;
    if line != "P7\n" {
        return Err("invalid PAM frame from ffmpeg".into());
    }
    let (mut w, mut h, mut depth, mut max, mut kind) = (0, 0, 0, 0, String::new());
    for _ in 0..8 {
        read_line(&mut line)?;
        if line.trim_end() == "ENDHDR" {
            if depth != 4 || max != if hdr { 65535 } else { 255 } || kind != "RGB_ALPHA" {
                return Err("unexpected FFmpeg RGBA sample layout".into());
            }
            return Ok(Some((w, h)));
        }
        let (key, v) = line.trim_end().split_once(' ').ok_or("invalid PAM field")?;
        match key {
            "WIDTH" => w = v.parse()?,
            "HEIGHT" => h = v.parse()?,
            "DEPTH" => depth = v.parse::<u32>()?,
            "MAXVAL" => max = v.parse::<u32>()?,
            "TUPLTYPE" => kind = v.to_owned(),
            _ => {}
        }
    }
    Err("PAM header is too long".into())
}

pub(super) fn dimensions(input: &mut impl BufRead, color: Color) -> Result<(u32, u32)> {
    header(input, color != Color::Srgb8)?
        .ok_or_else(|| "no complete video frames on the output timeline".into())
}

/// The caller consumes the first header to initialize the encoder.
pub(super) fn deliver(
    input: &mut impl BufRead,
    info: ClipInfo,
    sink: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let hdr = info.color != Color::Srgb8;
    let size = info.frame_bytes()?;
    let mut packed = vec![0; size];
    let mut wide = if hdr { vec![0; size * 2] } else { Vec::new() };
    loop {
        if hdr {
            input.read_exact(&mut wide)?;
            for (src, dest) in wide
                .as_chunks::<8>()
                .0
                .iter()
                .zip(packed.as_chunks_mut::<4>().0)
            {
                let sample = |offset: usize, max: u32| {
                    (u32::from(u16::from_be_bytes([src[offset], src[offset + 1]])) * max + 32767)
                        / 65535
                };
                let word = sample(0, 1023)
                    | (sample(2, 1023) << 10)
                    | (sample(4, 1023) << 20)
                    | (sample(6, 3) << 30);
                *dest = word.to_le_bytes();
            }
        } else {
            input.read_exact(&mut packed)?;
        }
        sink(&packed)?;
        match header(input, hdr)? {
            None => return Ok(()),
            Some(dims) if dims == (info.width, info.height) => {}
            _ => return Err("decoded picture dimensions changed".into()),
        }
    }
}
