use super::Result;
use qualix::Color;
use std::fs::File;
use std::io::{BufReader, Read};

pub fn measure(reference: &str, decoded: &str, color: Color) -> Result<()> {
    let mut a = BufReader::new(File::open(reference)?);
    let mut b = BufReader::new(File::open(decoded)?);
    let length = a.get_ref().metadata()?.len();
    if length == 0 || !length.is_multiple_of(4) || b.get_ref().metadata()?.len() != length {
        return Err("raw picture sizes do not match".into());
    }
    let (mut lhs, mut rhs) = ([0u8; 16384], [0u8; 16384]);
    let mut left = length;
    let mut sse = 0u128;
    let mut rgb_peak_error = 0u32;
    let mut alpha_peak_error = 0u32;
    while left > 0 {
        let n = left.min(lhs.len() as u64) as usize;
        a.read_exact(&mut lhs[..n])?;
        b.read_exact(&mut rhs[..n])?;
        for (p, q) in lhs[..n]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rhs[..n].as_chunks::<4>().0.iter())
        {
            let unpack = |v: &[u8]| -> [u32; 4] {
                if color == Color::Srgb8 {
                    [v[0].into(), v[1].into(), v[2].into(), v[3].into()]
                } else {
                    let w = u32::from_le_bytes(v.try_into().unwrap());
                    [w & 1023, (w >> 10) & 1023, (w >> 20) & 1023, w >> 30]
                }
            };
            let (x, y) = (unpack(p), unpack(q));
            for i in 0..3 {
                let e = x[i].abs_diff(y[i]);
                rgb_peak_error = rgb_peak_error.max(e);
                sse += u128::from(e * e);
            }
            alpha_peak_error = alpha_peak_error.max(x[3].abs_diff(y[3]));
        }
        left -= n as u64;
    }
    let peak: f64 = if color == Color::Srgb8 { 255.0 } else { 1023.0 };
    let psnr = if sse == 0 {
        "null".into()
    } else {
        let mse = sse as f64 / (3.0 * (length / 4) as f64);
        format!("{:.4}", 10.0 * (peak * peak / mse).log10())
    };
    println!(
        "{{\"bit_exact\":{},\"rgb_psnr_db\":{},\"rgb_peak_error\":{},\"alpha_peak_error\":{}}}",
        sse == 0 && alpha_peak_error == 0,
        psnr,
        rgb_peak_error,
        alpha_peak_error
    );
    Ok(())
}
