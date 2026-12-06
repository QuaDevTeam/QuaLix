use crate::invalid;
#[cfg(feature = "encode")]
use std::io::Write;
use std::io::{self, Read};

/// First three header bytes. The fourth is the bitstream version.
pub const SIGNATURE: [u8; 3] = *b"QLX";
/// The bitstream version this library reads and writes.
pub const FORMAT_VERSION: u8 = 8;
/// Header value for pictures with individually selected rate-control representations.
pub const ADAPTIVE_QUANTIZATION: u8 = 255;
pub const MAX_FRAMES: u32 = 1 << 24;
pub const DEFAULT_BUDGET: usize = 160 * 1024 * 1024;
pub(crate) const HEADER_BYTES: u64 = 32;
pub(crate) const BLOCK_PIXELS: usize = 4096;
pub(crate) const BLOCK_BYTES: usize = BLOCK_PIXELS * 4;
pub(crate) const SKIP: u8 = 0;
pub(crate) const FILL: u8 = 1;
pub(crate) const RAW: u8 = 2;
pub(crate) const PACKED: u8 = 3;
pub(crate) const DIFFERENCES: u8 = 4;
pub(crate) const LANES: u8 = 5;
pub(crate) const LEFT_LANES: u8 = 6;
pub(crate) const TIME_LANES: u8 = 7;
pub(crate) const RESIDUAL: u8 = 8;
pub(crate) const KEY_SHARED: u32 = 1 << 31;

/// Choose horizontal tile count from picture dimensions.
/// Small frames (< ~720p) keep 1 tile for zero overhead; HD/FHD/4K split into
/// independent horizontal bands so encode and decode scale across CPU cores.
#[cfg(feature = "encode")]
pub(crate) fn choose_tile_count(w: usize, h: usize, max_tiles: usize) -> usize {
    let px = w.saturating_mul(h);
    let want = if px < 500_000 || h < 512 {
        1
    } else if px < 1_500_000 {
        4
    } else if px < 4_500_000 {
        8
    } else {
        12
    };
    want.min(max_tiles).clamp(1, 16)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Color {
    /// R, G, B, A bytes. Full range sRGB, straight alpha.
    Srgb8 = 1,
    /// Little-endian R10:G10:B10:A2 from low to high bits. BT.2020, PQ.
    Pq10 = 2,
    /// Same sample layout and primaries as Pq10 with HLG transfer.
    Hlg10 = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipInfo {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub frames: u32,
    pub key_interval: u32,
    pub color: Color,
    pub drop_bits: u8,
}

impl ClipInfo {
    pub fn frame_bytes(self) -> io::Result<usize> {
        let count = u64::from(self.width) * u64::from(self.height);
        if self.width == 0
            || self.height == 0
            || self.width > 16384
            || self.height > 16384
            || count > 64 * 1024 * 1024
        {
            return Err(invalid("dimensions outside QLX limits"));
        }
        Ok(count as usize * 4)
    }

    pub fn validate(self) -> io::Result<()> {
        self.frame_bytes()?;
        if self.fps_num == 0
            || self.fps_den == 0
            || self.frames == 0
            || self.frames > MAX_FRAMES
            || !(1..=240).contains(&self.key_interval)
            || (self.drop_bits > 4 && self.drop_bits != ADAPTIVE_QUANTIZATION)
        {
            return Err(invalid(
                "invalid frame rate, frame count, key interval or quantization",
            ));
        }
        Ok(())
    }

    pub(crate) fn groups(self) -> usize {
        self.frames.div_ceil(self.key_interval) as usize
    }

    /// Validate the 32-byte header without allocating a decoding surface.
    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        let mut prefix = [0; 8];
        r.read_exact(&mut prefix)?;
        if prefix[..3] != SIGNATURE
            || u16::from_le_bytes([prefix[4], prefix[5]]) != HEADER_BYTES as u16
        {
            return Err(invalid("unsupported QuaLix signature or header"));
        }
        if prefix[3] != FORMAT_VERSION {
            return Err(invalid("unsupported QuaLix bitstream version"));
        }
        let color = match prefix[6] {
            1 => Color::Srgb8,
            2 => Color::Pq10,
            3 => Color::Hlg10,
            _ => return Err(invalid("unknown color profile")),
        };
        let info = Self {
            color,
            drop_bits: prefix[7],
            width: read_u32(r)?,
            height: read_u32(r)?,
            fps_num: read_u32(r)?,
            fps_den: read_u32(r)?,
            frames: read_u32(r)?,
            key_interval: read_u32(r)?,
        };
        info.validate()?;
        Ok(info)
    }

    #[cfg(feature = "encode")]
    pub(crate) fn write(self, w: &mut impl Write) -> io::Result<()> {
        self.validate()?;
        w.write_all(&SIGNATURE)?;
        w.write_all(&[FORMAT_VERSION])?;
        w.write_all(&(HEADER_BYTES as u16).to_le_bytes())?;
        w.write_all(&[self.color as u8, self.drop_bits])?;
        for n in [
            self.width,
            self.height,
            self.fps_num,
            self.fps_den,
            self.frames,
            self.key_interval,
        ] {
            w.write_all(&n.to_le_bytes())?;
        }
        Ok(())
    }
}

pub(crate) fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    r.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// Move only the overlapping rectangle. Uncovered pixels retain their previous
/// values until changed by a command. Row order preserves overlapping copies.
pub(crate) fn translate(pixels: &mut [u8], info: ClipInfo, dx: i32, dy: i32) -> io::Result<()> {
    let (w, h) = (info.width as usize, info.height as usize);
    let (ax, ay) = (dx.unsigned_abs() as usize, dy.unsigned_abs() as usize);
    if ax >= w || ay >= h {
        return Err(invalid("pan exceeds picture"));
    }
    if dx == 0 && dy == 0 {
        return Ok(());
    }
    let (x0, x1) = if dx >= 0 { (0, ax) } else { (ax, 0) };
    let (y0, y1) = if dy >= 0 { (0, ay) } else { (ay, 0) };
    if dx == 0 {
        let size = (h - ay) * w * 4;
        pixels.copy_within(y0 * w * 4..y0 * w * 4 + size, y1 * w * 4);
        return Ok(());
    }
    for row in 0..h - ay {
        let row = if dy > 0 { h - ay - 1 - row } else { row };
        let src = ((row + y0) * w + x0) * 4;
        let dst = ((row + y1) * w + x1) * 4;
        pixels.copy_within(src..src + (w - ax) * 4, dst);
    }
    Ok(())
}
