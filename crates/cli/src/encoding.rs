use crate::{Result, color, perceptual, write_new};
use qualix::{ClipInfo, Encoder, MAX_FRAMES, RateMode};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::{fmt, str::FromStr};

#[derive(Clone, Copy)]
pub(crate) enum Profile {
    Compact,
    Dense,
    Fast,
    Playback,
    RawKeys,
}

impl Profile {
    fn encoder<W: Write>(self, out: W, info: ClipInfo) -> Result<Encoder<W>> {
        let enc = Encoder::new(out, info)?;
        Ok(match self {
            Self::Compact => enc,
            Self::Dense => enc.with_dense_search(),
            Self::Fast => enc.with_fast_search(),
            Self::Playback => enc.with_playback_search(),
            Self::RawKeys => enc.with_raw_keys(),
        })
    }
    fn parse(name: &str) -> Result<Self> {
        match name {
            "compact" => Ok(Self::Compact),
            "dense" => Ok(Self::Dense),
            "fast" => Ok(Self::Fast),
            "playback" => Ok(Self::Playback),
            "raw-keys" => Ok(Self::RawKeys),
            _ => Err("encoder profile must be compact, dense, fast, playback, or raw-keys".into()),
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Dense => "dense",
            Self::Fast => "fast",
            Self::Playback => "playback",
            Self::RawKeys => "raw-keys",
        }
    }
}

pub(crate) fn encode_stream<W: Write>(
    input: &mut impl Read,
    out: W,
    info: ClipInfo,
    profile: Profile,
) -> Result<W> {
    let mut enc = profile.encoder(out, info)?;
    let mut pixels = vec![0; info.frame_bytes()?];
    for _ in 0..info.frames {
        input.read_exact(&mut pixels)?;
        enc.write_frame(&pixels)?;
    }
    Ok(enc.finish()?)
}

/// Exact rational frame rate in the file header and FFmpeg time grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rate(pub u32, pub u32);

impl Rate {
    pub fn ratio(n: u128, d: u128) -> Result<Self> {
        if n == 0 || d == 0 {
            return Err("frame rate must be a positive integer or fraction".into());
        }
        let (mut x, mut y) = (n, d);
        while y != 0 {
            (x, y) = (y, x % y);
        }
        Ok(Self((n / x).try_into()?, (d / x).try_into()?))
    }
}

impl FromStr for Rate {
    type Err = Box<dyn std::error::Error>;
    fn from_str(value: &str) -> Result<Self> {
        let (n, d) = value.split_once('/').unwrap_or((value, "1"));
        Self::ratio(n.parse()?, d.parse()?)
    }
}
impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.0, self.1)
    }
}

/// SI bits per second. Parse decimal text with integer arithmetic so both the
/// requested rate and the byte schedule are reproducible for fractional fps.
fn bitrate(s: &str) -> Result<u64> {
    let s = s.to_ascii_lowercase();
    let s = s.strip_suffix("bps").unwrap_or(&s);
    let (digits, unit) = if let Some(v) = s.strip_suffix('m') {
        (v, 1_000_000u128)
    } else if let Some(v) = s.strip_suffix('k') {
        (v, 1000)
    } else {
        (s, 1)
    };
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty()
        || !whole.bytes().all(|v| v.is_ascii_digit())
        || !frac.bytes().all(|v| v.is_ascii_digit())
        || (digits.contains('.') && frac.is_empty())
        || frac.len() > 18
    {
        return Err("invalid bitrate, use bits/s, 800k or 2.5M".into());
    }
    let den = 10u128.pow(frac.len() as u32);
    let part = if frac.is_empty() {
        0
    } else {
        frac.parse::<u128>()?
    } * unit;
    if part % den != 0 {
        return Err("bitrate must be a whole number of bits per second".into());
    }
    let n = whole
        .parse::<u128>()?
        .checked_mul(unit)
        .and_then(|v| v.checked_add(part / den))
        .ok_or("bitrate overflow")?;
    if n == 0 {
        return Err("bitrate must be positive".into());
    }
    Ok(n.try_into()?)
}

#[derive(Default)]
pub(crate) struct EncodingOptions<'a> {
    interval: Option<&'a str>,
    quality: Option<&'a str>,
    profile: Option<&'a str>,
    rate: Option<(RateMode, u64)>,
}
impl<'a> EncodingOptions<'a> {
    pub(crate) fn option(&mut self, flag: &str, value: &'a str) -> Result<bool> {
        match flag {
            "--key-interval" if self.interval.is_none() => self.interval = Some(value),
            "--profile" if self.profile.is_none() => self.profile = Some(value),
            "--quality" if self.quality.is_none() && self.rate.is_none() => {
                self.quality = Some(value)
            }
            "--vbr" | "--cbr" if self.quality.is_none() && self.rate.is_none() => {
                self.rate = Some((
                    if flag == "--vbr" {
                        RateMode::Vbr
                    } else {
                        RateMode::Cbr
                    },
                    bitrate(value)?,
                ));
            }
            "--quality" | "--vbr" | "--cbr" => {
                return Err("choose exactly one quality or target bitrate option".into());
            }
            "--key-interval" | "--profile" => return Err(format!("duplicate option {flag}").into()),
            _ => return Ok(false),
        }
        Ok(true)
    }
    pub(crate) fn settings(self) -> Result<Settings> {
        let mut s = Settings::new(
            self.interval.unwrap_or("30"),
            self.quality.unwrap_or("0"),
            self.profile,
        )?;
        s.rate = self.rate;
        Ok(s)
    }
}

