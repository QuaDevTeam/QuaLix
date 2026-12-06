mod blocks;
mod motion;
mod quantize;
mod rate;
pub use rate::{RateMode, RateReport};
mod spans;

use crate::block_search::BlockSearch;
use crate::format::*;
use crate::invalid;
use blocks::BlockCompressor;
use motion::{choose_pan, mostly_matches};
use quantize::quantize;
use spans::{command, encode_spans, varint};
use std::io::{self, Seek, SeekFrom, Write};

/// Offline encoder. Supply tightly packed frames in presentation order.
pub struct Encoder<W> {
    writer: W,
    info: ClipInfo,
    previous: Vec<u8>,
    packet: Vec<u8>,
    alternate: Vec<u8>,
    blocks: BlockCompressor,
    tile_count: usize,
    tile_blocks: Vec<BlockCompressor>,
    index: Vec<u64>,
    number: u32,
    offset: u64,
    failed: bool,
    raw_keys: bool,
    residuals: bool,
    last_key: Vec<u8>,
    key_frame: u32,
    first: Vec<u8>,
    /// Residual codes the decoder holds from earlier packets of this group.
    held: Option<crate::entropy::Tables>,
    /// Residual statistics of the group's kept pictures so far.
    group: crate::entropy::Stats,
    shape: crate::entropy::Stats,
    /// Whether `packet` carries the offered new table set.
    packet_sends: bool,
}

impl<W: Write> Encoder<W> {
    pub fn new(mut writer: W, info: ClipInfo) -> io::Result<Self> {
        if info.drop_bits > 4 {
            return Err(invalid("fixed encoder requires RGB quantization 0..4"));
        }
        info.write(&mut writer)?;
        let tile_count =
            choose_tile_count(info.width as usize, info.height as usize, info.height as usize);
        Ok(Self {
            writer,
            info,
            previous: Vec::new(),
            packet: Vec::new(),
            alternate: Vec::new(),
            blocks: BlockCompressor::new(info),
            tile_count,
            tile_blocks: Vec::new(),
            index: Vec::new(),
            number: 0,
            offset: HEADER_BYTES,
            failed: false,
            raw_keys: false,
            residuals: true,
            last_key: Vec::new(),
            key_frame: 0,
            first: Vec::new(),
            held: None,
            group: Default::default(),
            shape: Default::default(),
            packet_sends: false,
        })
    }

    /// Trade key-picture size for a single copy/fill on seeks. Delta pictures
    /// and the wire format are identical in both encoder profiles.
    pub fn with_raw_keys(mut self) -> Self {
        self.raw_keys = true;
        self
    }

    /// Use the single-pass block search for a faster offline encode.
    /// Both searches produce the same quantized pixels and QLX syntax.
    pub fn with_fast_search(mut self) -> Self {
        self.blocks.search = None;
        self.blocks.dense = false;
        self
    }

    /// Spend offline time on LZ4 matches and shared keys, while keeping
    /// per-pixel entropy prediction out of every playback frame.
    pub fn with_playback_search(mut self) -> Self {
        self.blocks.search.get_or_insert_with(BlockSearch::new);
        self.blocks.dense = false;
        self.residuals = false;
        self
    }

