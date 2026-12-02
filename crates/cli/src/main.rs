mod bench;
mod encoding;
mod media;
mod perceptual;
mod planar;
mod quality;
mod synth;

use qualix::{ClipInfo, Color, DEFAULT_BUDGET, Decoder};
use std::env;
use std::error::Error;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;
use std::process::ExitCode;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str =
    "qualix encode INPUT OUT.qlx [--fps N/D] [--stream INDEX] [--field-order auto|progressive|tff|bff]
    [--raw PIXEL_FORMAT WIDTHxHEIGHT INPUT_FPS] [--quality 0..4|perceptual | --vbr RATE | --cbr RATE] [--profile compact|dense|fast|playback|raw-keys] [--key-interval FRAMES]
    [--input-alpha straight|premultiplied] [--input-range full|limited] [--input-matrix NAME] [--input-primaries NAME] [--input-transfer NAME]
qualix encode-raw RAW OUT.qlx WIDTH HEIGHT FPS COLOR [KEY_INTERVAL [0..4|perceptual [compact|dense|fast|playback|raw-keys]]]
    Or use named options after COLOR: [--vbr RATE | --cbr RATE | --quality LEVEL] [--key-interval FRAMES] [--profile NAME]
qualix decode IN.qlx OUT.raw|- [gbrap10le]
qualix pack10 IN.planar OUT.raw WIDTH HEIGHT gbrp10le|gbrap10le
qualix unpack10 IN.raw OUT.planar WIDTH HEIGHT gbrp10le|gbrap10le
qualix inspect IN.qlx
qualix bench IN.qlx [PASSES]
qualix quality REFERENCE.raw DECODED.raw COLOR
qualix synth OUT.raw WIDTH HEIGHT FRAMES COLOR ui|pan|particles|cuts
qualix solidify IN.qlx OUT.c SYMBOL
FPS is an integer or fraction. COLOR is srgb8, pq10, or hlg10.
RATE is decimal bits/s, such as 800k or 2.5M. The default is lossless.
File destinations must be new. Use - as the decode destination to stream to stdout.";

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("qualix: {error}");
            ExitCode::FAILURE
        }
    }
}

fn color(s: &str) -> Result<Color> {
    match s {
        "srgb8" => Ok(Color::Srgb8),
        "pq10" => Ok(Color::Pq10),
        "hlg10" => Ok(Color::Hlg10),
        _ => Err("unknown color profile".into()),
    }
}

fn open(path: &str) -> Result<Decoder<BufReader<File>>> {
    Ok(Decoder::open(
        BufReader::with_capacity(64 * 1024, File::open(path)?),
        DEFAULT_BUDGET,
    )?)
}

fn run(a: &[String]) -> Result<()> {
    match a.first().map(String::as_str) {
        None | Some("help" | "--help" | "-h") => println!("{USAGE}"),
        Some("encode") if a.len() >= 3 => media::encode(&a[1], &a[2], &a[3..])?,
        Some("encode-raw") if a.len() >= 7 => encoding::raw(a)?,
        Some("pack10" | "unpack10") if a.len() == 6 => planar::convert(a)?,
        Some("decode") if (3..=4).contains(&a.len()) => {
            let mut dec = open(&a[1])?;
            let mut planes = match a.get(3).map(String::as_str) {
                None => Vec::new(),
                Some("gbrap10le") if dec.info().color != Color::Srgb8 => {
                    vec![0; dec.info().frame_bytes()? * 2]
                }
                _ => {
                    return Err("planar decode requires a ten-bit clip and gbrap10le output".into());
                }
            };
            let mut decode = |out: &mut dyn Write| -> Result<()> {
                for i in 0..dec.info().frames {
                    let frame = dec.decode(i)?;
                    if planes.is_empty() {
                        out.write_all(frame.pixels)?;
                    } else {
                        planar::to_planar(frame.pixels, &mut planes, true);
                        out.write_all(&planes)?;
                    }
                }
                out.flush()?;
                Ok(())
            };
            if a[2] == "-" {
                decode(&mut io::stdout().lock())?;
            } else {
                write_new(&a[2], |out| decode(out))?;
            }
        }
        Some("inspect") if a.len() == 2 => {
            let dec = open(&a[1])?;
            println!(
                "{:#?}\nDecoder heap at open: {} bytes",
                dec.info(),
                dec.memory_usage().bytes()
            );
        }
        Some("bench") if (2..=3).contains(&a.len()) => {
            bench::measure(&a[1], a.get(2).map_or("5", String::as_str).parse()?)?;
        }
        Some("quality") if a.len() == 4 => quality::measure(&a[1], &a[2], color(&a[3])?)?,
        Some("synth") if a.len() == 7 => {
            let info = ClipInfo {
                width: a[2].parse()?,
                height: a[3].parse()?,
                frames: a[4].parse()?,
                color: color(&a[5])?,
                fps_num: 60,
                fps_den: 1,
                key_interval: 30,
                drop_bits: 0,
            };
            info.validate()?;
            write_new(&a[1], |out| synth::write(out, info, &a[6]))?;
        }
        Some("solidify") if a.len() == 4 => solidify(&a[1], &a[2], &a[3])?,
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

// Publish only complete outputs. A failure can neither replace an existing file
// nor leave a partial clip under its final name.
fn write_new<T>(path: &str, write: impl FnOnce(&mut BufWriter<File>) -> Result<T>) -> Result<T> {
    let path = Path::new(path);
    if path.try_exists()? {
        return Err(format!("destination exists: {}", path.display()).into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".qualix-").suffix(".partial");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    let (file, temp) = builder.tempfile_in(parent)?.into_parts();
    let mut out = BufWriter::new(file);
    let value = write(&mut out)?;
    out.flush()?;
    drop(out);
    temp.persist_noclobber(path)
        .map_err(|failure| failure.error)?;
    Ok(value)
}

fn solidify(input: &str, output: &str, symbol: &str) -> Result<()> {
    if !symbol
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        || !symbol
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Err("symbol must start with an ASCII letter and contain only letters, digits or underscores".into());
    }
    // Validate every packet before baking it into an executable.
    let mut src = BufReader::new(File::open(input)?);
    {
        let mut dec = Decoder::open(&mut src, DEFAULT_BUDGET)?;
        for i in 0..dec.info().frames {
            dec.decode(i)?;
        }
    }
    src.rewind()?;
    write_new(output, |out| {
        writeln!(
            out,
            "#include <stddef.h>\n#include <stdint.h>\nconst uint8_t qlx_asset_{symbol}[] = {{"
        )?;
        let mut chunk = [0; 16];
        loop {
            let n = src.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            for b in &chunk[..n] {
                write!(out, "0x{b:02x},")?;
            }
            writeln!(out)?;
        }
        writeln!(
            out,
            "}};\nconst size_t qlx_asset_{symbol}_size = sizeof(qlx_asset_{symbol});"
        )?;
        Ok(())
    })
}