pub(crate) struct Settings {
    pub key_interval: u32,
    pub drop_bits: u8,
    perceptual: bool,
    rate: Option<(RateMode, u64)>,
    profile: Profile,
}

impl Settings {
    pub fn new(interval: &str, quality: &str, profile: Option<&str>) -> Result<Self> {
        let perceptual = quality == "perceptual";
        let drop_bits = if perceptual { 0 } else { quality.parse()? };
        let key_interval = interval.parse()?;
        if !(1..=240).contains(&key_interval) || drop_bits > 4 {
            return Err(
                "key interval must be 1..240 and quality must be 0..4 or perceptual".into(),
            );
        }
        Ok(Self {
            key_interval,
            drop_bits,
            perceptual,
            rate: None,
            profile: Profile::parse(profile.unwrap_or(if perceptual {
                "dense"
            } else {
                "compact"
            }))?,
        })
    }

    /// Numeric quality streams into the unpublished clip. Perceptual mastering
    /// needs to replay identical pixels for each eligible quantization level.
    pub fn sequence(
        &self,
        output: &str,
        mut info: ClipInfo,
        deliver: impl FnOnce(&mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()>,
    ) -> Result<u32> {
        let mut frames = 0;
        let size = info.frame_bytes()?;
        if self.perceptual || self.rate.is_some() {
            let mut raw = tempfile::tempfile()?;
            {
                let mut writer = BufWriter::new(&mut raw);
                deliver(&mut |pixels| {
                    if frames == MAX_FRAMES || pixels.len() != size {
                        return Err("invalid normalized frame sequence".into());
                    }
                    writer.write_all(pixels)?;
                    frames += 1;
                    Ok(())
                })?;
                writer.flush()?;
            }
            raw.rewind()?;
            self.write(raw, output, info)?;
        } else {
            info.frames = MAX_FRAMES;
            write_new(output, |out| {
                let mut encoder = self.profile.encoder(out, info)?;
                deliver(&mut |pixels| {
                    encoder.write_frame(pixels)?;
                    frames += 1;
                    Ok(())
                })?;
                encoder.finish_counted()?;
                Ok(())
            })?;
        }
        Ok(frames)
    }

    pub fn write(&self, input: File, output: &str, mut info: ClipInfo) -> Result<()> {
        let size = info.frame_bytes()? as u64;
        let length = input.metadata()?.len();
        if !length.is_multiple_of(size) {
            return Err("input ends within a frame".into());
        }
        info.frames = (length / size).try_into()?;
        info.validate()?;
        let mut input = BufReader::new(input);
        if let Some((mode, bps)) = self.rate {
            let enc = self.profile.encoder(std::io::sink(), info)?;
            let r = write_new(output, |out| {
                Ok(enc.encode_bitrate(&mut input, out, mode, bps)?)
            })?;
            println!(
                "{}",
                serde_json::json!({
                    "mode":if mode==RateMode::Vbr {"vbr"} else {"cbr"},
                    "target_bps":bps, "actual_bps":r.bytes as f64 *8.0*f64::from(info.fps_num)/(f64::from(info.frames)*f64::from(info.fps_den)),
                    "bytes":r.bytes,"picture_bytes":r.picture_bytes,"padding_bytes":r.padding_bytes,
                    "framing_bytes":r.bytes-r.picture_bytes-r.padding_bytes,
                    "min_packet_bytes":r.min_packet,"max_packet_bytes":r.max_packet,"frames":info.frames,
                    "exact_frames":r.exact_frames,"grid_frames":r.grid_frames,"cosine_frames":r.cosine_frames,"region_frames":r.region_frames,"held_frames":r.held_frames,
                    "fixed_lossless_stream":r.fixed_lossless_stream,"profile":self.profile.name()
                })
            );
        } else if self.perceptual {
            let report = write_new(output, |out| {
                perceptual::master(&mut input, out, info, self.profile)
            })?;
            println!("{report}");
        } else {
            write_new(output, |out| {
                encode_stream(&mut input, out, info, self.profile).map(drop)
            })?;
        }
        Ok(())
    }
}

pub(crate) fn raw(a: &[String]) -> Result<()> {
    let tail = &a[7..];
    let named = tail
        .iter()
        .position(|v| v.starts_with("--"))
        .unwrap_or(tail.len());
    if named > 3 {
        return Err("unexpected positional encode-raw option".into());
    }
    let mut options = EncodingOptions::default();
    for (&flag, value) in ["--key-interval", "--quality", "--profile"]
        .iter()
        .zip(&tail[..named])
    {
        options.option(flag, value)?;
    }
    let mut args = tail[named..].iter();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        if !options.option(flag, value)? {
            return Err(format!("unknown encode option {flag}").into());
        }
    }
    let settings = options.settings()?;
    let Rate(fps_num, fps_den) = a[5].parse()?;
    let info = ClipInfo {
        width: a[3].parse()?,
        height: a[4].parse()?,
        fps_num,
        fps_den,
        frames: 1,
        color: color(&a[6])?,
        key_interval: settings.key_interval,
        drop_bits: settings.drop_bits,
    };
    settings.write(File::open(&a[1])?, &a[2], info)
}
