//! Binary arithmetic coding with a byte-normalized interval and 4 KiB read buffering.
//! Contexts are local to one picture. Equal-probability bits bypass probability updates.
use crate::invalid;
use std::io::{self, Read};

pub(super) const CONTEXTS: usize = 512;
const SCALE: u32 = 4096;
const NORMAL: u32 = 1 << 24;

pub(super) const CTX_MV_KEEP: usize = 0; // 3
pub(super) const CTX_MV_ZERO: usize = 3; // 2
pub(super) const CTX_MV_SPLIT: usize = 5; // 2
pub(super) const CTX_MV_DX: usize = 7; // 6
pub(super) const CTX_MV_DY: usize = 13; // 6
pub(super) const CTX_MV8_KEEP: usize = 19; // 2
pub(super) const CTX_MB_SKIP: usize = 21; // 3
pub(super) const CTX_MB_MODE: usize = 24; // 12
pub(super) const CTX_BLK_SKIP: usize = 36; // 3
pub(super) const CTX_BLK_MODE: usize = 39; // 12
pub(super) const CTX_INTRA_MPM: usize = 51; // 6
pub(super) const CTX_IBC_KEEP: usize = 57; // 2
pub(super) const CTX_IBC_DX: usize = 59; // 6
pub(super) const CTX_IBC_DY: usize = 65; // 6
pub(super) const CTX_AQ: usize = 71; // 6
pub(super) const CTX_CFL_ON: usize = 77; // 3
pub(super) const CTX_CFL_ZERO: usize = 80; // 2
pub(super) const CTX_CFL_ALPHA: usize = 82; // 6
pub(super) const CTX_CBF: usize = 88; // 12
pub(super) const CTX_DC: usize = 100; // 18
pub(super) const CTX_LAST_NZ: usize = 118; // 6
pub(super) const CTX_LAST_K: usize = 124; // 48
pub(super) const CTX_SIG: usize = 172; // 192
pub(super) const CTX_GT1: usize = 364; // 32
pub(super) const CTX_GT2: usize = 396; // 16
pub(super) const CTX_REM: usize = 412; // 60
pub(super) const CTX_CHROMA_ACT: usize = 472; // 4 (2 * intra + is_tx16)
pub(super) const CTX_CCC: usize = 476; // 3 (K>2, K==4, c0==ref_c)
pub(super) const CTX_CCC_COLOR: usize = 479; // 18 (3 * 6)
pub(super) const CTX_CCC_MAP: usize = 497; // 4 (K==2: left_i * 2 + top_i)
pub(super) const CTX_CCC_SAME: usize = 501; // 3 (K>2: match left [2], match top [1])
pub(super) const CTX_CCC_REM: usize = 504; // 2 (K>2 remaining index; ends at 506)

/// Precomputed Q8 bit cost `-256 * log2(p / 4096)` for `p in 0..=4096`.
#[cfg(feature = "encode")]
pub(super) const PROB_BITS: [u16; 4097] = {
    const fn approx_bits(p: usize) -> u16 {
        if p <= 1 {
            return 3072; // 12 bits
        }
        if p >= 4096 {
            return 0;
        }
        let mut integer_log2 = 0u32;
        let mut k = 12u32;
        while k > 0 {
            k -= 1;
            if (p >> k) != 0 {
                integer_log2 = k;
                break;
            }
        }
        // Normalize x into [2^24, 2^25)
        let mut x = (p as u64) << (24 - integer_log2);
        let mut frac = 0u64;
        let mut bit = 1u64 << 7;
        while bit > 0 {
            x = (x * x) >> 24;
            if x >= (1u64 << 25) {
                x >>= 1;
                frac |= bit;
            }
            bit >>= 1;
        }
        let log2_q8 = ((integer_log2 as u64) << 8) + frac;
        let neg = (12u64 << 8).saturating_sub(log2_q8);
        if neg == 0 { 1 } else { neg as u16 }
    }
    let mut table = [0u16; 4097];
    let mut i = 0;
    while i <= 4096 {
        table[i] = approx_bits(i);
        i += 1;
    }
    table
};

