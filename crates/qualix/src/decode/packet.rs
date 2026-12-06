use super::extend_range;
use crate::{format::*, invalid};
use std::{
    io::{self, BufRead, Read},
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

fn number_slice(data: &mut &[u8]) -> io::Result<u64> {
    let mut v = 0u64;
    for i in 0..5 {
        let (&b, rest) = data
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated tile number"))?;
        *data = rest;
        v |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            if i > 0 && b == 0 {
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

fn block_size_slice(data: &mut &[u8], pixels: usize) -> io::Result<usize> {
    let size = number_slice(data)?;
    if pixels > BLOCK_PIXELS || !(1..=BLOCK_BYTES as u64).contains(&size) {
        return Err(invalid("invalid block length"));
    }
    Ok(size as usize)
}

fn take_slice<'a>(data: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    if data.len() < len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated tile payload",
        ));
    }
    let (head, rest) = data.split_at(len);
    *data = rest;
    Ok(head)
}

fn decode_tile_spans(
    mut data: &[u8],
    info: ClipInfo,
    surface: &mut [u8],
    tables: &crate::entropy::Decoding,
    key: bool,
    row_offset: u32,
) -> io::Result<Range<u32>> {
    let mut dirty = 0..0;
    let mut lanes = Vec::new();
    let mut pos = 0usize;
    let width = info.width as usize;
    let (color, q) = (info.color, info.drop_bits);
    while pos < surface.len() {
        let header = number_slice(&mut data)?;
        let tag = (header & 15) as u8;
        let count = (header >> 4) as usize + 1;
        if count > (surface.len() - pos) / 4 {
            return Err(invalid("invalid span length"));
        }
        let end = pos + count * 4;
        match tag {
            SKIP if !key => (),
            FILL => {
                let pixel = take_slice(&mut data, 4)?;
                for p in surface[pos..end].as_chunks_mut::<4>().0.iter_mut() {
                    p.copy_from_slice(pixel);
                }
            }
            RAW => {
                let raw = take_slice(&mut data, end - pos)?;
                surface[pos..end].copy_from_slice(raw);
            }
            RESIDUAL => {
                let size = block_size_slice(&mut data, count)?;
                let input = take_slice(&mut data, size)?;
                crate::residual::decode_shared(
                    input,
                    surface,
                    pos / 4,
                    count,
                    width,
                    color,
                    key,
                    q,
                    tables,
                )?;
            }
            PACKED..=TIME_LANES if !(key && tag == TIME_LANES) => {
                let size = block_size_slice(&mut data, count)?;
                let input = take_slice(&mut data, size)?;
                let dest = &mut surface[pos..end];
                if tag >= LANES {
                    resize_block(&mut lanes, dest.len())?;
                    inflate(input, &mut lanes)?;
                    match tag {
                        LANES => join_lanes::<LANES>(&lanes, dest),
                        LEFT_LANES => join_lanes::<LEFT_LANES>(&lanes, dest),
                        _ => join_lanes::<TIME_LANES>(&lanes, dest),
                    }
                } else {
                    inflate(input, dest)?;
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
            let first = row_offset + (pos / 4) as u32 / info.width;
            let last = row_offset + ((end / 4 - 1) as u32 / info.width) + 1;
            extend_range(&mut dirty, first..last);
        }
        pos = end;
    }
    if !data.is_empty() {
        return Err(invalid("trailing tile data"));
    }
    Ok(dirty)
}

pub(super) fn decode_packet(
    r: &mut io::Take<impl BufRead>,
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
    let mut tile_byte_buf = [0u8; 1];
    r.read_exact(&mut tile_byte_buf)?;
    let tile_byte = tile_byte_buf[0];
    let tile_count = usize::from(tile_byte & 0x0f) + 1;
    let has_frame_tables = tile_byte & 0x80 != 0;
    if tile_byte & 0x70 != 0 || tile_count > info.height as usize {
        return Err(invalid("invalid packet tile header"));
    }

    let mut dirty = 0..0;
    if dx != 0 || dy != 0 {
        if key {
            return Err(invalid("key picture has a temporal reference"));
        }
        translate(surface, info, dx, dy)?;
        dirty = 0..info.height;
    }

    if has_frame_tables {
        let size = number(r)?;
        if !(1..=BLOCK_BYTES as u64).contains(&size) {
            return Err(invalid("invalid frame entropy table length"));
        }
        let size = size as usize;
        let widths = crate::residual::coded_widths(info);
        if let Some(input) = r.fill_buf()?.get(..size) {
            scratch.entropy.read_frame_tables(input, widths)?;
            r.consume(size);
        } else {
            resize_block(&mut scratch.input, size)?;
            r.read_exact(&mut scratch.input)?;
            scratch.entropy.read_frame_tables(&scratch.input, widths)?;
        }
    }

    if tile_count == 1 {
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
        return Ok(dirty);
    }

    let mut tile_lens = [0usize; 16];
    let mut sum_lens = 0usize;
    for slot in tile_lens.iter_mut().take(tile_count - 1) {
        let len = number(r)?;
        let len = usize::try_from(len).map_err(|_| invalid("tile length overflow"))?;
        sum_lens = sum_lens
            .checked_add(len)
            .ok_or_else(|| invalid("tile length overflow"))?;
        *slot = len;
    }
    let rem = r.limit() as usize;
    if sum_lens > rem {
        return Err(invalid("tile payloads exceed packet"));
    }
    tile_lens[tile_count - 1] = rem - sum_lens;

    let mut owned = Vec::new();
    let zero_copy = r.fill_buf()?.len() >= rem;
    let payload: &[u8] = if zero_copy {
        &r.fill_buf()?[..rem]
    } else {
        r.read_to_end(&mut owned)?;
        if owned.len() != rem {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated tiled packet payload",
            ));
        }
        &owned
    };

    let (w, h) = (info.width as usize, info.height as usize);
    let tables = &scratch.entropy;
    struct TileJob<'a> {
        data: &'a [u8],
        band_info: ClipInfo,
        surface: &'a mut [u8],
        row_offset: u32,
        result: io::Result<Range<u32>>,
    }
    let mut jobs: Vec<TileJob<'_>> = Vec::with_capacity(tile_count);
    let mut rem_surface = &mut surface[..];
    let mut off = 0usize;
    for (t, &tlen) in tile_lens.iter().enumerate().take(tile_count) {
        let y0 = t * h / tile_count;
        let y1 = (t + 1) * h / tile_count;
        let band_h = y1 - y0;
        let (band_surface, rest_surface) = rem_surface.split_at_mut(band_h * w * 4);
        rem_surface = rest_surface;
        let data = &payload[off..off + tlen];
        off += tlen;
        jobs.push(TileJob {
            data,
            band_info: ClipInfo {
                height: band_h as u32,
                ..info
            },
            surface: band_surface,
            row_offset: y0 as u32,
            result: Ok(0..0),
        });
    }
    crate::parallel::for_each_mut(&mut jobs, |_, job| {
        job.result = decode_tile_spans(
            job.data,
            job.band_info,
            job.surface,
            tables,
            key,
            job.row_offset,
        );
    });
    for job in jobs {
        extend_range(&mut dirty, job.result?);
    }
    if zero_copy {
        r.consume(rem);
    }
    Ok(dirty)
}

fn join_lanes<const MODE: u8>(lanes: &[u8], dest: &mut [u8]) {
    let n = dest.len() / 4;
    let (r, rest) = lanes.split_at(n);
    let (g, rest) = rest.split_at(n);
    let (b, a) = rest.split_at(n);
    let out = dest.as_chunks_mut::<4>().0;
    match MODE {
        LANES => crate::simd::join_lanes_plain(r, g, b, a, out),
        TIME_LANES => crate::simd::join_lanes_time(r, g, b, a, out),
        _ => {
            let mut last = 0u32;
            for (i, p) in out.iter_mut().enumerate() {
                last = last.wrapping_add(u32::from_le_bytes([r[i], g[i], b[i], a[i]]));
                p.copy_from_slice(&last.to_le_bytes());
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
