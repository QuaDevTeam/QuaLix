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
        Ok(Self {
            writer,
            info,
            previous: Vec::new(),
            packet: Vec::new(),
            alternate: Vec::new(),
            blocks: BlockCompressor::new(info),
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
        write_pan(&mut self.packet, dx, dy);
        if key
            && current
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p == &current[..4])
        {
            command(&mut self.packet, FILL, current.len() / 4);
            self.packet.extend_from_slice(&current[..4]);
        } else if key && self.raw_keys {
            command(&mut self.packet, RAW, current.len() / 4);
            self.packet.extend_from_slice(current);
        } else {
            encode_spans(
                current,
                reference,
                &mut self.packet,
                &mut self.blocks,
                BLOCK_BYTES,
            );
            self.packet_sends = self.blocks.sends();
            let row = self.info.width as usize * 4;
            let aligned = BLOCK_BYTES / row * row;
            if self.blocks.dense
                && aligned != 0
                && aligned != BLOCK_BYTES
                && current.len() > aligned
            {
                self.alternate.clear();
                write_pan(&mut self.alternate, dx, dy);
                let standard = std::mem::take(&mut self.blocks.training);
                encode_spans(
                    current,
                    reference,
                    &mut self.alternate,
                    &mut self.blocks,
                    aligned,
                );
                if self.alternate.len() < self.packet.len() {
                    std::mem::swap(&mut self.packet, &mut self.alternate);
                    self.packet_sends = self.blocks.sends();
                } else {
                    self.blocks.training = standard;
                }
            }
            self.blocks.gather(current, reference);
        }
        // Bound expansion for incompressible material.
        if self.packet.len() > current.len() + 7 {
            self.packet.clear();
            self.packet.extend_from_slice(&[0, 0]);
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
        write_pan(&mut self.alternate, shift.0, shift.1);
        // The patch codes against the key, not the previous picture.
        self.blocks.context = 1;
        encode_spans(
            current,
            Some(reference),
            &mut self.alternate,
            &mut self.blocks,
            BLOCK_BYTES,
        );
        self.blocks.gather(current, Some(reference));
        self.blocks.context = 0;
        let smaller = self.alternate.len() < self.packet.len();
        if smaller {
            std::mem::swap(&mut self.packet, &mut self.alternate);
            self.packet_sends = self.blocks.sends();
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