    /// Spend additional offline time comparing transforms and row-aligned
    /// block boundaries. Each picture uses the group's selected code tables.
    pub fn with_dense_search(mut self) -> Self {
        self.blocks.dense = true;
        self.residuals = true;
        self.blocks.search.get_or_insert_with(BlockSearch::new);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_tile_count(mut self, tile_count: usize) -> Self {
        self.tile_count = tile_count.clamp(1, (self.info.height as usize).min(16));
        self.tile_blocks.clear();
        self
    }

    pub fn write_frame(&mut self, pixels: &[u8]) -> io::Result<()> {
        if self.failed
            || self.number >= self.info.frames
            || pixels.len() != self.info.frame_bytes()?
        {
            return Err(invalid("unexpected input frame or writer already failed"));
        }
        let current = quantize(pixels, self.info.color, self.info.drop_bits);
        let key = self.number.is_multiple_of(self.info.key_interval);
        self.packet.clear();
        if key {
            self.index.push(self.offset);
            self.held = None;
            self.group.clear();
        }
        let mut shared = key && *current == self.last_key;
        if shared {
            let distance = self.key_distance();
            varint(&mut self.packet, distance.into());
            if *current != self.previous {
                self.previous.copy_from_slice(&current);
            }
        } else if key || *current != self.previous {
            // Searching profiles encode twice. The first pass may use the
            // codes held from earlier packets of the group and gathers
            // residual statistics. The second sends new codes built from them.
            // The smaller packet is kept, so new codes never enlarge a frame.
            // Prepare the reference once. Both passes read the same pixels.
            let (pan, patch) = if key {
                ((0, 0), self.prepare_key_patch(&current)?)
            } else {
                let pan = choose_pan(&current, &self.previous, self.info);
                translate(&mut self.previous, self.info, pan.0, pan.1)?;
                (pan, None)
            };
            shared = self.compress_picture(&current, key, pan, patch);
            if key && !shared {
                self.last_key.clear();
                self.last_key.extend_from_slice(&current);
                self.key_frame = self.number;
            }
            self.previous.clear();
            self.previous.extend_from_slice(&current);
        }
        let size = self.packet.len() as u32 | if shared { KEY_SHARED } else { 0 };
        self.failed = true;
        self.writer.write_all(&size.to_le_bytes())?;
        self.writer.write_all(&self.packet)?;
        self.failed = false;
        self.offset += 4 + self.packet.len() as u64;
        self.number += 1;
        Ok(())
    }

    fn compress_picture(
        &mut self,
        current: &[u8],
        key: bool,
        pan: (i32, i32),
        patch: Option<(i32, i32)>,
    ) -> bool {
        let entropy = self.residuals && self.blocks.search.is_some();
        if entropy {
            self.blocks.stats.iter_mut().for_each(|s| s.clear());
            self.blocks.collect = true;
        }
        self.blocks.begin_frame();
        for tb in &mut self.tile_blocks {
            tb.begin_frame();
        }
        self.blocks.offered = if entropy { self.held.take() } else { None };
        self.blocks.offer_new = false;
        let mut shared = self.picture(current, key, pan, patch);
        self.held = self.blocks.offered.take();
        self.blocks.collect = false;
        if entropy
                // Codes for whichever form of the picture the first pass kept.
                && let stats = &self.blocks.stats[usize::from(shared)]
                && !stats.is_empty()
                && let Some(codes) = {
                    self.shape.clear();
                    // Recent pictures dominate the shape of new codes.
                    self.shape.merge(&self.group, 1);
                    self.shape.merge(stats, 8);
                    crate::entropy::Tables::build(
                        stats,
                        &self.shape,
                        self.held.as_ref(),
                        crate::residual::coded_widths(self.info),
                    )
                }
        {
            std::mem::swap(&mut self.first, &mut self.packet);
            self.blocks.offered = Some(codes);
            self.blocks.offer_new = true;
            let second = self.picture(current, key, pan, patch);
            let codes = self.blocks.offered.take();
            if self.first.len() <= self.packet.len() {
                std::mem::swap(&mut self.first, &mut self.packet);
            } else {
                shared = second;
                if self.packet_sends {
                    self.held = codes;
                }
            }
        }
        if entropy {
            self.group.decay();
            self.group.merge(&self.blocks.stats[usize::from(shared)], 1);
        }
        shared
    }

    /// Encode one changed picture into `self.packet`. Returns whether a key
    /// was written as a patch over an earlier materialized key.
    fn picture(
        &mut self,
        current: &[u8],
        key: bool,
        (dx, dy): (i32, i32),
        patch: Option<(i32, i32)>,
    ) -> bool {
        self.packet.clear();
        self.packet_sends = false;
        let reference = if key {
            None
        } else {
            Some(self.previous.as_slice())
        };
        if key
            && current
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p == &current[..4])
        {
            write_pan(&mut self.packet, dx, dy);
            self.packet.push(0);
            command(&mut self.packet, FILL, current.len() / 4);
            self.packet.extend_from_slice(&current[..4]);
        } else if key && self.raw_keys {
            write_pan(&mut self.packet, dx, dy);
            self.packet.push(0);
            command(&mut self.packet, RAW, current.len() / 4);
            self.packet.extend_from_slice(current);
        } else {
            self.packet_sends = encode_picture_spans(
                self.info,
                self.tile_count,
                &mut self.blocks,
                &mut self.tile_blocks,
                current,
                reference,
                &mut self.packet,
                dx,
                dy,
                BLOCK_BYTES,
            );
            let row = self.info.width as usize * 4;
            let aligned = BLOCK_BYTES / row * row;
            if self.blocks.dense
                && aligned != 0
                && aligned != BLOCK_BYTES
                && current.len() > aligned
            {
                self.alternate.clear();
                let standard = std::mem::take(&mut self.blocks.training);
                let standard_tiles: Vec<_> = self
                    .tile_blocks
                    .iter_mut()
                    .map(|b| std::mem::take(&mut b.training))
                    .collect();
                let alt_sends = encode_picture_spans(
                    self.info,
                    self.tile_count,
                    &mut self.blocks,
                    &mut self.tile_blocks,
                    current,
                    reference,
                    &mut self.alternate,
                    dx,
                    dy,
                    aligned,
                );
                if self.alternate.len() < self.packet.len() {
                    std::mem::swap(&mut self.packet, &mut self.alternate);
                    self.packet_sends = alt_sends;
                } else {
                    self.blocks.training = standard;
                    for (b, saved) in self.tile_blocks.iter_mut().zip(standard_tiles) {
                        b.training = saved;
                    }
                }
            }
            gather_picture_stats(
                self.info,
                self.tile_count,
                &mut self.blocks,
                &mut self.tile_blocks,
                current,
                reference,
            );
        }
        // Bound expansion for incompressible material.
        if self.packet.len() > current.len() + 8 {
            self.packet.clear();
            self.packet.extend_from_slice(&[0, 0, 0]);
            command(&mut self.packet, RAW, current.len() / 4);
            self.packet.extend_from_slice(current);
            self.packet_sends = false;
        }
        patch.is_some_and(|pan| self.try_shared_key(current, pan))
    }

