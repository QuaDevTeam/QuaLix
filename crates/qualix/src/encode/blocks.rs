use super::spans::{command, varint};
use crate::{block_search::BlockSearch, format::*};
use lz4_flex::block::{CompressTable, compress_into_with_table, get_maximum_output_size};
use std::collections::HashMap;
use std::ops::Range;

/// An LZ4 mode (or `RAW`), its bytes, and the bound its search used.
type Compressed = (u8, Vec<u8>, usize);

const MODES: [u8; 5] = [PACKED, DIFFERENCES, LANES, LEFT_LANES, TIME_LANES];

/// A deeper search runs only when its starting size is within reach of the
/// best candidate so far.
fn within_reach(n: usize, best: usize) -> bool {
    n <= best + best / 3 + 24
}

pub(super) struct BlockCompressor {
    pub(super) info: ClipInfo,
    residual: crate::residual::Search,
    table: CompressTable,
    pub(super) search: Option<BlockSearch>,
    differences: Vec<u8>,
    temporal: Vec<u8>,
    lanes: Vec<u8>,
    trial: Vec<u8>,
    pub(super) dense: bool,
    /// Gather residual statistics for this frame's code tables.
    pub(super) collect: bool,
    /// Per reference context, so a shared-key patch gets its own tables.
    pub(super) stats: [crate::entropy::Stats; 2],
    /// Blocks from the selected segmentation to count on the first pass.
    pub(super) training: Vec<(Range<usize>, u8)>,
    /// Codes opcode 8 may use in the current pass.
    pub(super) offered: Option<crate::entropy::Tables>,
    /// The offered codes are new and must be sent with the packet; otherwise
    /// the decoder already holds them from an earlier packet of the group.
    pub(super) offer_new: bool,
    /// The packet being written has not yet carried the new table set.
    pub(super) tables_pending: bool,
    /// Whether any span in the current pass emitted a `RESIDUAL` block.
    pub(super) used_residual: bool,
    /// Which reference the spans are coded against, for the LZ4 cache.
    pub(super) context: u8,
    /// Byte-compressed outcome per block of the current frame. Code tables
    /// do not affect it, so the second pass reuses the first pass's work.
    /// Each entry keeps the bound its deeper searches were limited by.
    cache: HashMap<(u8, usize, usize), Compressed>,
    entropy_body: Vec<u8>,
    entropy_trial: Vec<u8>,
}

impl BlockCompressor {
    pub(super) fn new(info: ClipInfo) -> Self {
        Self {
            info,
            residual: crate::residual::Search::default(),
            table: CompressTable::small(),
            search: Some(BlockSearch::new()),
            differences: Vec::with_capacity(BLOCK_BYTES),
            temporal: Vec::with_capacity(BLOCK_BYTES),
            lanes: vec![0; BLOCK_BYTES],
            trial: vec![0; get_maximum_output_size(BLOCK_BYTES)],
            dense: false,
            collect: false,
            stats: Default::default(),
            training: Vec::new(),
            offered: None,
            offer_new: false,
            tables_pending: false,
            used_residual: false,
            context: 0,
            cache: HashMap::new(),
            entropy_body: Vec::new(),
            entropy_trial: Vec::new(),
        }
    }

    pub(super) fn begin_frame(&mut self) {
        self.cache.clear();
        self.context = 0;
    }

    /// Whether the packet just encoded carries the offered new table set.
    pub(super) fn sends(&self) -> bool {
        self.offer_new && self.offered.is_some() && !self.tables_pending
    }

    pub(super) fn gather(&mut self, frame: &[u8], reference: Option<&[u8]>) {
        for (range, mode) in self.training.drain(..) {
            let (z, levels) = self.residual.residuals(
                frame,
                reference,
                range.start / 4,
                range.len() / 4,
                self.info,
                mode,
            );
            self.stats[usize::from(self.context)].add(z, levels);
        }
    }

