use super::probe::Stream;
use crate::Result;

/// Apply the display matrix after field reconstruction and square-pixel scaling.
/// The first two rows map the input raster axes to display axes.
pub(super) fn orientation(stream: &Stream) -> Result<Option<String>> {
    let Some(data) = stream
        .side_data_list
        .iter()
        .find(|d| d.side_data_type == "Display Matrix")
    else {
        return Ok(None);
    };
    let matrix = data
        .displaymatrix
        .as_deref()
        .ok_or("missing video display matrix")?;
    let values = matrix
        .lines()
        .filter_map(|line| line.split_once(':'))
        .flat_map(|(_, row)| row.split_whitespace())
        .map(str::parse::<i64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [a, b, 0, c, d, 0, _, _, 1073741824] = values[..] else {
        return Err("unsupported perspective in video display matrix".into());
    };
    let filter = match (a, b, c, d) {
        (65536, 0, 0, 65536) => return Ok(None),
        (-65536, 0, 0, 65536) => "hflip",
        (65536, 0, 0, -65536) => "vflip",
        (-65536, 0, 0, -65536) => "hflip,vflip",
        (0, -65536, 65536, 0) => "transpose=cclock",
        (0, 65536, -65536, 0) => "transpose=clock",
        (0, 65536, 65536, 0) => "transpose=clock,hflip",
        (0, -65536, -65536, 0) => "transpose=clock,vflip",
        _ => {
            let [x, y, u, v] = [a, b, c, d].map(|n| n as f64 / 65536.0);
            let tolerance = 0.00005; // rounding of fixed-point coefficients
            if (x.hypot(y) - 1.0).abs() > tolerance
                || (u.hypot(v) - 1.0).abs() > tolerance
                || (x * u + y * v).abs() > tolerance
            {
                return Err("video display matrix contains scaling or shear; bake the transform into the master".into());
            }
            let mirrored = x * v - y * u < 0.0;
            let angle = if mirrored { (-y).atan2(-x) } else { y.atan2(x) };
            let prefix = if mirrored { "hflip," } else { "" };
            return Ok(Some(format!(
                "{prefix}rotate={angle}:ow=ceil(rotw({angle})):oh=ceil(roth({angle})):c=black@0"
            )));
        }
    };
    Ok(Some(filter.to_owned()))
}
