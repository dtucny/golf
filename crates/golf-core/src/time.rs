//! Exact rational time: frame rates, the four time-value forms, and their
//! resolution to seconds.

use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Mul, Sub};

/// Largest integer accepted in any one component of a time value or frame
/// rate. Keeping components this small keeps every sum and product far inside
/// `i128`, so the arithmetic below cannot overflow on parsed input.
const MAX_COMPONENT: u64 = 1_000_000_000_000;

/// An exact rational number, always stored reduced with a positive denominator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rational {
    num: i128,
    den: i128,
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

impl Rational {
    pub const ZERO: Rational = Rational { num: 0, den: 1 };
    pub const ONE: Rational = Rational { num: 1, den: 1 };

    /// Returns `None` when `den` is zero.
    pub fn new(num: i128, den: i128) -> Option<Self> {
        (den != 0).then(|| Self::reduced(num, den))
    }

    fn reduced(num: i128, den: i128) -> Self {
        let g = gcd(num, den).max(1);
        let sign = if den < 0 { -1 } else { 1 };
        Rational {
            num: sign * num / g,
            den: sign * den / g,
        }
    }

    pub fn from_int(n: i64) -> Self {
        Rational {
            num: n.into(),
            den: 1,
        }
    }

    pub fn numer(self) -> i128 {
        self.num
    }

    pub fn denom(self) -> i128 {
        self.den
    }

    /// Returns `None` when dividing by zero.
    pub fn checked_div(self, rhs: Rational) -> Option<Rational> {
        (rhs.num != 0).then(|| Self::reduced(self.num * rhs.den, self.den * rhs.num))
    }

    /// The largest integer not greater than this value.
    pub fn floor(self) -> i128 {
        self.num.div_euclid(self.den)
    }

    /// A lossy conversion, for display and for easing curves only.
    pub fn to_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

impl Add for Rational {
    type Output = Rational;
    fn add(self, rhs: Rational) -> Rational {
        Self::reduced(self.num * rhs.den + rhs.num * self.den, self.den * rhs.den)
    }
}

impl Sub for Rational {
    type Output = Rational;
    fn sub(self, rhs: Rational) -> Rational {
        Self::reduced(self.num * rhs.den - rhs.num * self.den, self.den * rhs.den)
    }
}

impl Mul for Rational {
    type Output = Rational;
    fn mul(self, rhs: Rational) -> Rational {
        Self::reduced(self.num * rhs.num, self.den * rhs.den)
    }
}

impl Ord for Rational {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.num * other.den).cmp(&(other.num * self.den))
    }
}

impl PartialOrd for Rational {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

/// Why a time value or frame rate could not be read or resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimeError {
    /// The text is not one of the four time forms.
    Syntax(String),
    /// A number is too large to be a sensible time.
    OutOfRange(String),
    /// The frame rate is not a positive integer or `n/d`.
    FrameRate(String),
    /// A frame count or timecode was used, but the document has no `frameRate`.
    NeedsFrameRate,
    /// A timecode field is outside its range, for example frame 24 at 24 fps.
    TimecodeField {
        field: &'static str,
        value: u64,
        limit: u64,
    },
    /// Drop-frame timecode is only defined for 30000/1001 and 60000/1001.
    DropFrameRate,
    /// The timecode names a frame number that drop-frame counting skips.
    DroppedFrame,
}

impl fmt::Display for TimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimeError::Syntax(s) => write!(
                f,
                "`{s}` is not a time value (expected seconds like `12.5s` or `12012/1001s`, \
                 frames like `300f`, or timecode like `00:00:12:15`)"
            ),
            TimeError::OutOfRange(s) => write!(f, "`{s}` is too large for a time value"),
            TimeError::FrameRate(s) => write!(
                f,
                "`{s}` is not a frame rate (expected a positive integer or a ratio like `24000/1001`)"
            ),
            TimeError::NeedsFrameRate => write!(
                f,
                "frame counts and timecode need a `frameRate` on the root element"
            ),
            TimeError::TimecodeField { field, value, limit } => {
                write!(f, "timecode {field} is {value}, but must be below {limit}")
            }
            TimeError::DropFrameRate => write!(
                f,
                "drop-frame timecode (`;`) is only defined for 30000/1001 and 60000/1001"
            ),
            TimeError::DroppedFrame => write!(
                f,
                "this frame number does not exist in drop-frame timecode"
            ),
        }
    }
}