    /// Fast LZ4 over every transform: sizes per mode, and the chosen mode
    /// and bytes, preferring a cheaper reconstruction when sizes are close.
    fn fast(&mut self, pixels: &[u8], previous: Option<&[u8]>) -> Fast {
        let mut fast = Fast {
            sizes: [usize::MAX; MODES.len()],
            tag: RAW,
            best: Vec::new(),
            limit: pixels.len().saturating_sub(2),
        };
        if pixels.len() / 4 < 8 {
            return fast;
        }
        self.differences.clear();
        let mut last = 0u32;
        for p in pixels.as_chunks::<4>().0 {
            let word = u32::from_le_bytes(*p);
            self.differences
                .extend_from_slice(&word.wrapping_sub(last).to_le_bytes());
            last = word;
        }
        if let Some(old) = previous {
            self.temporal.clear();
            for (p, q) in pixels.as_chunks::<4>().0.iter().zip(old.as_chunks::<4>().0) {
                let v = u32::from_le_bytes(*p).wrapping_sub(u32::from_le_bytes(*q));
                self.temporal.extend_from_slice(&v.to_le_bytes());
            }
        }
        for (m, &mode) in MODES.iter().enumerate() {
            if mode == TIME_LANES && previous.is_none() {
                continue;
            }
            let src = source(
                mode,
                pixels,
                &self.differences,
                &self.temporal,
                &mut self.lanes,
            );
            let n = compress_into_with_table(src, &mut self.trial, &mut self.table)
                .expect("maximum LZ4 output buffer");
            fast.sizes[m] = n;
            if n < fast.limit {
                fast.tag = mode;
                fast.best.clear();
                fast.best.extend_from_slice(&self.trial[..n]);
                fast.limit = n - n / 32;
            }
        }
        fast
    }

    /// Deeper match searches over a fast result. `bound` is the size another
    /// representation already achieves; searches out of its reach are skipped.
    fn refine(&mut self, pixels: &[u8], fast: Fast, bound: usize) -> (u8, Vec<u8>) {
        let Fast {
            sizes,
            mut tag,
            mut best,
            ..
        } = fast;
        let Some(mut search) = self.search.take() else {
            return (tag, best);
        };
        // A stronger match search, on the chosen mode, then (dense) on every
        // competitive mode. Skipped when a residual span is clearly smaller.
        if tag != RAW && best.len() >= 32 && within_reach(best.len(), bound) {
            let src = source(
                tag,
                pixels,
                &self.differences,
                &self.temporal,
                &mut self.lanes,
            );
            let compact = search.encode(src, 32);
            if compact.len() < best.len() {
                best = compact.to_vec();
            }
        }
        if self.dense {
            // Every competitive mode, with the limit tightening in mode order.
            let mut dense = (RAW, Vec::new());
            let mut dense_limit = pixels.len().saturating_sub(2);
            for (m, &mode) in MODES.iter().enumerate() {
                let n = sizes[m];
                if n == usize::MAX {
                    continue;
                }
                let src = source(
                    mode,
                    pixels,
                    &self.differences,
                    &self.temporal,
                    &mut self.lanes,
                );
                let deeper = n >= 32 && within_reach(n, dense_limit) && within_reach(n, bound);
                let stronger = if deeper {
                    Some(search.encode(src, 96))
                } else {
                    None
                };
                match stronger {
                    Some(bytes) if bytes.len() < n && bytes.len() < dense_limit => {
                        dense_limit = bytes.len();
                        dense = (mode, bytes.to_vec());
                    }
                    _ if n < dense_limit => {
                        dense_limit = n;
                        let fast = compress_into_with_table(src, &mut self.trial, &mut self.table)
                            .expect("maximum LZ4 output buffer");
                        dense = (mode, self.trial[..fast].to_vec());
                    }
                    _ => (),
                }
            }
            if dense.0 != RAW && (tag == RAW || dense.1.len() < best.len()) {
                (tag, best) = dense;
            }
        }
        self.search = Some(search);
        (tag, best)
    }

