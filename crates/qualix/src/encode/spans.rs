use super::blocks::BlockCompressor;
use crate::format::SKIP;
use std::ops::Range;

/// Append an unsigned LEB128 number.
pub(super) fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// A span header is one number: `(count − 1) × 16 + opcode`.
pub(super) fn command(out: &mut Vec<u8>, tag: u8, count: usize) {
    varint(out, ((count as u64 - 1) << 4) | u64::from(tag));
}

pub(super) fn encode_spans(
    current: &[u8],
    previous: Option<&[u8]>,
    out: &mut Vec<u8>,
    blocks: &mut BlockCompressor,
    block_bytes: usize,
) {
    blocks.tables_pending = blocks.offered.is_some() && blocks.offer_new;
    blocks.used_residual = false;
    let mut spans = Spans {
        frame: current,
        reference: previous,
        out,
        blocks,
        skipped: 0,
    };
    for start in (0..current.len()).step_by(block_bytes) {
        let range = start..(start + block_bytes).min(current.len());
        if previous.is_some() {
            spans.delta(range);
        } else {
            spans.changed(range);
        }
    }
    spans.flush_skip();
}

struct Spans<'a> {
    frame: &'a [u8],
    reference: Option<&'a [u8]>,
    out: &'a mut Vec<u8>,
    blocks: &'a mut BlockCompressor,
    skipped: usize,
}

impl Spans<'_> {
    fn flush_skip(&mut self) {
        if self.skipped > 0 {
            command(self.out, SKIP, self.skipped);
            self.skipped = 0;
        }
    }

    fn changed(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.flush_skip();
            self.blocks
                .emit(self.frame, self.reference, range, self.out);
        }
    }

    // Byte ranges of the frame; every bound is a multiple of four.
    fn delta(&mut self, range: Range<usize>) {
        let old = self.reference.unwrap();
        let (pixels, before) = (&self.frame[range.clone()], &old[range.clone()]);
        if pixels == before {
            self.skipped += pixels.len() / 4;
            return;
        }
        let pairs = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(before.as_chunks::<4>().0);
        let leading = pairs.clone().take_while(|(a, b)| a == b).count();
        let trailing = pairs.rev().take_while(|(a, b)| a == b).count();
        self.skipped += leading;
        self.flush_skip();
        let active = range.start + leading * 4..range.end - trailing * 4;
        let split_start = self.out.len();
        let sample_start = self.blocks.training.len();
        let pending = self.blocks.tables_pending;
        let used_before = self.blocks.used_residual;
        let mut start = active.start;
        let mut equal = 0;
        let mut skipped_inside = 0;
        for i in (active.start..active.end).step_by(4) {
            if self.frame[i..i + 4] == old[i..i + 4] {
                equal += 1;
                continue;
            }
            // A narrow exposed border in a pan can occur on every row inside
            // this block. Keep long interior runs on the existing surface.
            if equal >= SPLIT_RUN {
                let end = i - equal * 4;
                self.changed(start..end);
                command(self.out, SKIP, equal);
                skipped_inside += equal;
                start = i;
            }
            equal = 0;
        }
        self.changed(start..active.end);
        // Across active motion, encoding internal zero residuals can cost less
        // than emitting many tiny spans. Sparse exposed borders keep their skips.
        let length = active.len() / 4;
        if self.blocks.search.is_some()
            && skipped_inside > 0
            && skipped_inside < length - length / 16
        {
            let split_end = self.out.len();
            let sample_end = self.blocks.training.len();
            // Both alternatives start from the same table state. The kept one
            // decides whether the packet still owes its tables.
            let split_pending = self.blocks.tables_pending;
            let split_used = self.blocks.used_residual;
            self.blocks.tables_pending = pending;
            self.blocks.used_residual = used_before;
            self.blocks
                .emit(self.frame, self.reference, active, self.out);
            let merged_len = self.out.len() - split_end;
            if merged_len < split_end - split_start {
                self.out.copy_within(split_end.., split_start);
                self.out.truncate(split_start + merged_len);
                self.blocks.training.drain(sample_start..sample_end);
            } else {
                self.out.truncate(split_end);
                self.blocks.training.truncate(sample_end);
                self.blocks.tables_pending = split_pending;
                self.blocks.used_residual = split_used;
            }
        }
        self.skipped = trailing;
    }
}

/// Unchanged runs at least this long inside an active block become skips.
const SPLIT_RUN: usize = 8;
