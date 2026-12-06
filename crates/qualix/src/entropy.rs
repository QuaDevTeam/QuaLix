//! Static canonical prefix codes for folded residual samples (opcode 8).
//!
//! The encoder sends new tables with its first residual span. Pixel
//! tables code the red, green and blue residuals of a pixel together when each
//! is below 4, or an escape. Channel tables code escaped samples and alpha one
//! at a time. Neighbouring residuals select the table.
use crate::invalid;
use std::io;

/// Longest code, in bits. Decoder tables have one slot per 9-bit pattern.
pub(crate) const LONGEST: u32 = 9;
const SLOTS: usize = 1 << LONGEST;
/// Pixel tables are indexed by the previous pixel's residual level and by the
/// texture level of the already decoded neighbourhood.
const RESIDUAL_LEVELS: usize = 8;
pub(crate) const ACTIVITY_LEVELS: usize = 4;
pub(crate) const PIXEL_TABLES: usize = RESIDUAL_LEVELS * ACTIVITY_LEVELS;
pub(crate) const BUCKETS: usize = 8;
pub(crate) const TABLES: usize = PIXEL_TABLES + 4 * BUCKETS;
/// Worst-case decoder table storage, two bytes per slot.
pub(crate) const TABLE_BYTES: usize = TABLES * SLOTS * 2;
/// Joint pixel symbols cover per-channel values 0..JOINT.
const JOINT: u16 = 4;
const ESCAPE: usize = 64;
pub(crate) const PIXEL_SYMBOLS: usize = ESCAPE + 1;
pub(crate) const HAS_TABLES: u8 = 8;
/// Escaped channels are coded green first, so red and blue can use it.
const ORDER: [usize; 3] = [1, 0, 2];
const MISSING: u16 = u16::MAX;

fn pixel_table(previous: [u16; 4], activity: u8) -> usize {
    let a = u32::from(previous[0]) + u32::from(previous[1]) + u32::from(previous[2]);
    ((32 - a.leading_zeros()) as usize).min(RESIDUAL_LEVELS - 1) * ACTIVITY_LEVELS
        + usize::from(activity)
}

fn channel_table(c: usize, left: u16, green: u16) -> usize {
    let a = 2 * u32::from(left) + u32::from(green);
    PIXEL_TABLES + c * BUCKETS + ((32 - a.leading_zeros()) as usize).min(BUCKETS - 1)
}

/// Number of channel tokens that can occur for a coded width.
pub(crate) fn token_limit(width: u8) -> usize {
    if width <= 4 {
        1 << width
    } else {
        2 * usize::from(width) + 8
    }
}

fn symbol_limit(t: usize, widths: [u8; 4]) -> usize {
    if t < PIXEL_TABLES {
        PIXEL_SYMBOLS
    } else {
        token_limit(widths[(t - PIXEL_TABLES) / BUCKETS])
    }
}

/// Values below 16 are tokens. A larger value of bit length `e` is token
/// `16 + 2(e − 5) + m`, where `m` is its second highest bit, followed by
/// its `e − 2` low bits.
#[cfg(feature = "encode")]
fn token(z: u16) -> (usize, u32, u32) {
    if z < 16 {
        return (usize::from(z), 0, 0);
    }
    let e = 16 - z.leading_zeros();
    let tok = 16 + 2 * (e - 5) + u32::from((z >> (e - 2)) & 1);
    (tok as usize, e - 2, u32::from(z) & ((1 << (e - 2)) - 1))
}

/// Channel slots hold the total bits to consume, the prefix length and the
/// high digits of the value. A single lookup also handles zero-bit codes.
fn decode_entry(table: usize, symbol: usize, prefix: u32) -> u16 {
    let symbol = symbol as u16;
    let prefix = prefix as u16;
    if table < PIXEL_TABLES {
        return symbol | (prefix << 7);
    }
    let (high, suffix) = if symbol < 16 {
        (symbol, 0)
    } else {
        (2 | (symbol & 1), 3 + (symbol - 16) / 2)
    };
    high | (prefix << 4) | ((prefix + suffix) << 8)
}

