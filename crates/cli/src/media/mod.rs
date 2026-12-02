//! Offline file import. The embedded decoder has no multimedia-tool dependency.
mod color;
mod frames;
mod geometry;
mod options;
mod probe;
mod scan;
mod source;
mod timing;
mod tools;

use crate::{Result, encoding::Rate};
use options::Options;
use qualix::{ClipInfo, Color, DEFAULT_BUDGET, Decoder, SIGNATURE};
use source::Source;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

pub(crate) fn encode(input: &str, output: &str, args: &[String]) -> Result<()> {
    let options = Options::parse(args)?;
    if Path::new(output).try_exists()? {
        return Err(format!("destination exists: {output}").into());
    }
    let path = fs::canonicalize(input)?;
    let mut source = BufReader::new(File::open(&path)?);
    let info = if options.raw.is_none() && source.fill_buf()?.starts_with(&SIGNATURE) {
        remaster(source, output, &options)?
    } else {
        import(
            &Source {
                path: &path,
                raw: options.raw.as_ref(),
                tools: tools::Tools::discover()?,
            },
            output,
            &options,
        )?
    };
    eprintln!(
        "QLX {}x{}, {} frames at {}/{} fps",
        info.width, info.height, info.frames, info.fps_num, info.fps_den
    );
    Ok(())
}

fn remaster(source: BufReader<File>, output: &str, opts: &Options<'_>) -> Result<ClipInfo> {
    let mut dec = Decoder::open(source, DEFAULT_BUDGET)?;
    let info = dec.info();
    if opts.stream.is_some_and(|i| i != 0)
        || !matches!(opts.fields, "auto" | "progressive")
        || [
            opts.tags.alpha,
            opts.tags.range,
            opts.tags.transfer,
            opts.tags.primaries,
            opts.tags.matrix,
        ]
        .iter()
        .any(Option::is_some)
    {
        return Err("QLX contains one progressive track with explicit color metadata".into());
    }
    let rate = opts.rate.unwrap_or(Rate(info.fps_num, info.fps_den));
    let step = u128::from(info.fps_num) * u128::from(rate.1);
    let grid = u128::from(info.fps_den) * u128::from(rate.0);
    let count = (u128::from(info.frames) * grid).div_ceil(step);
    let frames = u32::try_from(count)?;
    let output_info = ClipInfo {
        fps_num: rate.0,
        fps_den: rate.1,
        frames,
        key_interval: opts.settings.key_interval,
        drop_bits: opts.settings.drop_bits,
        ..info
    };
    output_info.validate()?;
    opts.settings.sequence(output, output_info, |sink| {
        for i in 0..frames {
            let n = u32::try_from(u128::from(i) * step / grid)?;
            sink(dec.decode(n)?.pixels)?;
        }
        Ok(())
    })?;
    Ok(output_info)
}

fn import(source: &Source<'_>, output: &str, opts: &Options<'_>) -> Result<ClipInfo> {
    let mut stream = probe::select(source, opts.stream)?;
    let scan = scan::scan(source, &mut stream, &opts.tags)?;
    let interlaced = match opts.fields {
        "progressive" => false,
        "tff" | "bff" => true,
        _ => {
            scan.interlaced
                || (!scan.progressive
                    && matches!(stream.field_order.as_str(), "tt" | "bb" | "tb" | "bt"))
        }
    };
    let rate = scan.cadence.rate(interlaced, opts.rate)?;
    let conversion = color::Conversion::new(&stream, &opts.tags)?;
    let mut filters = vec!["setpts=PTS-STARTPTS".to_owned()];
    if interlaced {
        let parity = opts.fields;
        let deint = if parity == "auto" && scan.progressive && scan.interlaced {
            "interlaced"
        } else {
            "all"
        };
        filters.push(format!(
            "bwdif=mode=send_field:parity={parity}:deint={deint}"
        ));
    }
    // Preserve every decoded frame on a native CFR timeline (containers may
    // round NTSC timestamps to milliseconds). Resample a changed grid, VFR or
    // mixed field cadence by holding each picture until its next PTS.
    if scan.cadence.needs_resampling(rate, interlaced)
        || (interlaced && scan.progressive && scan.interlaced)
    {
        filters.push(format!(
            "fps=fps={rate}:start_time=0:round=up:eof_action=pass"
        ));
    }
    if let Some(alpha) = opts.tags.alpha {
        filters.push(format!("setparams=alpha_mode={alpha}"));
    }
    filters.push("format=alpha_modes=straight".to_owned());
    filters.push(conversion.filter);
    let pix = if conversion.color == Color::Srgb8 {
        "rgba"
    } else {
        "rgba64be"
    };
    filters.push(format!("format={pix}:alpha_modes=straight"));
    if let Some(transform) = geometry::orientation(&stream)? {
        filters.push(transform);
    }
    let mut cmd = Command::new(&source.tools.ffmpeg);
    cmd.args([
        "-hide_banner",
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-err_detect",
        "explode",
        "-noautorotate",
    ]);
    if let Some(codec) = stream.alpha_decoder() {
        cmd.args([&format!("-c:{}", stream.index), codec]);
    }
    source.input(&mut cmd).args([
        "-map",
        &format!("0:{}", stream.index),
        "-an",
        "-sn",
        "-dn",
        "-vf",
        &filters.join(","),
        "-fps_mode",
        "passthrough",
        "-c:v",
        "pam",
        "-pix_fmt",
        pix,
        "-f",
        "image2pipe",
        "pipe:1",
    ]);
    let mut child = cmd
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("starting ffmpeg: {e}"))?;
    let mut info = ClipInfo {
        width: stream.width,
        height: stream.height,
        frames: 1,
        fps_num: rate.0,
        fps_den: rate.1,
        color: conversion.color,
        key_interval: opts.settings.key_interval,
        drop_bits: opts.settings.drop_bits,
    };
    let mut pipe = BufReader::with_capacity(64 * 1024, child.stdout.take().unwrap());
    let result = (|| {
        (info.width, info.height) = frames::dimensions(&mut pipe, info.color)?;
        info.frames = opts.settings.sequence(output, info, |sink| {
            frames::deliver(&mut pipe, info, sink)?;
            let status = child.wait()?;
            if !status.success() {
                return Err(
                    format!("ffmpeg failed to decode the selected track ({status})").into(),
                );
            }
            Ok(())
        })?;
        Ok(info)
    })();
    if result.is_err() {
        drop(pipe);
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
