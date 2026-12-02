use super::{
    options::InputTags,
    probe::{Stream, known},
};
use crate::Result;
use qualix::Color;

pub(super) struct Conversion {
    pub color: Color,
    pub filter: String,
}
fn tag<'a>(supplied: Option<&'a str>, detected: &'a str, fallback: &'a str) -> &'a str {
    supplied.unwrap_or_else(|| if known(detected) { detected } else { fallback })
}
// Accept FFmpeg's CICP spelling. Only mapped constants enter the filter graph.
fn cicp(value: &str, choices: &[(&str, u8)], option: &str) -> Result<u8> {
    choices
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, id)| *id)
        .ok_or_else(|| format!("unrecognized {option} '{value}' for --input-{option}").into())
}
const MATRICES: &[(&str, u8)] = &[
    ("gbr", 0),
    ("rgb", 0),
    ("bt709", 1),
    ("fcc", 4),
    ("bt601", 5),
    ("bt470bg", 5),
    ("smpte170m", 6),
    ("smpte240m", 7),
    ("ycgco", 8),
    ("bt2020", 9),
    ("bt2020nc", 9),
    ("bt2020c", 10),
    ("smpte2085", 11),
    ("chroma-derived-nc", 12),
    ("chroma-derived-c", 13),
    ("ictcp", 14),
];
const PRIMARIES: &[(&str, u8)] = &[
    ("bt709", 1),
    ("bt470m", 4),
    ("bt470bg", 5),
    ("smpte170m", 6),
    ("smpte240m", 7),
    ("film", 8),
    ("bt2020", 9),
    ("smpte428", 10),
    ("smpte431", 11),
    ("smpte432", 12),
    ("jedec-p22", 22),
    ("ebu3213", 22),
];
const TRANSFERS: &[(&str, u8)] = &[
    ("bt709", 1),
    ("bt470m", 4),
    ("gamma22", 4),
    ("bt470bg", 5),
    ("gamma28", 5),
    ("smpte170m", 6),
    ("smpte240m", 7),
    ("linear", 8),
    ("log100", 9),
    ("log316", 10),
    ("iec61966-2-4", 11),
    ("bt1361e", 12),
    ("iec61966-2-1", 13),
    ("srgb", 13),
    ("bt2020-10", 14),
    ("bt2020-12", 15),
    ("smpte2084", 16),
    ("smpte428", 17),
    ("arib-std-b67", 18),
];

// BT.709 and sRGB share primaries and white point. Convert the transfer
// channel by channel: a gamut mapper can change saturated blues even for
// identical primaries. Preserve native byte codes for byte RGB inputs, and
// keep matrix conversion and higher precision inputs at 16 bits for the LUT.
fn bt709_to_srgb(rgb_depth: Option<u8>) -> String {
    let format = if rgb_depth.is_some_and(|bits| bits <= 8) {
        "rgba"
    } else {
        "rgba64le"
    };
    let curve = concat!(
        "st(0,if(lt(val/maxval,0.081),val/maxval/4.5,pow((val/maxval+0.099)/1.099,1/0.45)));",
        "floor(0.5+maxval*if(lte(ld(0),0.0031308),12.92*ld(0),1.055*pow(ld(0),1/2.4)-0.055))"
    );
    format!(
        "format={format},lutrgb=r='{curve}':g='{curve}':b='{curve}',setparams=color_trc=iec61966-2-1"
    )
}

impl Conversion {
    pub fn new(s: &Stream, input: &InputTags<'_>) -> Result<Self> {
        let rgb = s.rgb_depth.is_some();
        let transfer = tag(
            input.transfer,
            &s.color_transfer,
            if rgb { "srgb" } else { "bt709" },
        );
        let trc = cicp(transfer, TRANSFERS, "transfer")?;
        let (color, out_p, out_t) = match trc {
            16 => (Color::Pq10, 9, 16),
            18 => (Color::Hlg10, 9, 18),
            _ => (Color::Srgb8, 1, 13),
        };
        let sd = s.height <= 576 && s.width <= 1024;
        let broadcast = if sd && s.height <= 486 {
            "smpte170m"
        } else if sd {
            "bt470bg"
        } else {
            "bt709"
        };
        let matrix = tag(
            input.matrix,
            &s.color_space,
            if rgb {
                "gbr"
            } else if out_p == 9 {
                "bt2020nc"
            } else {
                broadcast
            },
        );
        let primaries = tag(
            input.primaries,
            &s.color_primaries,
            if out_p == 9 || matrix.starts_with("bt2020") {
                "bt2020"
            } else if rgb {
                "bt709"
            } else {
                match matrix {
                    "bt470bg" | "smpte170m" | "smpte240m" | "bt709" => matrix,
                    _ => broadcast,
                }
            },
        );
        let range = tag(
            input.range,
            &s.color_range,
            if rgb
                || s.pix_fmt.starts_with("yuvj")
                || s.pix_fmt.starts_with("gray")
                || s.pix_fmt.starts_with("ya")
            {
                "full"
            } else {
                "limited"
            },
        );
        let range = match range {
            "pc" | "full" | "jpeg" => "pc",
            "tv" | "limited" | "mpeg" => "tv",
            _ => return Err("input range must be full or limited".into()),
        };
        let m = cicp(matrix, MATRICES, "matrix")?;
        let p = cicp(primaries, PRIMARIES, "primaries")?;
        // Expand studio range in its native YUV domain. A direct 10-bit
        // limited-YUV to RGBA64 path can map reference white to 1019/1023.
        let mut filters = Vec::new();
        let rgb_input_range = if range == "tv" && !rgb && m != 0 {
            filters.push(format!("scale=in_color_matrix={m}:out_color_matrix={m}:in_range=tv:out_range=pc:flags=accurate_rnd+full_chroma_int,format=yuva444p16le"));
            "pc"
        } else {
            range
        };
        let shared_primaries = p == 1 && matches!(trc, 1 | 6);
        let scaled_transfer = if shared_primaries { trc } else { out_t };
        filters.push(format!("scale=w='if(gt(sar,1),round(iw*sar),iw)':h='if(between(sar,0.000001,1),round(ih/sar),ih)':reset_sar=1:in_color_matrix={m}:in_range={rgb_input_range}:in_primaries={p}:in_transfer={trc}:out_range=pc:out_primaries={out_p}:out_transfer={scaled_transfer}"));
        if shared_primaries {
            filters.push(bt709_to_srgb(s.rgb_depth));
        }
        let filter = filters.join(",");
        let inferred = [
            ("matrix", input.matrix, &s.color_space),
            ("range", input.range, &s.color_range),
            ("primaries", input.primaries, &s.color_primaries),
            ("transfer", input.transfer, &s.color_transfer),
        ]
        .into_iter()
        .filter_map(|(name, setting, detected)| {
            (setting.is_none() && !known(detected)).then_some(name)
        })
        .collect::<Vec<_>>();
        if !inferred.is_empty() {
            eprintln!("using inferred input tags: {}", inferred.join(", "));
        }
        eprintln!(
            "stream {} ({} {}), input matrix={matrix} range={range} primaries={primaries} transfer={transfer} -> {color:?}",
            s.index, s.codec_name, s.pix_fmt
        );
        Ok(Self { color, filter })
    }
}