    /// Encode frame bytes `range` as one span. Residual prediction may read
    /// any earlier pixel of `frame`, which the decoder has already rebuilt.
    pub(super) fn emit(
        &mut self,
        frame: &[u8],
        reference: Option<&[u8]>,
        range: Range<usize>,
        out: &mut Vec<u8>,
    ) {
        let pixels = &frame[range.clone()];
        let previous = reference.map(|r| &r[range.clone()]);
        let (start, count) = (range.start / 4, pixels.len() / 4);
        if pixels.as_chunks::<4>().0.iter().all(|p| p == &pixels[..4]) {
            command(out, FILL, count);
            out.extend_from_slice(&pixels[..4]);
            return;
        }
        let raw = pixels.len().saturating_sub(2);
        let key = (self.context, range.start, range.end);
        let cached = self.cache.remove(&key);
        let fast = match &cached {
            Some(_) => None,
            None => Some(self.fast(pixels, previous)),
        };
        // The residual candidate. Skip it when bytes already compress 48:1.
        let lz4_hint = match (&cached, &fast) {
            (Some((t, b, _)), _)
            | (
                None,
                Some(Fast {
                    tag: t, best: b, ..
                }),
            ) if *t != RAW => b.len(),
            _ => raw,
        };
        let mut residual = None;
        let mut ranked = None;
        if self.search.is_some()
            && lz4_hint * 48 >= pixels.len()
            && (self.collect || self.offered.is_some())
        {
            let info = self.info;
            let (modes, used) = self.residual.ranked(frame, reference, start, count, info);
            ranked = Some(modes[0]);
            if let Some(tables) = &self.offered {
                for &(_, mode) in &modes[..used.min(if self.dense { 3 } else { 2 })] {
                    let (z, levels) = self
                        .residual
                        .residuals(frame, reference, start, count, info, mode);
                    self.entropy_trial.clear();
                    if tables.encode(mode, z, levels, false, &mut self.entropy_trial)
                        && self.entropy_trial.len() < residual.map_or(raw, |(n, _)| n)
                    {
                        residual = Some((self.entropy_trial.len(), mode));
                        std::mem::swap(&mut self.entropy_body, &mut self.entropy_trial);
                    }
                }
            }
        }
        // Reuse a cached result only if it was searched at least as deeply.
        let bound = residual.map_or(raw, |(n, _)| n);
        let (lz4_tag, lz4, searched) = match (cached, fast) {
            (Some(entry), _) if entry.2 >= bound => entry,
            (_, fast) => {
                let fast = fast.unwrap_or_else(|| self.fast(pixels, previous));
                let (tag, bytes) = self.refine(pixels, fast, bound);
                (tag, bytes, bound)
            }
        };
        let lz4_len = if lz4_tag == RAW { raw } else { lz4.len() };
        let mut use_residual = false;
        if let Some((n, mode)) = residual
            && n < lz4_len
        {
            use_residual = true;
            if self.tables_pending {
                let (z, levels) = self
                    .residual
                    .residuals(frame, reference, start, count, self.info, mode);
                self.entropy_body.clear();
                let tables = self.offered.as_ref().unwrap();
                use_residual = tables.encode(mode, z, levels, true, &mut self.entropy_body);
                self.tables_pending = !use_residual;
            }
        }
        // Statistics come from blocks a residual span codes or could code: a
        // span from these codes, or one estimated within reach of LZ4 when no
        // usable code exists yet.
        if self.collect
            && let Some((score, mode)) = ranked
        {
            let samples = count.div_ceil((count / 64).max(1));
            let estimate = score as usize * count / samples / 8;
            if use_residual && let Some((_, chosen)) = residual {
                self.training.push((range, chosen));
            } else if residual.is_none() && estimate < lz4_len + lz4_len / 2 {
                self.training.push((range, mode));
            }
        }
        if use_residual {
            self.used_residual = true;
            command(out, RESIDUAL, count);
            varint(out, self.entropy_body.len() as u64);
            out.extend_from_slice(&self.entropy_body);
        } else if lz4_tag == RAW {
            command(out, RAW, count);
            out.extend_from_slice(pixels);
        } else {
            command(out, lz4_tag, count);
            varint(out, lz4.len() as u64);
            out.extend_from_slice(&lz4);
        }
        if self.collect || self.offered.is_some() {
            self.cache.insert(key, (lz4_tag, lz4, searched));
        }
    }
}

struct Fast {
    sizes: [usize; MODES.len()],
    tag: u8,
    best: Vec<u8>,
    limit: usize,
}

/// The transformed bytes an LZ4 mode compresses.
fn source<'a>(
    mode: u8,
    pixels: &'a [u8],
    differences: &'a [u8],
    temporal: &'a [u8],
    lanes: &'a mut [u8],
) -> &'a [u8] {
    let lanes = &mut lanes[..pixels.len()];
    match mode {
        PACKED => return pixels,
        DIFFERENCES => return differences,
        LANES => separate_lanes(pixels, lanes),
        LEFT_LANES => separate_lanes(differences, lanes),
        TIME_LANES => separate_lanes(temporal, lanes),
        _ => unreachable!(),
    }
    lanes
}

fn separate_lanes(words: &[u8], lanes: &mut [u8]) {
    let count = words.len() / 4;
    let (r, rest) = lanes.split_at_mut(count);
    let (g, rest) = rest.split_at_mut(count);
    let (b, a) = rest.split_at_mut(count);
    crate::simd::separate_lanes(words.as_chunks::<4>().0, r, g, b, a);
}
