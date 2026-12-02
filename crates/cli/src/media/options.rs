use super::source::Raw;
use crate::{
    Result,
    encoding::{EncodingOptions, Rate, Settings},
};

#[derive(Default)]
pub(super) struct InputTags<'a> {
    pub range: Option<&'a str>,
    pub alpha: Option<&'a str>,
    pub matrix: Option<&'a str>,
    pub primaries: Option<&'a str>,
    pub transfer: Option<&'a str>,
}

pub(super) struct Options<'a> {
    pub stream: Option<u32>,
    pub raw: Option<Raw<'a>>,
    pub rate: Option<Rate>,
    pub fields: &'a str,
    pub tags: InputTags<'a>,
    pub settings: Settings,
}

impl<'a> Options<'a> {
    pub fn parse(args: &'a [String]) -> Result<Self> {
        let mut encoding = EncodingOptions::default();
        let (mut stream, mut rate, mut fields) = (None, None, "auto");
        let mut raw = None;
        let mut tags = InputTags::default();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            let v = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?
                .as_str();
            if encoding.option(flag, v)? {
                continue;
            }
            match flag.as_str() {
                "--raw" => {
                    let size = args
                        .next()
                        .ok_or("--raw requires PIXEL_FORMAT WIDTHxHEIGHT FPS")?;
                    let fps = args
                        .next()
                        .ok_or("--raw requires PIXEL_FORMAT WIDTHxHEIGHT FPS")?;
                    raw = Some(Raw::new(v, size, fps)?);
                }
                "--stream" => stream = Some(v.parse()?),
                "--fps" => rate = Some(v.parse()?),
                "--field-order" if matches!(v, "auto" | "progressive" | "tff" | "bff") => {
                    fields = v
                }
                "--input-alpha" if matches!(v, "straight" | "premultiplied") => {
                    tags.alpha = Some(v)
                }
                "--input-range" => tags.range = Some(v),
                "--input-matrix" => tags.matrix = Some(v),
                "--input-primaries" => tags.primaries = Some(v),
                "--input-transfer" => tags.transfer = Some(v),
                _ => return Err(format!("invalid import option {flag} {v}").into()),
            }
        }
        Ok(Self {
            raw,
            stream,
            rate,
            fields,
            tags,
            settings: encoding.settings()?,
        })
    }
}