struct Model {
    range: u32,
    zero: [u16; CONTEXTS],
}

const INIT_ZERO: [u16; CONTEXTS] = {
    let mut z = [2048u16; CONTEXTS];
    // MV keep / zero / split priors
    z[CTX_MV_KEEP] = 3400;
    z[CTX_MV_KEEP + 1] = 3100;
    z[CTX_MV_KEEP + 2] = 2200;
    z[CTX_MV_ZERO] = 2400;
    z[CTX_MV_ZERO + 1] = 1800;
    z[CTX_MV_SPLIT] = 3600;
    z[CTX_MV_SPLIT + 1] = 3200;
    // MB skip & Inter_16 spatial blend priors
    z[CTX_MB_SKIP] = 1800;
    z[CTX_MB_SKIP + 1] = 2600;
    z[CTX_MB_SKIP + 2] = 3300;
    z[CTX_MB_MODE + 5] = 3300;
    // CfL off-by-default prior and AQ 1.00x default prior
    z[CTX_CFL_ON] = 2900;
    z[CTX_CFL_ON + 1] = 2900;
    z[CTX_CFL_ON + 2] = 2900;
    z[CTX_AQ] = 2600;
    // Coefficient significance priors across frequency bands and neighbors
    let band_base = [2100i32, 2450, 2800, 3100, 3350, 3550, 3700, 3820];
    let mut c_idx = 0usize;
    while c_idx < 6 {
        let mut band = 0usize;
        while band < 8 {
            let mut prev_sig = 0usize;
            while prev_sig < 2 {
                let mut has_nb = 0usize;
                while has_nb < 2 {
                    let mut p = band_base[band] - 350 * (prev_sig as i32) - 450 * (has_nb as i32);
                    if p < 1200 {
                        p = 1200;
                    } else if p > 3900 {
                        p = 3900;
                    }
                    z[CTX_SIG + ((c_idx * 8 + band) * 4 + prev_sig + 2 * has_nb)] = p as u16;
                    has_nb += 1;
                }
                prev_sig += 1;
            }
            band += 1;
        }
        c_idx += 1;
    }
    let mut tb = 0usize;
    while tb < 8 {
        let mut pg = 0usize;
        while pg < 2 {
            let mut nb = 0usize;
            while nb < 2 {
                z[CTX_GT1 + (tb * 4 + pg + 2 * nb)] =
                    (3200 - 300 * (pg as i32) - 300 * (nb as i32)) as u16;
                nb += 1;
            }
            pg += 1;
        }
        let mut nb = 0usize;
        while nb < 2 {
            z[CTX_GT2 + (tb * 2 + nb)] = (3450 - 250 * (nb as i32)) as u16;
            nb += 1;
        }
        tb += 1;
    }
    z
};

impl Model {
    #[inline]
    fn new() -> Self {
        Self {
            range: u32::MAX,
            zero: INIT_ZERO,
        }
    }
    #[inline(always)]
    fn cut(&self, ctx: usize) -> u32 {
        (self.range >> 12) * u32::from(self.zero[ctx])
    }
    #[inline(always)]
    fn update_fast(&mut self, ctx: usize, one: bool) {
        let p = i32::from(self.zero[ctx]);
        let target = if one { 15 } else { SCALE as i32 };
        self.zero[ctx] = (p + ((target - p) >> 4)) as u16;
    }
    #[inline(always)]
    fn update_coef(&mut self, ctx: usize, one: bool) {
        let p = i32::from(self.zero[ctx]);
        let target = if one { 16 } else { SCALE as i32 + 15 };
        self.zero[ctx] = (p + ((target - p) >> 5)) as u16;
    }
}