impl std::error::Error for TimeError {}

fn digits(s: &str, whole: &str) -> Result<u64, TimeError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TimeError::Syntax(whole.to_string()));
    }
    match s.parse::<u64>() {
        Ok(n) if n <= MAX_COMPONENT => Ok(n),
        _ => Err(TimeError::OutOfRange(whole.to_string())),
    }
}

/// The document's reference frame rate, in frames per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRate(Rational);

impl FrameRate {
    /// Parses `25` or `24000/1001`.
    pub fn parse(s: &str) -> Result<Self, TimeError> {
        let text = s.trim();
        let bad = || TimeError::FrameRate(text.to_string());
        let (n, d) = match text.split_once('/') {
            Some((n, d)) => (n, d),
            None => (text, "1"),
        };
        let n = digits(n, text).map_err(|_| bad())?;
        let d = digits(d, text).map_err(|_| bad())?;
        if n == 0 || d == 0 {
            return Err(bad());
        }
        Ok(FrameRate(Rational::reduced(n.into(), d.into())))
    }

    pub fn as_rational(self) -> Rational {
        self.0
    }

    /// The integer frame count that timecode uses per second: 24 for
    /// 24000/1001, 30 for 30000/1001.
    pub fn timebase(self) -> u64 {
        let twice = self.0 * Rational::from_int(2) + Rational::ONE;
        (twice.floor() / 2) as u64
    }

    /// The presentation time of frame `n`, counting from zero.
    pub fn frame_time(self, n: u64) -> Rational {
        Rational::reduced(i128::from(n) * self.0.denom(), self.0.numer())
    }

    fn drop_frames(self) -> Option<u64> {
        let r = self.0;
        if r == Rational::reduced(30000, 1001) {
            Some(2)
        } else if r == Rational::reduced(60000, 1001) {
            Some(4)
        } else {
            None
        }
    }
}

impl fmt::Display for FrameRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A time as written in a document, before it is resolved against a frame rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeValue {
    /// `12.5s` or `12012/1001s`.
    Seconds(Rational),
    /// `300f`.
    Frames(u64),
    /// `00:00:12:15`, or `00:00:12;15` for drop-frame.
    Timecode {
        hours: u64,
        minutes: u64,
        seconds: u64,
        frames: u64,
        drop_frame: bool,
    },
}

impl TimeValue {
    pub fn parse(s: &str) -> Result<Self, TimeError> {
        let text = s.trim();
        let syntax = || TimeError::Syntax(text.to_string());
        if text.contains(':') {
            return Self::parse_timecode(text);
        }
        if let Some(body) = text.strip_suffix('s') {
            if let Some((n, d)) = body.split_once('/') {
                let n = digits(n, text)?;
                let d = digits(d, text)?;
                if d == 0 {
                    return Err(syntax());
                }
                return Ok(TimeValue::Seconds(Rational::reduced(n.into(), d.into())));
            }
            let (whole, frac) = match body.split_once('.') {
                Some((w, f)) => (w, f),
                None => (body, ""),
            };
            if body.contains('.') && frac.is_empty() {
                return Err(syntax());
            }
            if frac.len() > 9 {
                return Err(TimeError::OutOfRange(text.to_string()));
            }
            let whole = digits(whole, text)?;
            let scale = 10i128.pow(frac.len() as u32);
            let frac = if frac.is_empty() {
                0
            } else {
                digits(frac, text)?
            };
            let num = i128::from(whole) * scale + i128::from(frac);
            return Ok(TimeValue::Seconds(Rational::reduced(num, scale)));
        }
        if let Some(body) = text.strip_suffix('f') {
            return Ok(TimeValue::Frames(digits(body, text)?));
        }
        Err(syntax())
    }

