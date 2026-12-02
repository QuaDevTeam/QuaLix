mod packet;
use crate::format::*;
use crate::invalid;
use packet::{Scratch, decode_packet};
use std::io::{self, BufRead, Read, Seek, SeekFrom};
use std::ops::Range;

pub struct Frame<'a> {
    pub pixels: &'a [u8],
    /// Half-open vertical upload range relative to the preceding successful
    /// call. Empty for a held frame. The first decoded picture is fully dirty.
    pub dirty_rows: Range<u32>,
}

#[derive(Debug, Clone, Copy)]
pub struct MemoryUsage {
    pub surface: usize,
    pub key_index: usize,
    pub block_scratch: usize,
}

impl MemoryUsage {
    pub fn bytes(self) -> usize {
        self.surface + self.key_index + self.block_scratch
    }
}

pub struct Decoder<R, B = Vec<u8>> {
    reader: R,
    info: ClipInfo,
    offsets: Vec<u64>,
    data_end: u64,
    position: u64,
    current: Option<u32>,
    surface_key: Option<u64>,
    surface: B,
    scratch: Scratch,
}

impl<R: BufRead + Seek> Decoder<R> {
    /// The reader's address space is exactly one clip, starting at offset zero.
    /// The budget covers the output/reference, key index and worst block scratch.
    /// The caller owns input storage, I/O buffering and presentation surfaces.
    pub fn open(reader: R, budget: usize) -> io::Result<Self> {
        Self::build(reader, budget, |size| {
            let mut pixels = Vec::new();
            pixels.try_reserve_exact(size).map_err(io::Error::other)?;
            pixels.resize(size, 0);
            Ok(pixels)
        })
    }
}

impl<'a, R: BufRead + Seek> Decoder<R, &'a mut [u8]> {
    /// Decode directly into a persistent, tightly packed caller-owned surface.
    /// The same byte budget includes this surface. Synchronize GPU access
    /// before each mutable decode and preserve the contents between calls.
    pub fn open_into(reader: R, budget: usize, pixels: &'a mut [u8]) -> io::Result<Self> {
        Self::build(reader, budget, |size| {
            if size == pixels.len() {
                Ok(pixels)
            } else {
                Err(invalid("wrong host surface length"))
            }
        })
    }
}

impl<R: BufRead + Seek, B: AsRef<[u8]> + AsMut<[u8]>> Decoder<R, B> {
    fn build(
        mut reader: R,
        budget: usize,
        surface: impl FnOnce(usize) -> io::Result<B>,
    ) -> io::Result<Self> {
        reader.rewind()?;
        let info = ClipInfo::read(&mut reader)?;
        let frame_bytes = info.frame_bytes()?;
        let table_bytes = info.groups() * 8;
        let motion = if info.drop_bits == ADAPTIVE_QUANTIZATION {
            crate::adaptive::scratch_bytes(info.width as usize, info.height as usize)
        } else {
            0
        };
        if frame_bytes + table_bytes + 2 * BLOCK_BYTES + crate::entropy::TABLE_BYTES + motion
            > budget
        {
            return Err(invalid("decoder working set exceeds caller budget"));
        }
        let frame_prefix = if info.drop_bits == ADAPTIVE_QUANTIZATION {
            8
        } else {
            4
        };
        let file_bytes = reader.seek(SeekFrom::End(0))?;
        let data_end = file_bytes
            .checked_sub(table_bytes as u64)
            .filter(|&end| end >= HEADER_BYTES + frame_prefix * u64::from(info.frames))
            .ok_or_else(|| invalid("truncated frame data or key index"))?;
        reader.seek(SeekFrom::Start(data_end))?;
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(info.groups())
            .map_err(io::Error::other)?;
        for g in 0..info.groups() {
            let mut bytes = [0; 8];
            reader.read_exact(&mut bytes)?;
            let offset = u64::from_le_bytes(bytes);
            if (g == 0 && offset != HEADER_BYTES)
                || offset >= data_end
                || offsets.last().is_some_and(|&previous| {
                    previous >= offset
                        || offset - previous < frame_prefix * u64::from(info.key_interval)
                })
            {
                return Err(invalid("invalid key index"));
            }
            offsets.push(offset);
        }
        let last_frames = (info.frames - 1) % info.key_interval + 1;
        if data_end - offsets[offsets.len() - 1] < frame_prefix * u64::from(last_frames) {
            return Err(invalid("truncated last frame group"));
        }
        reader.seek(SeekFrom::Start(HEADER_BYTES))?;
        let surface = surface(frame_bytes)?;
        Ok(Self {
            reader,
            info,
            offsets,
            data_end,
            position: HEADER_BYTES,
            current: None,
            surface_key: None,
            surface,
            scratch: Scratch::default(),
        })
    }