    fn key_distance(&self) -> u32 {
        (self.number - self.key_frame) / self.info.key_interval
    }

    fn prepare_key_patch(&mut self, current: &[u8]) -> io::Result<Option<(i32, i32)>> {
        if self.raw_keys || self.last_key.is_empty() || self.blocks.search.is_none() {
            return Ok(None);
        }
        if mostly_matches(current, &self.last_key, self.info, 0, 0) {
            return Ok(Some((0, 0)));
        }
        // Estimate the displacement since the materialized key from the latest step.
        let (dx, dy) = choose_pan(current, &self.previous, self.info);
        let distance = (self.number - self.key_frame) as i32;
        let (dx, dy) = (dx * distance, dy * distance);
        if (dx, dy) == (0, 0) || !mostly_matches(current, &self.last_key, self.info, dx, dy) {
            return Ok(None);
        }
        self.previous.copy_from_slice(&self.last_key);
        translate(&mut self.previous, self.info, dx, dy)?;
        Ok(Some((dx, dy)))
    }

    fn try_shared_key(&mut self, current: &[u8], shift: (i32, i32)) -> bool {
        let back = self.key_distance();
        let reference = if shift == (0, 0) {
            &self.last_key
        } else {
            &self.previous
        };
        self.alternate.clear();
        varint(&mut self.alternate, back.into());
        // The patch codes against the key, not the previous picture.
        self.blocks.context = 1;
        let alt_sends = encode_picture_spans(
            self.info,
            self.tile_count,
            &mut self.blocks,
            &mut self.tile_blocks,
            current,
            Some(reference),
            &mut self.alternate,
            shift.0,
            shift.1,
            BLOCK_BYTES,
        );
        gather_picture_stats(
            self.info,
            self.tile_count,
            &mut self.blocks,
            &mut self.tile_blocks,
            current,
            Some(reference),
        );
        self.blocks.context = 0;
        let smaller = self.alternate.len() < self.packet.len();
        if smaller {
            std::mem::swap(&mut self.packet, &mut self.alternate);
            self.packet_sends = alt_sends;
        }
        smaller
    }

