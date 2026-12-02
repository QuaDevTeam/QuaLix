use crate::{Result, encoding::Rate};
use std::{path::Path, process::Command};

/// Untagged frame dumps need the same demuxer configuration for metadata,
/// frame timestamps and the actual pixel decoder.
pub(super) struct Raw<'a> {
    pixel_format: &'a str,
    size: &'a str,
    pub fps: Rate,
}
impl<'a> Raw<'a> {
    pub fn new(pixel_format: &'a str, size: &'a str, rate: &str) -> Result<Self> {
        let (width, height) = size
            .split_once('x')
            .ok_or("raw size must be WIDTHxHEIGHT")?;
        let (w, h) = (width.parse::<u32>()?, height.parse::<u32>()?);
        if w == 0 || h == 0 {
            return Err("raw dimensions must be positive".into());
        }
        Ok(Self {
            pixel_format,
            size,
            fps: rate.parse()?,
        })
    }
}

pub(super) struct Source<'a> {
    pub path: &'a Path,
    pub raw: Option<&'a Raw<'a>>,
    pub tools: super::tools::Tools,
}
impl Source<'_> {
    pub fn input<'a>(&self, cmd: &'a mut Command) -> &'a mut Command {
        if let Some(raw) = self.raw {
            cmd.args([
                "-f",
                "rawvideo",
                "-pixel_format",
                raw.pixel_format,
                "-video_size",
                raw.size,
                "-framerate",
                &raw.fps.to_string(),
            ]);
        }
        cmd.arg("-i").arg(self.path)
    }
}
