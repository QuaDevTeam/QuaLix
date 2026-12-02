use super::source::Source;
use super::{
    options::InputTags,
    probe::{Stream, known},
    timing::Cadence,
};
use crate::Result;
use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

/// Read frame flags and color tags in presentation order, including metadata
/// that the container omitted. Memory usage is independent of clip duration.
pub(super) struct Scan {
    pub interlaced: bool,
    pub progressive: bool,
    pub cadence: Cadence,
}
pub(super) fn scan(source: &Source<'_>, s: &mut Stream, tags: &InputTags<'_>) -> Result<Scan> {
    let entries = concat!(
        "frame=width,height,pix_fmt,sample_aspect_ratio,best_effort_timestamp,interlaced_frame,duration,",
        "color_range,color_space,color_primaries,color_transfer:frame_side_data=side_data_type"
    );
    let mut cmd = Command::new(&source.tools.ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        &s.index.to_string(),
        "-show_frames",
        "-show_entries",
        entries,
        "-of",
        "compact=p=0",
    ]);
    let mut child = source.input(&mut cmd).stdout(Stdio::piped()).spawn()?;
    let frames = BufReader::new(child.stdout.take().unwrap());
    let result = (|| {
        let mut scan = Scan {
            interlaced: false,
            progressive: false,
            cadence: Cadence::new(&s.time_base, &s.avg_frame_rate, &s.r_frame_rate),
        };
        let mut sar = String::new();
        for line in frames.lines() {
            let line = line?;
            if line.contains("Dolby Vision") {
                return Err("master Dolby Vision to SDR/PQ/HLG before import".into());
            }
            if (line.contains("ICC profile") || line.contains("ICC Profile"))
                && (tags.primaries.is_none() || tags.transfer.is_none())
            {
                return Err("embedded ICC profile: supply known --input-primaries and --input-transfer, or apply the ICC profile to the master".into());
            }
            let (mut pts, mut duration) = (None, None);
            for (k, v) in line.split('|').filter_map(|f| f.split_once('=')) {
                match k {
                    "interlaced_frame" => {
                        if v == "1" {
                            scan.interlaced = true
                        } else {
                            scan.progressive = true
                        }
                    }
                    "width" if v.parse::<u32>()? != s.width => {
                        return Err("video changes width within the track".into());
                    }
                    "height" if v.parse::<u32>()? != s.height => {
                        return Err("video changes height within the track".into());
                    }
                    "pix_fmt" => consistent(&mut s.pix_fmt, v, k)?,
                    "sample_aspect_ratio" => consistent(&mut sar, v, k)?,
                    "color_space" if tags.matrix.is_none() => consistent(&mut s.color_space, v, k)?,
                    "color_transfer" if tags.transfer.is_none() => {
                        consistent(&mut s.color_transfer, v, k)?
                    }
                    "color_range" if tags.range.is_none() => consistent(&mut s.color_range, v, k)?,
                    "color_primaries" if tags.primaries.is_none() => {
                        consistent(&mut s.color_primaries, v, k)?
                    }
                    "best_effort_timestamp" if v != "N/A" => pts = Some(v.parse()?),
                    "duration" if v != "N/A" => duration = Some(v.parse()?),
                    _ => {}
                }
            }
            scan.cadence.observe(pts, duration)?;
        }
        Ok(scan)
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    if !child.wait()?.success() && result.is_ok() {
        return Err("ffprobe could not scan input frames".into());
    }
    result
}
fn consistent(value: &mut String, frame: &str, label: &str) -> Result<()> {
    if known(frame) {
        if known(value) && value != frame {
            return Err(format!(
                "video changes {label} from {value} to {frame}; master each segment separately"
            )
            .into());
        }
        if !known(value) {
            *value = frame.to_owned();
        }
    }
    Ok(())
}