/// Canonical codes: shorter codes first, equal lengths in symbol order.
fn canonical(lengths: &[u32], mut assign: impl FnMut(usize, u32, u32)) {
    let mut code = 0u32;
    for len in 1..=LONGEST {
        for (s, _) in lengths.iter().enumerate().filter(|&(_, &l)| l == len) {
            assign(s, code, len);
            code += 1;
        }
        code <<= 1;
    }
}

/// Codes are sent first bit first in a least-significant-first stream.
fn reverse(code: u32, len: u32) -> u32 {
    code.reverse_bits() >> (32 - len)
}

pub(crate) struct Bits<'a> {
    data: &'a [u8],
    window: u64,
    valid: u32,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            window: 0,
            valid: 0,
        }
    }

    /// Make at least 32 bits available unless the input is ending.
    #[inline(always)]
    fn fill(&mut self) {
        if self.valid < 32 {
            if let Some((next, rest)) = self.data.split_first_chunk::<4>() {
                self.window |= u64::from(u32::from_le_bytes(*next)) << self.valid;
                self.valid += 32;
                self.data = rest;
            } else {
                while self.valid <= 56
                    && let Some((&b, rest)) = self.data.split_first()
                {
                    self.window |= u64::from(b) << self.valid;
                    self.valid += 8;
                    self.data = rest;
                }
            }
        }
    }

    #[inline(always)]
    fn take(&mut self, n: u32) -> io::Result<u32> {
        if self.valid < n {
            return Err(invalid("short entropy-coded residual"));
        }
        let v = (self.window & ((1u64 << n) - 1)) as u32;
        self.window >>= n;
        self.valid -= n;
        Ok(v)
    }

    fn read(&mut self, n: u32) -> io::Result<u32> {
        self.fill();
        self.take(n)
    }

    #[inline(always)]
    fn symbol(&mut self, table: &[u16; SLOTS]) -> io::Result<usize> {
        self.fill();
        let entry = table[(self.window as usize) & (SLOTS - 1)];
        // A missing table's slots claim 511 bits, so one test covers both.
        let len = u32::from(entry >> 7);
        if len > self.valid {
            return Err(invalid(if entry == MISSING {
                "missing entropy table"
            } else {
                "short entropy-coded residual"
            }));
        }
        self.window >>= len;
        self.valid -= len;
        Ok(usize::from(entry & 127))
    }

    /// At most seven zero padding bits may remain.
    pub(crate) fn exhausted(&self) -> bool {
        self.data.is_empty() && self.valid < 8 && self.window == 0
    }
}

/// Decoder tables held for the current group.
#[derive(Default)]
pub(crate) struct Decoding {
    slots: Vec<[u16; SLOTS]>,
    defined: u64,
    /// Pixel tables are also selected by neighbourhood activity.
    activity: bool,
}

impl Decoding {
    pub(crate) fn capacity(&self) -> usize {
        self.slots.capacity() * SLOTS * 2
    }

    /// Forget every table, at the start of a group.
    pub(crate) fn reset(&mut self) {
        for (t, table) in self.slots.iter_mut().enumerate() {
            if self.defined >> t & 1 != 0 {
                *table = [MISSING; SLOTS];
            }
        }
        self.defined = 0;
    }

    pub(crate) fn ready(&self) -> bool {
        self.defined != 0
    }

    /// Replace the tables named by a frame-level table payload and verify
    /// that no trailing non-zero bits or bytes remain.
    pub(crate) fn read_frame_tables(&mut self, bytes: &[u8], widths: [u8; 4]) -> io::Result<()> {
        let mut bits = Bits::new(bytes);
        self.read(&mut bits, widths)?;
        if !bits.exhausted() {
            return Err(invalid("trailing entropy table data"));
        }
        Ok(())
    }