    fn parse_timecode(text: &str) -> Result<Self, TimeError> {
        let syntax = || TimeError::Syntax(text.to_string());
        let parts: Vec<&str> = text.split(':').collect();
        let (h, m, s, f, drop_frame) = match parts.as_slice() {
            [h, m, s, f] if !f.contains(';') && !s.contains(';') => (*h, *m, *s, *f, false),
            [h, m, sf] => {
                let (s, f) = sf.split_once(';').ok_or_else(syntax)?;
                (*h, *m, s, f, true)
            }
            _ => return Err(syntax()),
        };
        Ok(TimeValue::Timecode {
            hours: digits(h, text)?,
            minutes: digits(m, text)?,
            seconds: digits(s, text)?,
            frames: digits(f, text)?,
            drop_frame,
        })
    }

    /// Resolves to exact seconds. Frame counts and timecode need the
    /// document's frame rate.
    pub fn resolve(self, rate: Option<FrameRate>) -> Result<Rational, TimeError> {
        match self {
            TimeValue::Seconds(r) => Ok(r),
            TimeValue::Frames(n) => {
                let rate = rate.ok_or(TimeError::NeedsFrameRate)?;
                Ok(rate.frame_time(n))
            }
            TimeValue::Timecode {
                hours,
                minutes,
                seconds,
                frames,
                drop_frame,
            } => {
                let rate = rate.ok_or(TimeError::NeedsFrameRate)?;
                let base = rate.timebase();
                let field = |field, value, limit| {
                    if value < limit {
                        Ok(())
                    } else {
                        Err(TimeError::TimecodeField {
                            field,
                            value,
                            limit,
                        })
                    }
                };
                field("minutes", minutes, 60)?;
                field("seconds", seconds, 60)?;
                field("frames", frames, base)?;
                let total_minutes = hours * 60 + minutes;
                let mut count = (total_minutes * 60 + seconds) * base + frames;
                if drop_frame {
                    let dropped = rate.drop_frames().ok_or(TimeError::DropFrameRate)?;
                    if seconds == 0 && minutes % 10 != 0 && frames < dropped {
                        return Err(TimeError::DroppedFrame);
                    }
                    count -= dropped * (total_minutes - total_minutes / 10);
                }
                Ok(rate.frame_time(count))
            }
        }
    }
}