#[cfg(feature = "encode")]
pub(super) struct Writer {
    model: Model,
    low: u64,
    pending: usize,
    lead: u8,
    out: Vec<u8>,
}
#[cfg(feature = "encode")]
impl Writer {
    pub fn new() -> Self {
        Self {
            model: Model::new(),
            low: 0,
            pending: 1,
            lead: 0,
            out: Vec::new(),
        }
    }
    fn shift(&mut self) {
        let word = self.low as u32;
        let carry = (self.low >> 32) as u8;
        if word < 0xff00_0000 || carry != 0 {
            self.out.push(self.lead.wrapping_add(carry));
            self.out
                .resize(self.out.len() + self.pending - 1, 255u8.wrapping_add(carry));
            self.lead = (word >> 24) as u8;
            self.pending = 0;
        }
        self.pending += 1;
        self.low = u64::from(word << 8);
    }
    #[inline(always)]
    fn select(&mut self, split: u32, one: bool) {
        if one {
            self.low += u64::from(split);
            self.model.range -= split;
        } else {
            self.model.range = split;
        }
        if self.model.range < NORMAL {
            self.model.range <<= 8;
            self.shift();
        }
    }
    #[inline(always)]
    pub fn bit(&mut self, ctx: usize, one: bool) {
        let split = self.model.cut(ctx);
        self.model.update_fast(ctx, one);
        self.select(split, one);
    }
    #[inline(always)]
    pub fn bit_coef(&mut self, ctx: usize, one: bool) {
        let split = self.model.cut(ctx);
        self.model.update_coef(ctx, one);
        self.select(split, one);
    }
    #[inline(always)]
    pub fn raw(&mut self, one: bool) {
        self.select(self.model.range >> 1, one);
    }
    pub fn uint(&mut self, ctx: usize, v: u32) {
        let word = v + 1;
        let n = 31 - word.leading_zeros();
        for i in 0..n {
            self.bit(ctx + (i as usize).min(5), true);
        }
        self.bit(ctx + (n as usize).min(5), false);
        for i in (0..n).rev() {
            self.raw(word & (1 << i) != 0);
        }
    }
    pub fn uint_coef(&mut self, ctx: usize, v: u32) {
        let word = v + 1;
        let n = 31 - word.leading_zeros();
        for i in 0..n {
            self.bit_coef(ctx + (i as usize).min(5), true);
        }
        self.bit_coef(ctx + (n as usize).min(5), false);
        for i in (0..n).rev() {
            self.raw(word & (1 << i) != 0);
        }
    }
    pub fn signed(&mut self, ctx: usize, v: i32) {
        self.uint(ctx, v.unsigned_abs());
        if v != 0 {
            self.raw(v < 0);
        }
    }
    #[inline(always)]
    pub fn est_bit(&self, ctx: usize, one: bool) -> u32 {
        let p = usize::from(self.model.zero[ctx]);
        u32::from(PROB_BITS[if one { 4096 - p } else { p }])
    }
    pub fn est_uint(&self, ctx: usize, v: u32) -> u32 {
        let word = v + 1;
        let n = 31 - word.leading_zeros();
        let mut cost = (n << 8) + self.est_bit(ctx + (n as usize).min(5), false);
        for i in 0..n {
            cost += self.est_bit(ctx + (i as usize).min(5), true);
        }
        cost
    }
    pub fn est_signed(&self, ctx: usize, v: i32) -> u32 {
        self.est_uint(ctx, v.unsigned_abs()) + if v != 0 { 256 } else { 0 }
    }
    pub fn len(&self) -> usize {
        self.out.len() + self.pending - 1
    }
    pub fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift();
        }
        self.out
    }
}

