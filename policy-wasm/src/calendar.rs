//! Exact Gregorian calendar and publication timestamp policy.
use regex::Regex;
use std::error::Error;

fn civil_days(y: i64, m: i64, d: i64) -> Result<i64, Box<dyn Error>> {
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) {
        return Err("invalid publication calendar fields".into());
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days_in_month = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=days_in_month[usize::try_from(m - 1)?]).contains(&d) {
        return Err("invalid publication calendar date".into());
    }

    // Howard Hinnant's civil-to-days Gregorian calendar conversion.
    let year = y - i64::from(m <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let adjusted_month = m + if m > 2 { -3 } else { 9 };
    let day_of_year = (153 * adjusted_month + 2) / 5 + d - 1;
    let year_day = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days_since_epoch = era * 146_097 + year_day - 719_468;

    Ok(days_since_epoch)
}

fn decimal(capture: &regex::Captures<'_>, index: usize) -> Result<i64, Box<dyn Error>> {
    Ok(capture
        .get(index)
        .ok_or("missing timestamp field")?
        .as_str()
        .parse()?)
}

/// Convert an exact RFC3339 timestamp to the *earliest safe integral ms*.
/// Round sub-millisecond publication fractions upward to never release early.
///
/// # Errors
/// Invalid or out-of-range calendar, clock or timezone fields.
pub fn timestamp_ms(input: &str) -> Result<i64, Box<dyn Error>> {
    let pattern = Regex::new(
        r"^([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]{1,9}))?(Z|[+-][0-9]{2}:[0-9]{2})$",
    )?;
    let caps = pattern
        .captures(input)
        .ok_or("invalid RFC3339 publication timestamp")?;
    let y = decimal(&caps, 1)?;
    let m = decimal(&caps, 2)?;
    let d = decimal(&caps, 3)?;
    let hour = decimal(&caps, 4)?;
    let minute = decimal(&caps, 5)?;
    let second = decimal(&caps, 6)?;
    let days_since_epoch = civil_days(y, m, d)?;
    if hour > 23 || minute > 59 || second > 59 {
        return Err("invalid publication clock fields".into());
    }
    let offset = caps.get(8).ok_or("missing timezone offset")?.as_str();
    let offset_seconds = if offset == "Z" {
        0
    } else {
        let offset_hours: i64 = offset[1..3].parse()?;
        let offset_minutes: i64 = offset[4..6].parse()?;
        if offset_hours > 23 || offset_minutes > 59 {
            return Err("invalid publication timezone offset".into());
        }
        let seconds = offset_hours * 3600 + offset_minutes * 60;
        if offset.starts_with('-') {
            -seconds
        } else {
            seconds
        }
    };
    let seconds = days_since_epoch * 86_400 + hour * 3_600 + minute * 60 + second - offset_seconds;
    let ms = if let Some(fraction) = caps.get(7) {
        let digits = fraction.as_str();
        let whole: i64 = digits[..digits.len().min(3)].parse()?;
        let mut milli = whole * 10_i64.pow(3 - u32::try_from(digits.len().min(3))?);
        if digits.len() > 3 && digits[3..].bytes().any(|b| b != b'0') {
            milli += 1;
        }
        milli
    } else {
        0
    };
    seconds
        .checked_mul(1000)
        .and_then(|t| t.checked_add(ms))
        .ok_or_else(|| "publication timestamp out of supported range".into())
}

/// Convert an ISO date to UTC midnight in milliseconds.
///
/// # Errors
/// Invalid Gregorian calendar date.
pub fn date_ms(date: &str) -> Result<i64, Box<dyn Error>> {
    let pattern = Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})$")?;
    let caps = pattern.captures(date).ok_or("invalid ISO calendar date")?;
    Ok(civil_days(decimal(&caps, 1)?, decimal(&caps, 2)?, decimal(&caps, 3)?)? * 86_400_000)
}

/// Canonical IMF-fixdate Last-Modified header, including the weekday.
///
/// # Errors
/// Invalid header, calendar, clock or inconsistent weekday.
pub fn http_date_ms(date: &str) -> Result<i64, Box<dyn Error>> {
    let pattern = Regex::new(
        r"^(Mon|Tue|Wed|Thu|Fri|Sat|Sun), ([0-9]{2}) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) ([0-9]{4}) ([0-9]{2}):([0-9]{2}):([0-9]{2}) GMT$",
    )?;
    let caps = pattern
        .captures(date)
        .ok_or("invalid HTTP publication timestamp")?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|name| *name == &caps[3])
    .ok_or("invalid publication month")?;
    let days = civil_days(
        decimal(&caps, 4)?,
        i64::try_from(month)? + 1,
        decimal(&caps, 2)?,
    )?;
    let weekday = usize::try_from((days + 3).rem_euclid(7))?;
    if ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][weekday] != &caps[1] {
        return Err("publication weekday does not match date".into());
    }
    let hour = decimal(&caps, 5)?;
    let minute = decimal(&caps, 6)?;
    let second = decimal(&caps, 7)?;
    if hour > 23 || minute > 59 || second > 59 {
        return Err("invalid publication clock fields".into());
    }
    Ok((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000)
}