    pub fn info(&self) -> ClipInfo {
        self.info
    }

    pub fn memory_usage(&self) -> MemoryUsage {
        MemoryUsage {
            surface: self.surface.as_ref().len(),
            key_index: self.offsets.capacity() * 8,
            block_scratch: self.scratch.capacity(),
        }
    }

    /// Seek by presentation frame or continue in place. A failed decode
    /// invalidates the reference. The next request restarts at a key picture.
    pub fn decode(&mut self, frame: u32) -> io::Result<Frame<'_>> {
        if frame >= self.info.frames {
            return Err(invalid("frame outside clip"));
        }
        let first = frame - frame % self.info.key_interval;
        let mut dirty = 0..0;
        if self.current != Some(frame) {
            let previous = self.current.take();
            if previous.is_none() {
                self.surface_key = None;
            }
            let start = if let Some(n) = previous.filter(|&n| n < frame && n + 1 >= first) {
                n + 1
            } else {
                self.position = self.offsets[(first / self.info.key_interval) as usize];
                self.reader.seek(SeekFrom::Start(self.position))?;
                first
            };
            for number in start..=frame {
                let rows = self.read_frame(number, true)?;
                extend_range(&mut dirty, rows);
            }
            self.current = Some(frame);
        }
        Ok(Frame {
            pixels: self.surface.as_ref(),
            dirty_rows: dirty,
        })
    }

    fn read_frame(&mut self, n: u32, allow_shared: bool) -> io::Result<Range<u32>> {
        let group = (n / self.info.key_interval) as usize;
        let group_end = self
            .offsets
            .get(group + 1)
            .copied()
            .unwrap_or(self.data_end);
        if group_end - self.position < 4 {
            return Err(invalid("missing frame length"));
        }
        let field = read_u32(&mut self.reader)?;
        let shared = field & KEY_SHARED != 0;
        let length = u64::from(field & !KEY_SHARED);
        if length > group_end - self.position - 4 {
            return Err(invalid("frame exceeds group"));
        }
        let end = self.position + 4 + length;
        let last = n + 1 == self.info.frames || (n + 1).is_multiple_of(self.info.key_interval);
        if last && end != group_end {
            return Err(invalid(
                "packet crosses group boundary or leaves trailing bytes",
            ));
        }
        let key = n.is_multiple_of(self.info.key_interval);
        let rows = if self.info.drop_bits == ADAPTIVE_QUANTIZATION {
            if shared || length < 4 {
                return Err(invalid("invalid adaptive packet header"));
            }
            let frame_start = self.position;
            let used = u64::from(read_u32(&mut self.reader)?);
            if used > length - 4 || (key && used == 0) {
                return Err(invalid("invalid adaptive picture length"));
            }
            let rows = if used == 0 {
                0..0
            } else {
                let mut tag = [0; 1];
                self.reader.read_exact(&mut tag)?;
                if tag[0] == crate::adaptive::SHARED_KEY {
                    if !key || !allow_shared {
                        return Err(invalid("invalid shared key"));
                    }
                    let mut payload = self.reader.by_ref().take(used - 1);
                    let back = packet::number(&mut payload)?;
                    if back == 0 || back > group as u64 {
                        return Err(invalid("key alias must name an earlier key"));
                    }
                    let patch = payload.limit();
                    let original = group - back as usize;
                    let target = self.offsets[original];
                    let mut rows = 0..0;
                    if self.surface_key != Some(target) {
                        self.reader.seek(SeekFrom::Start(target))?;
                        self.position = target;
                        rows = self.read_frame(original as u32 * self.info.key_interval, false)?;
                        self.reader
                            .seek(SeekFrom::Start(frame_start + 8 + (used - patch)))?;
                    }
                    self.scratch.entropy.reset();
                    if patch > 0 {
                        let mut patch_tag = [0; 1];
                        self.reader.read_exact(&mut patch_tag)?;
                        if patch_tag[0] == crate::adaptive::SHARED_KEY {
                            return Err(invalid("invalid shared key patch"));
                        }
                        self.surface_key = None;
                        if patch_tag[0] <= 4 {
                            extend_range(
                                &mut rows,
                                self.read_picture(patch - 1, false, patch_tag[0])?,
                            );
                        } else {
                            let mut r = self.reader.by_ref().take(patch - 1);
                            crate::adaptive::decode(
                                patch_tag[0],
                                &mut r,
                                self.info,
                                self.surface.as_mut(),
                                false,
                                &mut self.scratch.motion,
                            )?;
                            if r.limit() != 0 {
                                return Err(invalid("trailing adaptive data"));
                            }
                            extend_range(&mut rows, 0..self.info.height);
                        }
                    } else {
                        self.surface_key = Some(target);
                    }
                    rows
                } else {
                    self.surface_key = None;
                    self.scratch.entropy.reset();
                    let rows = if tag[0] <= 4 {
                        self.read_picture(used - 1, key, tag[0])?
                    } else {
                        let mut r = self.reader.by_ref().take(used - 1);
                        crate::adaptive::decode(
                            tag[0],
                            &mut r,
                            self.info,
                            self.surface.as_mut(),
                            key,
                            &mut self.scratch.motion,
                        )?;
                        if r.limit() != 0 {
                            return Err(invalid("trailing adaptive data"));
                        }
                        0..self.info.height
                    };
                    if key {
                        self.surface_key = Some(frame_start);
                    }
                    rows
                }
            };
            if used < length - 4 {
                self.reader.seek(SeekFrom::Start(end))?;
            }
            rows
        } else if shared {
            if !key || !allow_shared {
                return Err(invalid("invalid shared key"));
            }
            let mut payload = self.reader.by_ref().take(length);
            let back = packet::number(&mut payload)?;
            if back == 0 || back > group as u64 {
                return Err(invalid("key alias must name an earlier key"));
            }
            let patch = payload.limit();
            let original = group - back as usize;
            let target = self.offsets[original];
            let mut rows = 0..0;
            if self.surface_key != Some(target) {
                self.reader.seek(SeekFrom::Start(target))?;
                self.position = target;
                rows = self.read_frame(original as u32 * self.info.key_interval, false)?;
                self.reader.seek(SeekFrom::Start(end - patch))?;
            }
            // An alias borrows only the pixels, even if we just decoded the
            // materialized picture and loaded its tables to reconstruct them.
            self.scratch.entropy.reset();
            if patch > 0 {
                extend_range(
                    &mut rows,
                    self.read_picture(patch, false, self.info.drop_bits)?,
                );
            }
            rows
        } else if length == 0 && !key {
            0..0
        } else {
            if key {
                self.scratch.entropy.reset();
            }
            let rows = self.read_picture(length, key, self.info.drop_bits)?;
            if key {
                self.surface_key = Some(self.position);
            }
            rows
        };
        self.position = end;
        Ok(rows)
    }

    fn read_picture(&mut self, length: u64, key: bool, drop_bits: u8) -> io::Result<Range<u32>> {
        self.surface_key = None;
        let mut packet = self.reader.by_ref().take(length);
        let rows = decode_packet(
            &mut packet,
            ClipInfo {
                drop_bits,
                ..self.info
            },
            self.surface.as_mut(),
            &mut self.scratch,
            key,
        )?;
        if packet.limit() != 0 {
            return Err(invalid("trailing packet data"));
        }
        Ok(rows)
    }
}

fn extend_range(total: &mut Range<u32>, next: Range<u32>) {
    if next.is_empty() {
        return;
    }
    if total.start == total.end {
        *total = next;
    } else {
        total.start = total.start.min(next.start);
        total.end = total.end.max(next.end);
    }
}
