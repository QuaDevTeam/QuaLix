//! Translate a rectangle of the previous RGB surface, leaving destination alpha intact.
use crate::{ClipInfo, Color, invalid};
use std::io::{self, Read};

#[derive(Clone, Copy, Debug)]
pub(super) struct Scroll {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub dx: i32,
    pub dy: i32,
}

impl Scroll {
    pub(super) fn read(r: &mut impl Read, info: ClipInfo) -> io::Result<Self> {
        let mut bytes = [0; 12];
        r.read_exact(&mut bytes)?;
        let b = bytes.as_chunks::<2>().0;
        let [x, y, w, h] = std::array::from_fn(|i| usize::from(u16::from_le_bytes(b[i])));
        let dx = i32::from(i16::from_le_bytes(b[4]));
        let dy = i32::from(i16::from_le_bytes(b[5]));
        let (width, height) = (info.width as usize, info.height as usize);
        let sx = x as i32 + dx;
        let sy = y as i32 + dy;
        if w == 0
            || h == 0
            || (dx == 0 && dy == 0)
            || x + w > width
            || y + h > height
            || sx < 0
            || sy < 0
            || sx as usize + w > width
            || sy as usize + h > height
        {
            return Err(invalid("scroll rectangle outside picture"));
        }
        Ok(Self { x, y, w, h, dx, dy })
    }

    #[cfg(feature = "encode")]
    pub(super) fn write(self, data: &mut Vec<u8>) {
        for v in [self.x, self.y, self.w, self.h] {
            data.extend_from_slice(&(v as u16).to_le_bytes());
        }
        for d in [self.dx, self.dy] {
            data.extend_from_slice(&(d as i16).to_le_bytes());
        }
    }

    pub(super) fn apply(self, p: &mut [[u8; 4]], info: ClipInfo) {
        let stride = info.width as usize;
        let mask = if info.color == Color::Srgb8 {
            0x00ff_ffff
        } else {
            0x3fff_ffff
        };
        let offset = self.dx as isize + self.dy as isize * stride as isize;
        // Traverse away from overwritten source pixels, including horizontal overlap.
        let copy = |p: &mut [[u8; 4]], i: usize| {
            let src = u32::from_le_bytes(p[i.wrapping_add_signed(offset)]);
            let dst = u32::from_le_bytes(p[i]);
            p[i] = ((src & mask) | (dst & !mask)).to_le_bytes();
        };
        for j in 0..self.h {
            let y = self.y + if self.dy < 0 { self.h - 1 - j } else { j };
            let start = y * stride + self.x;
            if self.dy == 0 && self.dx < 0 {
                for i in (start..start + self.w).rev() {
                    copy(p, i);
                }
            } else {
                for i in start..start + self.w {
                    copy(p, i);
                }
            }
        }
    }
}