    /// Replace the tables named by the set's mask. Others are kept.
    pub(crate) fn read(&mut self, bits: &mut Bits, widths: [u8; 4]) -> io::Result<()> {
        let low = u64::from(bits.read(32)?);
        let present = low | u64::from(bits.read(TABLES as u32 - 32)?) << 32;
        if present == 0 {
            return Err(invalid("empty entropy table set"));
        }
        self.activity = bits.read(1)? == 1;
        if self.slots.capacity() == 0 {
            self.slots
                .try_reserve_exact(TABLES)
                .map_err(io::Error::other)?;
            self.slots.resize(TABLES, [MISSING; SLOTS]);
        }
        for t in 0..TABLES {
            if present >> t & 1 == 0 {
                continue;
            }
            // Marked first, so a group restart clears a partly written table.
            self.defined |= 1 << t;
            let table = &mut self.slots[t];
            let count = bits.read(7)? as usize + 1;
            if count > symbol_limit(t, widths) {
                return Err(invalid("entropy table exceeds its alphabet"));
            }
            if bits.read(1)? == 1 {
                // The last symbol is the table's only one and takes no bits.
                *table = [decode_entry(t, count - 1, 0); SLOTS];
                continue;
            }
            // A presence bit per symbol, then the length of present ones. The
            // last symbol is present by definition.
            let mut lengths = [0u32; PIXEL_SYMBOLS];
            for (s, l) in lengths[..count].iter_mut().enumerate() {
                if s + 1 == count || bits.read(1)? == 1 {
                    *l = bits.read(4)?;
                    if *l == 0 {
                        return Err(invalid("invalid code length"));
                    }
                }
            }
            let mut kraft = 0;
            for &l in &lengths[..count] {
                kraft += match l {
                    0 => 0,
                    1..=LONGEST => 1 << (LONGEST - l),
                    _ => return Err(invalid("invalid code length")),
                };
            }
            if kraft != SLOTS {
                return Err(invalid("incomplete or oversubscribed prefix code"));
            }
            canonical(&lengths[..count], |s, code, len| {
                let entry = decode_entry(t, s, len);
                for slot in (reverse(code, len) as usize..SLOTS).step_by(1 << len) {
                    table[slot] = entry;
                }
            });
        }
        Ok(())
    }
}

/// Folded samples of one residual span in raster order.
pub(crate) struct Stream<'a> {
    bits: Bits<'a>,
    tables: &'a [[u16; SLOTS]],
    zero: [bool; 4],
    rgb: bool,
    activity: bool,
    /// Joint-symbol bits that must be clear for channels marked zero.
    forbidden: usize,
    previous: [u16; 4],
}

impl<'a> Stream<'a> {
    pub(crate) fn new(bits: Bits<'a>, tables: &'a Decoding, zero: [bool; 4]) -> Self {
        Self {
            bits,
            tables: &tables.slots[..TABLES],
            zero,
            rgb: !(zero[0] && zero[1] && zero[2]),
            activity: tables.activity,
            forbidden: (0..3).filter(|&c| zero[c]).map(|c| 3 << (2 * c)).sum(),
            previous: [0; 4],
        }
    }

    /// A channel token and its raw low bits, consumed together.
    #[inline(always)]
    fn channel(&mut self, t: usize) -> io::Result<u16> {
        let bits = &mut self.bits;
        bits.fill();
        let entry = self.tables[t][(bits.window as usize) & (SLOTS - 1)];
        let total = u32::from(entry >> 8);
        if total > bits.valid {
            return Err(invalid(if entry == MISSING {
                "missing entropy table"
            } else {
                "short entropy-coded residual"
            }));
        }
        let prefix = u32::from(entry >> 4 & 15);
        let suffix = total - prefix;
        let low = (bits.window >> prefix) as u16 & ((1 << suffix) - 1);
        bits.window >>= total;
        bits.valid -= total;
        Ok(((entry & 15) << suffix) | low)
    }

