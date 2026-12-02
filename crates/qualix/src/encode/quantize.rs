use crate::{ClipInfo, Color, invalid};
use std::{borrow::Cow, io};

impl ClipInfo {
    /// Preview the exact packed samples a QLX encoder will reconstruct.
    /// Used by offline mastering to screen candidates before compression.
    pub fn quantize_frame(self, pixels: &[u8]) -> io::Result<Cow<'_, [u8]>> {
        if self.drop_bits > 4 || pixels.len() != self.frame_bytes()? {
            return Err(invalid("invalid quantization or input frame length"));
        }
        Ok(quantize(pixels, self.color, self.drop_bits))
    }
}

pub(super) fn quantize(pixels: &[u8], color: Color, bits: u8) -> Cow<'_, [u8]> {
    if bits == 0 {
        return Cow::Borrowed(pixels);
    }
    let step = 1u32 << bits;
    let snap = |v: u32, max: u32| ((v + step / 2) & !(step - 1)).min(max);
    let mut out = pixels.to_vec();
    for p in out.as_chunks_mut::<4>().0.iter_mut() {
        if color == Color::Srgb8 {
            for c in &mut p[..3] {
                *c = snap(u32::from(*c), 255) as u8;
            }
        } else {
            let n = u32::from_le_bytes(*p);
            let q = (n & 0xc0000000)
                | snap(n & 1023, 1023)
                | (snap((n >> 10) & 1023, 1023) << 10)
                | (snap((n >> 20) & 1023, 1023) << 20);
            p.copy_from_slice(&q.to_le_bytes());
        }
    }
    Cow::Owned(out)
}
