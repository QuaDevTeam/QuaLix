use crate::{Result, encoding::Rate};

/// Container average and nominal rates can disagree, particularly for short
/// clips. Evaluate both against presentation timestamps measured in source ticks.
pub(super) struct Cadence {
    time_base: Option<Rate>,
    rates: [Option<Rate>; 2],
    peak_error: [f64; 2],
    first: Option<i64>,
    last: Option<i64>,
    last_duration: Option<i64>,
    shortest: i64,
    longest: i64,
    timestamps: u32,
}

impl Cadence {
    pub fn new(time_base: &str, average: &str, nominal: &str) -> Self {
        Self {
            time_base: time_base.parse().ok(),
            rates: [average.parse().ok(), nominal.parse().ok()],
            peak_error: [0.0; 2],
            first: None,
            last: None,
            last_duration: None,
            shortest: i64::MAX,
            longest: 0,
            timestamps: 0,
        }
    }
    pub fn observe(&mut self, pts: Option<i64>, duration: Option<i64>) -> Result<()> {
        let Some(pts) = pts else { return Ok(()) };
        if let Some(last) = self.last {
            let delta = pts
                .checked_sub(last)
                .ok_or("invalid presentation timestamp")?;
            if delta <= 0 {
                return Err("video timestamps must increase in presentation order".into());
            }
            self.shortest = self.shortest.min(delta);
            self.longest = self.longest.max(delta);
        }
        let first = *self.first.get_or_insert(pts);
        let elapsed = pts
            .checked_sub(first)
            .ok_or("invalid presentation interval")? as f64;
        self.last = Some(pts);
        self.last_duration = duration;
        if let Some(Rate(tn, td)) = self.time_base {
            for (&rate, error) in self.rates.iter().zip(&mut self.peak_error) {
                if let Some(Rate(n, d)) = rate {
                    let period = (f64::from(d) * f64::from(td)) / (f64::from(n) * f64::from(tn));
                    *error = error.max((elapsed - f64::from(self.timestamps) * period).abs());
                    if let Some(ticks) = duration.filter(|&t| t > 0) {
                        *error = error.max((ticks as f64 - period).abs());
                    }
                }
            }
        }
        self.timestamps = self
            .timestamps
            .checked_add(1)
            .ok_or("too many timestamps")?;
        Ok(())
    }
    pub fn variable(&self) -> bool {
        let different_steps = self.longest > self.shortest;
        (different_steps && (self.longest - self.shortest > 1 || self.rates[0] != self.rates[1]))
            || self
                .rates
                .iter()
                .zip(self.peak_error)
                .filter(|(r, _)| r.is_some())
                .all(|(_, error)| error > 1.000001)
    }

    fn measured_rate(&self) -> Option<Rate> {
        let Rate(tn, td) = self.time_base?;
        let (intervals, ticks) = if self.timestamps > 1 {
            (self.timestamps - 1, self.last?.checked_sub(self.first?)?)
        } else {
            (1, self.last_duration?)
        };
        Rate::ratio(
            u128::from(intervals) * u128::from(td),
            u128::try_from(ticks).ok()? * u128::from(tn),
        )
        .ok()
    }
    pub fn rate(&self, fields: bool, requested: Option<Rate>) -> Result<Rate> {
        if let Some(rate) = requested {
            return Ok(rate);
        }
        let [average, nominal] = self.rates;
        let estimate = if self.variable() {
            nominal
                .filter(|Rate(n, d)| u64::from(*n) <= 240 * u64::from(*d))
                .or(average)
                .or(nominal)
        } else if self.timestamps < 2 || self.peak_error[1] < self.peak_error[0] {
            nominal.or(average)
        } else {
            average.or(nominal)
        };
        let Rate(n, d) = estimate
            .or_else(|| self.measured_rate())
            .ok_or("no usable source frame rate; specify --fps")?;
        if fields && d.is_multiple_of(2) {
            Ok(Rate(n, d / 2))
        } else if fields {
            Ok(Rate(
                n.checked_mul(2)
                    .ok_or("field rate exceeds QLX representation")?,
                d,
            ))
        } else {
            Ok(Rate(n, d))
        }
    }

    pub fn needs_resampling(&self, rate: Rate, fields: bool) -> bool {
        if self.variable() {
            return true;
        }
        let Ok(native) = self.rate(fields, None) else {
            return true;
        };
        let drift = (f64::from(rate.0) * f64::from(native.1)
            / (f64::from(rate.1) * f64::from(native.0))
            - 1.0)
            .abs();
        // Explicit corrections of fractions rounded by a muxer keep every
        // picture when the accumulated change is less than half a frame.
        drift > 0.000001
            || drift * f64::from(self.timestamps) * if fields { 2.0 } else { 1.0 } >= 0.5
    }
}