    #[inline(always)]
    pub(crate) fn pixel(&mut self, activity: u8) -> io::Result<[u16; 4]> {
        let mut z = [0u16; 4];
        let left = self.previous;
        if self.rgb {
            let s = self
                .bits
                .symbol(&self.tables[pixel_table(left, activity)])?;
            if s < ESCAPE {
                if s & self.forbidden != 0 {
                    return Err(invalid("residual in an all-zero channel"));
                }
                let s = s as u16;
                z[0] = s % JOINT;
                z[1] = s / JOINT % JOINT;
                z[2] = s / (JOINT * JOINT);
            } else {
                for c in ORDER {
                    if !self.zero[c] {
                        let green = if c == 1 { 0 } else { z[1] };
                        z[c] = self.channel(channel_table(c, left[c], green))?;
                    }
                }
            }
        }
        if !self.zero[3] {
            z[3] = self.channel(channel_table(3, left[3], z[1]))?;
        }
        self.previous = z;
        Ok(z)
    }

    pub(crate) fn finished(&self) -> bool {
        self.bits.exhausted()
    }

    /// Whether pixel tables depend on the neighbourhood activity level.
    pub(crate) fn uses_activity(&self) -> bool {
        self.activity
    }
}

#[cfg(feature = "encode")]
pub(crate) use encoder::{Stats, Tables};

#[cfg(feature = "encode")]
mod encoder {
    use super::*;

    const SOLE: u32 = 15;

