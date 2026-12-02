//! Full-reference, offline selection. No color transforms run in the player.
use crate::{
    Result,
    encoding::{Profile, encode_stream},
};
use qualix::{ClipInfo, Color, Decoder};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

mod display;
mod guard;
use display::{RAMP_EDGES, RAMP_PLATEAU};
use guard::{
    DARK_BIAS, DARK_MEAN, FLICKER_TILE, Guard, STEADY_CODES, Scores, TEMPORAL_RMS, color_limits,
    flicker_limit,
};
#[cfg(test)]
mod tests;

// The unpublished output holds the incumbent followed by one trial. Copying a
// winner forward is disjoint because it is strictly smaller than the incumbent.
// This keeps only one temporary file and encodes each eligible level once.
fn stage(
    input: &mut BufReader<File>,
    out: &mut BufWriter<File>,
    info: ClipInfo,
    profile: Profile,
    incumbent: Option<u64>,
) -> Result<u64> {
    let start = incumbent.unwrap_or(0);
    out.seek(SeekFrom::Start(start))?;
    input.rewind()?;
    encode_stream(input, &mut *out, info, profile)?;
    out.flush()?;
    let file = out.get_mut();
    let length = file.stream_position()? - start;
    if let Some(best) = incumbent {
        if length < best {
            let mut buffer = [0; 65536];
            let mut copied = 0;
            while copied < length {
                let n = (length - copied).min(buffer.len() as u64) as usize;
                file.seek(SeekFrom::Start(start + copied))?;
                file.read_exact(&mut buffer[..n])?;
                file.seek(SeekFrom::Start(copied))?;
                file.write_all(&buffer[..n])?;
                copied += n as u64;
            }
        }
        file.set_len(length.min(best))?;
    }
    Ok(length)
}

fn screen(
    input: &mut BufReader<File>,
    info: ClipInfo,
    pixels: &mut [u8],
) -> Result<(Scores, Option<&'static str>)> {
    if info.drop_bits == 0 {
        return Ok((Scores::default(), None));
    }
    input.rewind()?;
    let mut guard = Guard::new(info.color, info.width as usize, pixels.len() / 4);
    for _ in 0..info.frames {
        input.read_exact(pixels)?;
        guard.frame(pixels, &info.quantize_frame(pixels)?)?;
        if let Some(reason) = guard.failure() {
            return Ok((guard.scores, Some(reason)));
        }
    }
    Ok((guard.scores, None))
}

pub(super) fn master(
    input: &mut BufReader<File>,
    out: &mut BufWriter<File>,
    mut info: ClipInfo,
    profile: Profile,
) -> Result<String> {
    let size = info.frame_bytes()?;
    let mut pixels = vec![0; size];
    let mut best = (0, u64::MAX);
    let mut rows = Vec::new();
    for q in 0..=4 {
        info.drop_bits = q;
        let (s, failure) = screen(input, info, &mut pixels)?;
        let bytes = if failure.is_none() {
            let count = stage(input, out, info, profile, (q != 0).then_some(best.1))?;
            if count < best.1 {
                best = (q, count);
            }
            count.to_string()
        } else {
            "null".into()
        };
        let status = failure.unwrap_or("pass");
        rows.push(format!(r#"{{"q":{q},"bytes":{bytes},"gate":"{status}","scored_frames":{},"peak_color":{:.8},"frame_color_rms":{:.8},"temporal_lightness_rms":{:.8},"temporal_lightness_rms_mc":{:.8},"local_flicker_tile_rms":{:.8},"dark_frame_bias":{:.8}}}"#, s.frames, s.peak, s.rms, s.temporal, s.temporal_mc, s.flicker, s.dark));
    }
    info.drop_bits = best.0;
    if out.get_ref().metadata()?.len() != best.1 {
        return Err("stored candidate length differs from selection".into());
    }
    let mut file = out.get_ref().try_clone()?;
    file.rewind()?;
    let mut decoder = Decoder::open(BufReader::new(file), usize::MAX)?;
    let mut guard = (best.0 != 0).then(|| Guard::new(info.color, info.width as usize, size / 4));
    input.rewind()?;
    for i in 0..info.frames {
        input.read_exact(&mut pixels)?;
        let decoded = decoder.decode(i)?.pixels;
        if *info.quantize_frame(&pixels)? != *decoded {
            return Err("candidate failed decoded pixel verification".into());
        }
        if let Some(guard) = &mut guard {
            guard.frame(&pixels, decoded)?;
            if guard.failure().is_some() {
                return Err("decoded candidate failed quality verification".into());
            }
        }
    }
    if input.read(&mut [0])? != 0 {
        return Err("input size changed during mastering".into());
    }
    let metric = if info.color == Color::Srgb8 {
        "CIE76_D65"
    } else {
        "BT.2124_delta_E_ITP"
    };
    let (peak, rms) = color_limits(info.color);
    let color = match info.color {
        Color::Srgb8 => "srgb8",
        Color::Pq10 => "pq10",
        Color::Hlg10 => "hlg10",
    };
    let display = r#"{"black_nits":0,"sdr_white_nits":100,"hdr_matte_white_nits":203,"hlg_peak_nits":1000,"hlg_system_gamma":1.2}"#;
    let flicker = flicker_limit(info.color);
    let limits = format!(
        r#"{{"peak_color":{peak},"frame_color_rms":{rms},"temporal_lightness_rms":{TEMPORAL_RMS},"local_flicker_tile_rms":{flicker},"local_flicker_tile_pixels":{FLICKER_TILE},"local_flicker_steady_codes":{STEADY_CODES},"dark_frame_bias":{DARK_BIAS},"dark_frame_mean_max":{DARK_MEAN},"smooth_ramp_min_edges":{RAMP_EDGES},"smooth_ramp_max_plateau_pixels":{RAMP_PLATEAU}}}"#
    );
    Ok(format!(
        r#"{{"mode":"perceptual","profile":"{}","color":"{color}","metric":"{metric}","display":{display},"limits":{limits},"verified_frames":{},"selected_q":{},"bytes":{},"candidates":[{}]}}"#,
        profile.name(),
        info.frames,
        best.0,
        best.1,
        rows.join(",")
    ))
}