pub(super) struct Reader<'a, R> {
    model: Model,
    code: u32,
    buf: [u8; 1024],
    pos: usize,
    end: usize,
    eof: bool,
    r: &'a mut R,
}
impl<'a, R: Read> Reader<'a, R> {
    pub fn new(r: &'a mut R) -> io::Result<Self> {
        let mut b = [0; 5];
        r.read_exact(&mut b)?;
        if b[0] != 0 {
            return Err(invalid("invalid arithmetic prefix"));
        }
        let code = u32::from_be_bytes(b[1..].try_into().unwrap());
        if code == u32::MAX {
            return Err(invalid("arithmetic value outside interval"));
        }
        Ok(Self {
            model: Model::new(),
            code,
            buf: [0; 1024],
            pos: 0,
            end: 0,
            eof: false,
            r,
        })
    }
    #[cold]
    fn refill(&mut self) -> u8 {
        match self.r.read(&mut self.buf) {
            Ok(n) if n > 0 => {
                self.pos = 1;
                self.end = n;
                self.buf[0]
            }
            _ => {
                self.eof = true;
                self.pos = 1;
                self.end = 1;
                self.buf[0] = 0;
                0
            }
        }
    }
    #[inline(always)]
    fn select(&mut self, split: u32) -> bool {
        let one = self.code >= split;
        let mask = (one as u32).wrapping_neg();
        self.code -= split & mask;
        self.model.range = (split & !mask) | (self.model.range.wrapping_sub(split) & mask);
        if self.model.range < NORMAL {
            self.model.range <<= 8;
            let b = if self.pos < self.end {
                let b = self.buf[self.pos];
                self.pos += 1;
                b
            } else {
                self.refill()
            };
            self.code = (self.code << 8) | u32::from(b);
        }
        one
    }
    #[inline(always)]
    pub fn bit(&mut self, ctx: usize) -> bool {
        let one = self.select(self.model.cut(ctx));
        self.model.update_fast(ctx, one);
        one
    }
    #[inline(always)]
    pub fn bit_coef(&mut self, ctx: usize) -> bool {
        let one = self.select(self.model.cut(ctx));
        self.model.update_coef(ctx, one);
        one
    }
    #[inline(always)]
    pub fn raw(&mut self) -> bool {
        self.select(self.model.range >> 1)
    }
    pub fn uint(&mut self, ctx: usize, max: u32) -> io::Result<u32> {
        let mut n = 0;
        while self.bit(ctx + n.min(5)) {
            n += 1;
            if n > 18 || (1u32 << n) - 1 > max {
                return Err(invalid("arithmetic integer outside limits"));
            }
        }
        let mut v = 1;
        for _ in 0..n {
            v = 2 * v + u32::from(self.raw());
        }
        if v - 1 > max {
            return Err(invalid("arithmetic integer outside limits"));
        }
        Ok(v - 1)
    }
    pub fn uint_coef(&mut self, ctx: usize, max: u32) -> io::Result<u32> {
        let mut n = 0;
        while self.bit_coef(ctx + n.min(5)) {
            n += 1;
            if n > 18 || (1u32 << n) - 1 > max {
                return Err(invalid("arithmetic integer outside limits"));
            }
        }
        let mut v = 1;
        for _ in 0..n {
            v = 2 * v + u32::from(self.raw());
        }
        if v - 1 > max {
            return Err(invalid("arithmetic integer outside limits"));
        }
        Ok(v - 1)
    }
    pub fn signed(&mut self, ctx: usize, max: u32) -> io::Result<i32> {
        let v = self.uint(ctx, max)? as i32;
        Ok(if v != 0 && self.raw() { -v } else { v })
    }
    pub fn finish(self) -> io::Result<()> {
        if self.eof {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        if self.code == 0 && self.pos == self.end && self.r.read(&mut [0])? == 0 {
            Ok(())
        } else {
            Err(invalid("invalid arithmetic termination"))
        }
    }
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;
    #[test]
    fn carries_skewed_contexts_and_bypass_round_trip() {
        for len in [0, 1, 255, 10000] {
            let mut w = Writer::new();
            for i in 0..len {
                w.bit(0, i % 619 == 0);
                w.uint(16, ((i * 199) % 1307) as u32);
            }
            let bytes = w.finish();
            let mut buf = &bytes[..];
            let mut r = Reader::new(&mut buf).unwrap();
            for i in 0..len {
                assert_eq!(r.bit(0), i % 619 == 0);
                assert_eq!(r.uint(16, 1307).unwrap(), ((i * 199) % 1307) as u32);
            }
            r.finish().unwrap();
            assert!(buf.is_empty());
        }
    }
}