    struct Writer<'a> {
        out: &'a mut Vec<u8>,
        acc: u64,
        n: u32,
    }
    impl Writer<'_> {
        fn put(&mut self, v: u32, len: u32) {
            self.acc |= u64::from(v) << self.n;
            self.n += len;
            while self.n >= 8 {
                self.out.push(self.acc as u8);
                self.acc >>= 8;
                self.n -= 8;
            }
        }
        fn finish(self) {
            if self.n > 0 {
                self.out.push(self.acc as u8);
            }
        }
    }

    fn zero_channels(z: &[[u16; 4]]) -> [bool; 4] {
        std::array::from_fn(|c| z.iter().all(|p| p[c] == 0))
    }

    /// Visit every symbol of a span with its table, in decoding order.
    /// Channel symbols carry their raw bits.
    /// A joint symbol the tables lack is sent as an escape instead.
    fn walk(
        z: &[[u16; 4]],
        zero: [bool; 4],
        activity: Option<&[u8]>,
        joint: impl Fn(usize, usize) -> bool,
        mut visit: impl FnMut(usize, usize, u32, u32) -> bool,
    ) -> bool {
        let rgb = !(zero[0] && zero[1] && zero[2]);
        let mut left = [0u16; 4];
        for (i, px) in z.iter().enumerate() {
            let level = activity.map_or(0, |a| a[i]);
            if rgb {
                let t = pixel_table(left, level);
                let s = usize::from(px[0] + JOINT * px[1] + JOINT * JOINT * px[2]);
                if px[..3].iter().all(|&v| v < JOINT) && joint(t, s) {
                    if !visit(t, s, 0, 0) {
                        return false;
                    }
                } else {
                    if !visit(t, ESCAPE, 0, 0) {
                        return false;
                    }
                    for c in ORDER {
                        if !zero[c] {
                            let green = if c == 1 { 0 } else { px[1] };
                            let (tok, raw_len, raw) = token(px[c]);
                            if !visit(channel_table(c, left[c], green), tok, raw_len, raw) {
                                return false;
                            }
                        }
                    }
                }
            }
            if !zero[3] {
                let (tok, raw_len, raw) = token(px[3]);
                if !visit(channel_table(3, left[3], px[1]), tok, raw_len, raw) {
                    return false;
                }
            }
            left = *px;
        }
        true
    }

    /// Symbol histograms per table, gathered from candidate residuals.
    /// Counts with pixel tables selected by activity, and without.
    pub(crate) struct Stats {
        counts: [Vec<[u32; PIXEL_SYMBOLS]>; 2],
        any: bool,
    }

    impl Default for Stats {
        fn default() -> Self {
            Self {
                counts: std::array::from_fn(|_| vec![[0; PIXEL_SYMBOLS]; TABLES]),
                any: false,
            }
        }
    }

    impl Stats {
        pub(crate) fn clear(&mut self) {
            if self.any {
                for counts in &mut self.counts {
                    counts.iter_mut().for_each(|c| *c = [0; PIXEL_SYMBOLS]);
                }
                self.any = false;
            }
        }

        pub(crate) fn add(&mut self, z: &[[u16; 4]], activity: &[u8]) {
            let [plain, contextual] = &mut self.counts;
            walk(
                z,
                zero_channels(z),
                Some(activity),
                |_, _| true,
                |t, s, _, _| {
                    let plain_table = if t < PIXEL_TABLES {
                        t - t % ACTIVITY_LEVELS
                    } else {
                        t
                    };
                    plain[plain_table][s] += 1;
                    contextual[t][s] += 1;
                    true
                },
            );
            self.any = true;
        }

        pub(crate) fn is_empty(&self) -> bool {
            !self.any
        }

        /// Add `weight` times another set of counts.
        pub(crate) fn merge(&mut self, other: &Self, weight: u32) {
            for (mine, theirs) in self.counts.iter_mut().zip(&other.counts) {
                for (a, b) in mine.iter_mut().zip(theirs) {
                    for (x, y) in a.iter_mut().zip(b) {
                        *x += weight * y;
                    }
                }
            }
            self.any |= other.any;
        }

        /// Halve every count, so older pictures weigh less.
        pub(crate) fn decay(&mut self) {
            for counts in &mut self.counts {
                for row in counts.iter_mut() {
                    row.iter_mut().for_each(|c| *c /= 2);
                }
            }
        }
    }

    /// Bits that describe one table with these lengths.
    fn description(lengths: &[u32]) -> u64 {
        if lengths.last() == Some(&SOLE) {
            return 8;
        }
        let present = lengths.iter().filter(|&&l| l != 0).count() as u64;
        8 + (lengths.len() as u64 - 1) + 4 * present
    }

    /// Optimal code lengths no longer than `LONGEST`, by merging packages of
    /// the two lightest items level by level.
    fn lengths(counts: &[u32]) -> Vec<u32> {
        let mut leaves: Vec<_> = counts
            .iter()
            .enumerate()
            .filter(|&(_, &c)| c > 0)
            .map(|(s, &c)| (u64::from(c), Some(s)))
            .collect();
        let used = leaves.len();
        let mut out = vec![0; counts.len()];
        if used == 1 {
            out[counts.iter().position(|&c| c > 0).unwrap()] = SOLE;
            return out;
        }
        leaves.sort_by_key(|l| l.0);
        let mut levels = vec![leaves.clone()];
        for _ in 1..LONGEST {
            let pairs = levels.last().unwrap().as_chunks::<2>().0;
            let mut merged = Vec::with_capacity(used + pairs.len());
            let mut remaining = leaves.iter().copied().peekable();
            for [a, b] in pairs {
                let weight = a.0 + b.0;
                // Both lists are sorted. Leaves win ties.
                while let Some(leaf) = remaining.next_if(|leaf| leaf.0 <= weight) {
                    merged.push(leaf);
                }
                merged.push((weight, None));
            }
            merged.extend(remaining);
            levels.push(merged);
        }
        // Selected packages always form a prefix of the preceding level's
        // pairs. Count their children without copying symbol lists per package.
        let mut selected = 2 * used - 2;
        for level in levels.iter().rev() {
            let mut children = 0;
            for &(_, symbol) in &level[..selected] {
                if let Some(s) = symbol {
                    out[s] += 1;
                } else {
                    children += 2;
                }
            }
            selected = children;
        }
        out
    }

    /// Code lengths and reversed canonical codes usable in a packet.
    #[derive(Clone)]
    pub(crate) struct Tables {
        lengths: Vec<[u32; PIXEL_SYMBOLS]>,
        count: [usize; TABLES],
        codes: Vec<[u16; PIXEL_SYMBOLS]>,
        present: u64,
        /// Tables this packet must describe; the rest are already held.
        send: u64,
        activity: bool,
    }

    impl Tables {
        /// Bits to code `counts` with table `t`, if it covers them.
        fn cost(&self, t: usize, counts: &[u32]) -> Option<u64> {
            let mut bits = 0;
            let escape = |len: u32| (t < PIXEL_TABLES && len == 0).then_some(ESCAPE);
            for (sym, &c) in counts.iter().enumerate().filter(|&(_, &c)| c > 0) {
                let len = if sym < self.count[t] {
                    self.lengths[t][sym]
                } else {
                    0
                };
                // Estimated: an escape and three short channel codes.
                let len = match escape(len).map(|e| self.lengths[t][e]) {
                    Some(0) | None => len,
                    Some(SOLE) => 12,
                    Some(e) => e + 12,
                };
                bits += u64::from(c)
                    * match len {
                        0 => return None,
                        SOLE => 0,
                        l => u64::from(l),
                    };
            }
            Some(bits)
        }

        /// For each activity setting, start from the held tables (pixel tables
        /// only if the setting is unchanged) and replace each table whose new
        /// code, with its description, costs less on these statistics. The
        /// cheaper setting wins. `None` when nothing would be replaced.
        /// New codes come from `shape`, the counts of the group so far
        /// including this frame; costs are judged on this frame's `stats`.
        /// Every pixel table includes the escape and every channel table its
        /// whole alphabet for `widths`, so held codes can code any pixel.
        pub(crate) fn build(
            stats: &Stats,
            shape: &Stats,
            held: Option<&Self>,
            widths: [u8; 4],
        ) -> Option<Self> {
            let (a, cost_a) = Self::variant(stats, shape, held, false, widths);
            let (b, cost_b) = Self::variant(stats, shape, held, true, widths);
            let tables = if cost_b < cost_a { b } else { a };
            (tables.send != 0).then_some(tables)
        }

        fn variant(
            stats: &Stats,
            shape: &Stats,
            held: Option<&Self>,
            activity: bool,
            widths: [u8; 4],
        ) -> (Self, u64) {
            let mut tables = held.cloned().unwrap_or_else(|| Self {
                lengths: vec![[0; PIXEL_SYMBOLS]; TABLES],
                count: [0; TABLES],
                codes: vec![[0; PIXEL_SYMBOLS]; TABLES],
                present: 0,
                send: 0,
                activity,
            });
            if tables.activity != activity {
                tables.present &= !((1 << PIXEL_TABLES) - 1);
                tables.activity = activity;
            }
            tables.send = 0;
            let mut total = 0;
            let variant = usize::from(activity);
            for (t, counts) in stats.counts[variant].iter().enumerate() {
                if counts.iter().all(|&c| c == 0) {
                    continue;
                }
                // The group total covers every symbol of this frame. Coverage
                // symbols take the longest codes.
                let mut shaped = shape.counts[variant][t];
                let alphabet = symbol_limit(t, widths);
                if t < PIXEL_TABLES {
                    shaped[ESCAPE] = shaped[ESCAPE].max(1);
                } else {
                    shaped[..alphabet].iter_mut().for_each(|c| *c = (*c).max(1));
                }
                let last = shaped.iter().rposition(|&c| c > 0).unwrap_or(0);
                let counts = &counts[..=last];
                let lengths = lengths(&shaped[..=last]);
                let fresh: u64 = counts
                    .iter()
                    .zip(&lengths)
                    .map(|(&c, &l)| u64::from(c) * u64::from(if l == SOLE { 0 } else { l }))
                    .sum::<u64>()
                    + description(&lengths);
                let present = tables.present >> t & 1 != 0;
                if present
                    && let Some(old) = tables.cost(t, counts)
                    && old <= fresh
                {
                    total += old;
                    continue;
                }
                total += fresh;
                tables.lengths[t] = [0; PIXEL_SYMBOLS];
                tables.lengths[t][..=last].copy_from_slice(&lengths);
                tables.count[t] = last + 1;
                let codes = &mut tables.codes[t];
                canonical(&lengths, |s, code, len| {
                    codes[s] = reverse(code, len) as u16
                });
                tables.present |= 1 << t;
                tables.send |= 1 << t;
            }
            (tables, total)
        }

        fn write(&self, w: &mut Writer) {
            w.put(self.send as u32, 32);
            w.put((self.send >> 32) as u32, TABLES as u32 - 32);
            w.put(u32::from(self.activity), 1);
            for t in (0..TABLES).filter(|t| self.send >> t & 1 != 0) {
                let count = self.count[t];
                w.put(count as u32 - 1, 7);
                let lengths = &self.lengths[t][..count];
                if lengths[count - 1] == SOLE {
                    w.put(1, 1);
                    continue;
                }
                w.put(0, 1);
                for (s, &l) in lengths.iter().enumerate() {
                    if s + 1 < count {
                        w.put(u32::from(l != 0), 1);
                    }
                    if l != 0 {
                        w.put(l, 4);
                    }
                }
            }
        }

        /// Serialize the table description (`self.send`) as a standalone payload
        /// for frame-level multi-tile headers.
        pub(crate) fn encode_header(&self) -> Vec<u8> {
            let mut out = Vec::new();
            let mut w = Writer {
                out: &mut out,
                acc: 0,
                n: 0,
            };
            self.write(&mut w);
            w.finish();
            out
        }

        /// Append a residual body, or return false when a symbol has no
        /// code or the body would not fit a block.
        pub(crate) fn encode(
            &self,
            flags: u8,
            z: &[[u16; 4]],
            activity: &[u8],
            with_tables: bool,
            out: &mut Vec<u8>,
        ) -> bool {
            let zero = zero_channels(z);
            let start = out.len();
            let zero_bits = (0..4).fold(0u8, |m, c| m | u8::from(zero[c]) << (4 + c));
            out.push(flags | zero_bits | if with_tables { HAS_TABLES } else { 0 });
            let mut w = Writer { out, acc: 0, n: 0 };
            if with_tables {
                self.write(&mut w);
            }
            let levels = self.activity.then_some(activity);
            let joint = |t: usize, s: usize| s < self.count[t] && self.lengths[t][s] != 0;
            let complete = walk(z, zero, levels, joint, |t, s, raw_len, raw| {
                if s >= self.count[t] {
                    return false;
                }
                match self.lengths[t][s] {
                    0 => return false,
                    SOLE => (),
                    len => w.put(u32::from(self.codes[t][s]), len),
                }
                w.put(raw, raw_len);
                true
            });
            w.finish();
            if !complete || out.len() - start > crate::format::BLOCK_BYTES {
                out.truncate(start);
                return false;
            }
            true
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn lengths_are_limited_complete_and_optimal_when_unconstrained() {
            // Fibonacci weights would need 20-bit codes without a limit.
            let mut fib = vec![1u32, 1];
            while fib.len() < 21 {
                fib.push(fib[fib.len() - 1] + fib[fib.len() - 2]);
            }
            let l = lengths(&fib);
            assert!(l.iter().all(|&v| (1..=LONGEST).contains(&v)));
            assert_eq!(
                l.iter().map(|&v| 1 << (LONGEST - v)).sum::<u32>(),
                1 << LONGEST
            );
            // Weights 1, 1, 2, 4: plain Huffman lengths 3, 3, 2, 1.
            assert_eq!(lengths(&[1, 1, 2, 4]), [3, 3, 2, 1]);
            assert_eq!(lengths(&[0, 9, 0]), [0, SOLE, 0]);
            assert_eq!(lengths(&[5, 0, 5]), [1, 0, 1]);
        }
    }
}
