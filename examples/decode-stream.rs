use qualix::{ClipInfo, Color, DEFAULT_BUDGET, Decoder};
use std::fs::File;
use std::io::BufReader;

fn main() -> std::io::Result<()> {
    let file = BufReader::with_capacity(64 * 1024, File::open("opening.qlx")?);
    let mut decoder = Decoder::open(file, DEFAULT_BUDGET)?;
    let info: ClipInfo = decoder.info();

    let mut hash: u64 = 14695981039346656037;
    for index in 0..info.frames {
        let frame = decoder.decode(index)?;
        if info.color == Color::Srgb8 {
            for &byte in &frame.pixels[frame.dirty_rows.start as usize * info.width as usize * 4
                ..frame.dirty_rows.end as usize * info.width as usize * 4]
            {
                hash = (hash ^ u64::from(byte)).wrapping_mul(1099511628211);
            }
        }
    }
    println!(
        "{}x{} frames={} key_interval={} dirty_hash={:016x}",
        info.width, info.height, info.frames, info.key_interval, hash
    );
    Ok(())
}
