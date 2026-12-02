use super::source::Source;
use crate::Result;
use serde::Deserialize;
use std::{collections::HashMap, process::Command};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Stream {
    pub index: u32,
    #[serde(skip)]
    pub rgb_depth: Option<u8>,
    pub codec_name: String,
    pub pix_fmt: String,
    pub width: u32,
    pub height: u32,
    pub field_order: String,
    pub time_base: String,
    pub avg_frame_rate: String,
    pub r_frame_rate: String,
    pub color_space: String,
    pub color_primaries: String,
    pub color_transfer: String,
    pub color_range: String,
    pub disposition: HashMap<String, i32>,
    pub tags: HashMap<String, String>,
    pub side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
pub(super) struct SideData {
    pub side_data_type: String,
    pub displaymatrix: Option<String>,
}

#[derive(Deserialize)]
struct PixelFormat {
    name: String,
    flags: HashMap<String, i32>,
    #[serde(default)]
    components: Vec<Component>,
}
#[derive(Deserialize)]
struct Component {
    bit_depth: u8,
}
#[derive(Deserialize)]
struct Probe {
    streams: Vec<Stream>,
    pixel_formats: Vec<PixelFormat>,
}

pub(super) fn select(source: &Source<'_>, index: Option<u32>) -> Result<Stream> {
    let entries = concat!(
        "stream=index,codec_name,width,height,pix_fmt,field_order,time_base,avg_frame_rate,r_frame_rate,",
        "color_space,color_primaries,color_transfer,color_range:stream_disposition=default:stream_tags=alpha_mode:",
        "stream_side_data=side_data_type,displaymatrix:pixel_format=name:pixel_format_flags=rgb,palette:pixel_format_components"
    );
    let mut cmd = Command::new(&source.tools.ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "V",
        "-show_streams",
        "-show_pixel_formats",
        "-show_entries",
        entries,
        "-of",
        "json",
    ]);
    let output = source
        .input(&mut cmd)
        .output()
        .map_err(|e| format!("starting ffprobe: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "ffprobe: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    let probe: Probe = serde_json::from_slice(&output.stdout)?;
    let mut stream = probe
        .streams
        .into_iter()
        .filter(|s| index.is_none_or(|i| i == s.index))
        .min_by_key(|s| (s.disposition.get("default") != Some(&1), s.index))
        .ok_or("input has no matching video track (cover art is excluded)")?;
    if stream
        .side_data_list
        .iter()
        .any(|s| s.side_data_type.contains("DOVI"))
    {
        return Err("Dolby Vision requires an explicitly mastered SDR, PQ or HLG input".into());
    }
    if let Some(raw) = source.raw {
        stream.avg_frame_rate = raw.fps.to_string();
        stream.r_frame_rate = raw.fps.to_string();
    }
    stream.rgb_depth = probe
        .pixel_formats
        .iter()
        .find(|p| p.name == stream.pix_fmt)
        .filter(|p| {
            ["rgb", "palette"]
                .iter()
                .any(|&k| p.flags.get(k) == Some(&1))
        })
        .and_then(|p| p.components.iter().map(|c| c.bit_depth).max());
    Ok(stream)
}

pub(super) fn known(v: &str) -> bool {
    !matches!(v, "" | "unknown" | "unspecified" | "N/A" | "reserved")
}
impl Stream {
    pub fn alpha_decoder(&self) -> Option<&'static str> {
        if !self
            .tags
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("alpha_mode") && v == "1")
        {
            return None;
        }
        match self.codec_name.as_str() {
            "vp8" => Some("libvpx"),
            "vp9" => Some("libvpx-vp9"),
            _ => None,
        }
    }
}