impl fmt::Display for TimeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            TimeValue::Seconds(r) => write!(f, "{r}s"),
            TimeValue::Frames(n) => write!(f, "{n}f"),
            TimeValue::Timecode {
                hours,
                minutes,
                seconds,
                frames,
                drop_frame,
            } => {
                let sep = if drop_frame { ';' } else { ':' };
                write!(f, "{hours:02}:{minutes:02}:{seconds:02}{sep}{frames:02}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(n: i128, d: i128) -> Rational {
        Rational::new(n, d).unwrap()
    }

    fn rate(s: &str) -> Option<FrameRate> {
        Some(FrameRate::parse(s).unwrap())
    }

    fn secs(value: &str, fps: &str) -> Rational {
        TimeValue::parse(value).unwrap().resolve(rate(fps)).unwrap()
    }

    #[test]
    fn rationals_reduce_and_compare() {
        assert_eq!(r(2, 4), r(1, 2));
        assert_eq!(r(1, -2), r(-1, 2));
        assert!(r(1, 3) < r(1, 2));
        assert_eq!(r(1, 2) + r(1, 3), r(5, 6));
        assert_eq!(r(1, 2) - r(1, 3), r(1, 6));
        assert_eq!(r(2, 3) * r(3, 4), r(1, 2));
        assert_eq!(r(1, 2).checked_div(r(1, 4)), Some(r(2, 1)));
        assert_eq!(r(1, 2).checked_div(Rational::ZERO), None);
        assert_eq!(r(-1, 2).floor(), -1);
        assert_eq!(r(7, 2).to_string(), "7/2");
        assert_eq!(r(4, 2).to_string(), "2");
    }

    #[test]
    fn parses_the_four_forms() {
        assert_eq!(TimeValue::parse("12.5s"), Ok(TimeValue::Seconds(r(25, 2))));
        assert_eq!(TimeValue::parse("4s"), Ok(TimeValue::Seconds(r(4, 1))));
        assert_eq!(
            TimeValue::parse("12012/1001s"),
            Ok(TimeValue::Seconds(r(12, 1)))
        );
        assert_eq!(TimeValue::parse("300f"), Ok(TimeValue::Frames(300)));
        assert_eq!(
            TimeValue::parse("00:00:12:15"),
            Ok(TimeValue::Timecode {
                hours: 0,
                minutes: 0,
                seconds: 12,
                frames: 15,
                drop_frame: false
            })
        );
        assert!(matches!(
            TimeValue::parse("00:01:00;02"),
            Ok(TimeValue::Timecode {
                drop_frame: true,
                ..
            })
        ));
    }

    #[test]
    fn rejects_malformed_values() {
        for bad in [
            "",
            "12",
            "12.s",
            ".5s",
            "-1s",
            "1/0s",
            "1.5f",
            "12:00",
            "00:00:00:00:00",
            "1e3s",
            "abc",
            "00:00;00:00",
        ] {
            assert!(TimeValue::parse(bad).is_err(), "{bad:?} should not parse");
        }
        assert!(matches!(
            TimeValue::parse("99999999999999s"),
            Err(TimeError::OutOfRange(_))
        ));
    }

    #[test]
    fn frames_resolve_exactly_at_ntsc_rates() {
        assert_eq!(secs("12f", "24000/1001"), r(1001, 2000));
        assert_eq!(secs("24000f", "24000/1001"), r(1001, 1));
        assert_eq!(secs("50f", "25"), r(2, 1));
    }

    #[test]
    fn timecode_counts_frames_at_the_integer_timebase() {
        // One second of timecode at 23.976 is 24 frames, which is 1.001 s.
        assert_eq!(secs("00:00:01:00", "24000/1001"), r(1001, 1000));
        assert_eq!(secs("00:00:12:15", "25"), r(63, 5));
        assert_eq!(secs("01:00:00:00", "25"), r(3600, 1));
    }

    #[test]
    fn drop_frame_skips_two_frame_numbers_a_minute() {
        let fps = FrameRate::parse("30000/1001").unwrap();
        let frame = |tc: &str| {
            let t = TimeValue::parse(tc).unwrap().resolve(Some(fps)).unwrap();
            t.checked_div(fps.frame_time(1)).unwrap()
        };
        assert_eq!(frame("00:00:59;29"), r(1799, 1));
        assert_eq!(frame("00:01:00;02"), r(1800, 1));
        assert_eq!(frame("00:10:00;00"), r(17982, 1));
        assert_eq!(frame("01:00:00;00"), r(107892, 1));
        // One hour of drop-frame timecode is within 4 ms of one real hour.
        let hour = secs("01:00:00;00", "30000/1001");
        assert!(hour < r(3600, 1) && r(3600, 1) - hour < r(4, 1000));
    }

    #[test]
    fn timecode_errors() {
        let resolve = |tc: &str, fps: &str| TimeValue::parse(tc).unwrap().resolve(rate(fps));
        assert_eq!(
            resolve("00:01:00;00", "30000/1001"),
            Err(TimeError::DroppedFrame)
        );
        assert_eq!(resolve("00:00:01;00", "25"), Err(TimeError::DropFrameRate));
        assert!(matches!(
            resolve("00:00:00:24", "24000/1001"),
            Err(TimeError::TimecodeField {
                field: "frames",
                ..
            })
        ));
        assert!(matches!(
            resolve("00:60:00:00", "25"),
            Err(TimeError::TimecodeField {
                field: "minutes",
                ..
            })
        ));
        assert_eq!(
            TimeValue::parse("12f").unwrap().resolve(None),
            Err(TimeError::NeedsFrameRate)
        );
        assert_eq!(TimeValue::parse("2s").unwrap().resolve(None), Ok(r(2, 1)));
    }

    #[test]
    fn frame_rates() {
        assert_eq!(FrameRate::parse("25").unwrap().timebase(), 25);
        assert_eq!(FrameRate::parse("24000/1001").unwrap().timebase(), 24);
        assert_eq!(FrameRate::parse("60000/1001").unwrap().timebase(), 60);
        assert_eq!(
            FrameRate::parse("48000/2002").unwrap().to_string(),
            "24000/1001"
        );
        for bad in ["", "0", "25/0", "23.976", "-25", "a/b"] {
            assert!(FrameRate::parse(bad).is_err(), "{bad:?} should not parse");
        }
    }
}
