use super::extend_range;
use crate::{format::*, invalid};
use std::{
    io::{self, BufRead},
    ops::Range,
};

#[derive(Default)]
pub(super) struct Scratch {
    input: Vec<u8>,
    lanes: Vec<u8>,
    pub(super) motion: Vec<u8>,
    pub(super) entropy: crate::entropy::Decoding,
}

impl Scratch {
    pub(super) fn capacity(&self) -> usize {
        self.input.capacity()
            + self.lanes.capacity()
            + self.motion.capacity()
            + self.entropy.capacity()
    }
}

fn resize_block(bytes: &mut Vec<u8>, size: usize) -> io::Result<()> {
    if bytes.capacity() == 0 {
        bytes
            .try_reserve_exact(BLOCK_BYTES)
            .map_err(io::Error::other)?;
    }
    bytes.resize(size, 0);
    Ok(())
}

/// Read an unsigned LEB128 number of at most five bytes in minimal form.
pub(super) fn number(r: &mut impl BufRead) -> io::Result<u64> {
    let mut v = 0u64;
    for i in 0..5 {
        let mut byte = [0];
        r.read_exact(&mut byte)?;
        v |= u64::from(byte[0] & 0x7f) << (7 * i);
        if byte[0] & 0x80 == 0 {
            if i > 0 && byte[0] == 0 {
                return Err(invalid("number not in minimal form"));
            }
            return Ok(v);
        }
    }
    Err(invalid("number too long"))
}

fn block_size(r: &mut impl BufRead, pixels: usize) -> io::Result<usize> {
    let size = number(r)?;
    if pixels > BLOCK_PIXELS || !(1..=BLOCK_BYTES as u64).contains(&size) {
        return Err(invalid("invalid block length"));
    }
    Ok(size as usize)
}

pub(super) fn decode_packet(
    r: &mut impl BufRead,
    info: ClipInfo,
    surface: &mut [u8],
    scratch: &mut Scratch,
    key: bool,
) -> io::Result<Range<u32>> {
    let mut displacement = |dimension: u32| -> io::Result<i32> {
        let n = number(r)?;
        if n > 2 * u64::from(dimension - 1) {
            return Err(invalid("pan exceeds picture"));
        }
        Ok((n >> 1) as i32 ^ -((n & 1) as i32))
    };
    let (dx, dy) = (displacement(info.width)?, displacement(info.height)?);
    let mut dirty = 0..0;
    if dx != 0 || dy != 0 {
        if key {
            return Err(invalid("key picture has a temporal reference"));
        }
        translate(surface, info, dx, dy)?;
        dirty = 0..info.height;
    }
    let mut pos = 0;
    while pos < surface.len() {
        let header = number(r)?;
        let tag = (header & 15) as u8;
        let count = (header >> 4) as usize + 1;
        if count > (surface.len() - pos) / 4 {
            return Err(invalid("invalid span length"));
        }
        let end = pos + count * 4;
        match tag {
            SKIP if !key => (),
            FILL => {
                let mut pixel = [0; 4];
                r.read_exact(&mut pixel)?;
                for p in surface[pos..end].as_chunks_mut::<4>().0.iter_mut() {
                    p.copy_from_slice(&pixel);
                }
            }
            RAW => r.read_exact(&mut surface[pos..end])?,
            RESIDUAL => {
                let size = block_size(r, count)?;
                let width = info.width as usize;
                let (color, q) = (info.color, info.drop_bits);
                let (start, tables) = (pos / 4, &mut scratch.entropy);
                if let Some(input) = r.fill_buf()?.get(..size) {
                    crate::residual::decode(
                        input, surface, start, count, width, color, key, q, tables,
                    )?;
                    r.consume(size);
                } else {
                    resize_block(&mut scratch.input, size)?;
                    r.read_exact(&mut scratch.input)?;
                    crate::residual::decode(
                        &scratch.input,
                        surface,
                        start,
                        count,
                        width,
                        color,
                        key,
                        q,
                        tables,
                    )?;
                }
            }
            PACKED..=TIME_LANES if !(key && tag == TIME_LANES) => {
                let size = block_size(r, count)?;
                let dest = &mut surface[pos..end];
                if tag >= LANES {
                    resize_block(&mut scratch.lanes, dest.len())?;
                    unpack(r, size, &mut scratch.lanes, &mut scratch.input)?;
                    match tag {
                        LANES => join_lanes::<LANES>(&scratch.lanes, dest),
                        LEFT_LANES => join_lanes::<LEFT_LANES>(&scratch.lanes, dest),
                        _ => join_lanes::<TIME_LANES>(&scratch.lanes, dest),
                    }
                } else {
                    unpack(r, size, dest, &mut scratch.input)?;
                }
                if tag == DIFFERENCES {
                    let mut previous = 0u32;
                    for bytes in dest.as_chunks_mut::<4>().0.iter_mut() {
                        previous = previous.wrapping_add(u32::from_le_bytes(*bytes));
                        bytes.copy_from_slice(&previous.to_le_bytes());
                    }
                }
            }
            _ => return Err(invalid("unsupported span or illegal reference")),
        }
        if tag != SKIP {
            let first = (pos / 4) as u32 / info.width;
            let last = ((end / 4 - 1) as u32 / info.width) + 1;
            extend_range(&mut dirty, first..last);
        }
        pos = end;
    }
    Ok(dirty)
}

fn join_lanes<const MODE: u8>(lanes: &[u8], dest: &mut [u8]) {
    let n = dest.len() / 4;
    let (r, rest) = lanes.split_at(n);
    let (g, rest) = rest.split_at(n);
    let (b, a) = rest.split_at(n);
    let mut last = 0u32;
    for (i, p) in dest.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let bytes = [r[i], g[i], b[i], a[i]];
        match MODE {
            LANES => p.copy_from_slice(&bytes),
            LEFT_LANES => {
                last = last.wrapping_add(u32::from_le_bytes(bytes));
                p.copy_from_slice(&last.to_le_bytes());
            }
            _ => {
                let old = u32::from_le_bytes(*p);
                p.copy_from_slice(&old.wrapping_add(u32::from_le_bytes(bytes)).to_le_bytes());
            }
        }
    }
}

fn inflate(input: &[u8], dest: &mut [u8]) -> io::Result<()> {
    let written = lz4_flex::block::decompress_into(input, dest)
        .map_err(|_| invalid("invalid general-purpose compressed block"))?;
    if written != dest.len() {
        return Err(invalid("wrong expanded block size"));
    }
    Ok(())
}

fn unpack(
    r: &mut impl BufRead,
    size: usize,
    dest: &mut [u8],
    scratch: &mut Vec<u8>,
) -> io::Result<()> {
    if let Some(input) = r.fill_buf()?.get(..size) {
        inflate(input, dest)?;
        r.consume(size);
    } else {
        resize_block(scratch, size)?;
        r.read_exact(scratch)?;
        inflate(scratch, dest)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_lengths_are_bounded_before_conversion_to_host_size() {
        assert_eq!(
            block_size(&mut &[0x80, 0x80, 1][..], 4096).unwrap(),
            BLOCK_BYTES
        );
        // 2^32 + 1 must be out of range on a 32-bit host too.
        assert!(block_size(&mut &[0x81, 0x80, 0x80, 0x80, 0x10][..], 1).is_err());
    }
}