    /// On a seekable output, use the declared frame count as an upper bound.
    /// Write the number actually supplied and finish the same index as a fixed-length clip.
    pub fn finish_counted(mut self) -> io::Result<W>
    where
        W: Seek,
    {
        if self.failed || self.number == 0 {
            return Err(invalid("incomplete clip"));
        }
        let end = self.writer.stream_position()?;
        let start = end
            .checked_sub(self.offset)
            .ok_or_else(|| invalid("invalid output position"))?;
        self.writer.seek(SeekFrom::Start(start))?;
        self.info.frames = self.number;
        self.info.write(&mut self.writer)?;
        self.writer.seek(SeekFrom::Start(end))?;
        self.finish()
    }

    pub fn finish(mut self) -> io::Result<W> {
        if self.failed || self.number != self.info.frames {
            return Err(invalid("incomplete clip"));
        }
        for offset in self.index {
            self.writer.write_all(&offset.to_le_bytes())?;
        }
        self.writer.flush()?;
        Ok(self.writer)
    }
}

fn write_pan(out: &mut Vec<u8>, dx: i32, dy: i32) {
    for v in [dx, dy] {
        varint(out, u64::from(((v << 1) ^ (v >> 31)) as u32));
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_picture_spans(
    info: ClipInfo,
    tile_count: usize,
    blocks: &mut BlockCompressor,
    tile_blocks: &mut Vec<BlockCompressor>,
    current: &[u8],
    reference: Option<&[u8]>,
    out: &mut Vec<u8>,
    dx: i32,
    dy: i32,
    block_bytes: usize,
) -> bool {
    if tile_count == 1 {
        write_pan(out, dx, dy);
        out.push(0);
        encode_spans(current, reference, out, blocks, block_bytes);
        return blocks.sends();
    }

    let (w, h) = (info.width as usize, info.height as usize);
    let row_bytes = w * 4;
    if tile_blocks.len() != tile_count {
        tile_blocks.clear();
        tile_blocks.reserve(tile_count);
        let has_search = blocks.search.is_some();
        let dense = blocks.dense;
        for t in 0..tile_count {
            let y0 = t * h / tile_count;
            let y1 = (t + 1) * h / tile_count;
            let mut tb = BlockCompressor::new(ClipInfo {
                height: (y1 - y0) as u32,
                ..info
            });
            if !has_search {
                tb.search = None;
            }
            tb.dense = dense;
            tile_blocks.push(tb);
        }
    }

    let collect = blocks.collect;
    let context = blocks.context;
    let offered = blocks.offered.as_ref();
    let mut tile_jobs: Vec<(&mut BlockCompressor, Vec<u8>, usize, usize)> = tile_blocks
        .iter_mut()
        .enumerate()
        .map(|(t, tb)| {
            let y0 = t * h / tile_count;
            let y1 = (t + 1) * h / tile_count;
            tb.collect = collect;
            tb.context = context;
            tb.offer_new = false;
            tb.offered = offered.cloned();
            (tb, Vec::new(), y0 * row_bytes, y1 * row_bytes)
        })
        .collect();

    crate::parallel::for_each_mut(&mut tile_jobs, |_, (tb, tile_out, start, end)| {
        let band_cur = &current[*start..*end];
        let band_ref = reference.map(|r| &r[*start..*end]);
        encode_spans(band_cur, band_ref, tile_out, tb, block_bytes);
    });

    let any_res = tile_jobs.iter().any(|(tb, _, _, _)| tb.used_residual);
    let send_tables = blocks.offer_new && blocks.offered.is_some() && any_res;
    write_pan(out, dx, dy);
    out.push(((tile_count - 1) as u8) | if send_tables { 0x80 } else { 0 });
    if send_tables {
        let tbl = blocks.offered.as_ref().unwrap().encode_header();
        varint(out, tbl.len() as u64);
        out.extend_from_slice(&tbl);
    }
    for (_, tile_out, _, _) in &tile_jobs[..tile_count - 1] {
        varint(out, tile_out.len() as u64);
    }
    for (_, tile_out, _, _) in &tile_jobs {
        out.extend_from_slice(tile_out);
    }
    send_tables
}

fn gather_picture_stats(
    info: ClipInfo,
    tile_count: usize,
    blocks: &mut BlockCompressor,
    tile_blocks: &mut [BlockCompressor],
    current: &[u8],
    reference: Option<&[u8]>,
) {
    if tile_count == 1 {
        blocks.gather(current, reference);
        return;
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let row_bytes = w * 4;
    let ctx = usize::from(blocks.context);
    crate::parallel::for_each_mut(tile_blocks, |t, tb| {
        tb.stats[ctx].clear();
        let y0 = t * h / tile_count;
        let y1 = (t + 1) * h / tile_count;
        let band_cur = &current[y0 * row_bytes..y1 * row_bytes];
        let band_ref = reference.map(|r| &r[y0 * row_bytes..y1 * row_bytes]);
        tb.gather(band_cur, band_ref);
    });
    for tb in tile_blocks {
        if !tb.stats[ctx].is_empty() {
            blocks.stats[ctx].merge(&tb.stats[ctx], 1);
            tb.stats[ctx].clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DEFAULT_BUDGET, Decoder};
    use std::io::Cursor;

    #[test]
    fn multi_tile_fixed_quality_round_trips_lossless_quantized_and_shared_keys() {
        for (color, drop_bits, dense) in [
            (Color::Srgb8, 0, false),
            (Color::Srgb8, 0, true),
            (Color::Srgb8, 2, false),
            (Color::Pq10, 0, false),
        ] {
            let info = ClipInfo {
                width: 97,
                height: 61,
                frames: 7,
                fps_num: 30,
                fps_den: 1,
                key_interval: 3,
                color,
                drop_bits,
            };
            let fb = info.frame_bytes().unwrap();
            let mut seed = 1337u32;
            let mut make_frame = |shift: u32, badge: u8| -> Vec<u8> {
                let mut out = Vec::with_capacity(fb);
                for y in 0..info.height {
                    for x in 0..info.width {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        let noise = (seed >> 28) as u8;
                        let r = ((x.wrapping_add(shift) * 5 + y * 3) as u8).wrapping_add(noise);
                        let g = ((x * 2 + y.wrapping_add(shift) * 4) as u8).wrapping_add(noise / 2);
                        let b = if x < 12 && y < 10 { badge } else { ((x ^ y) as u8).wrapping_add(noise) };
                        let a = 255u8;
                        out.extend_from_slice(&[r, g, b, a]);
                    }
                }
                out
            };
            // Frame 0: key; 1: pan/delta; 2: hold; 3: identical shared key; 4: delta; 5: delta; 6: patched key
            let f0 = make_frame(0, 10);
            let f1 = make_frame(2, 10);
            let f2 = f1.clone();
            let f3 = f0.clone();
            let f4 = make_frame(4, 20);
            let f5 = make_frame(5, 30);
            let f6 = make_frame(0, 99);
            let frames = [f0, f1, f2, f3, f4, f5, f6];

            let mut coded = Vec::new();
            let mut enc = Encoder::new(&mut coded, info).unwrap().with_tile_count(4);
            if dense {
                enc = enc.with_dense_search();
            }
            for f in &frames {
                enc.write_frame(f).unwrap();
            }
            enc.finish().unwrap();

            let mut dec = Decoder::open(Cursor::new(&coded), DEFAULT_BUDGET).unwrap();
            for (idx, orig) in frames.iter().enumerate() {
                let expected = quantize(orig, color, drop_bits);
                let got = dec.decode(idx as u32).unwrap();
                assert_eq!(got.pixels, expected.as_ref(), "mismatch on frame {idx} ({color:?}, q={drop_bits})");
                if idx == 2 {
                    assert_eq!(got.dirty_rows, 0..0);
                }
            }
            // Random-access seeks across GOPs and shared keys
            for idx in [6u32, 3, 1, 5, 0, 4, 2] {
                let expected = quantize(&frames[idx as usize], color, drop_bits);
                assert_eq!(dec.decode(idx).unwrap().pixels, expected.as_ref());
            }
        }
    }
}
