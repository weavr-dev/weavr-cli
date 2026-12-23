//! Times as people and scripts read them.

/// Milliseconds since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ` (WR-CODE-16).
pub fn iso8601_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, day_secs) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        day_secs / 3600,
        day_secs % 3600 / 60,
        day_secs % 60
    )
}

/// What [`iso8601_utc`] writes, back as milliseconds; also with a fraction of a second, which is
/// dropped. `None` for anything else.
pub fn ms_of_iso8601(text: &str) -> Option<i64> {
    let three = |part: &str, by: char| -> Option<[i64; 3]> {
        let numbers = part.split(by).map(|n| n.parse::<u16>().ok().map(i64::from));
        numbers.collect::<Option<Vec<i64>>>()?.try_into().ok()
    };
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let [year, month, day] = three(date, '-')?;
    let time = time.split_once('.').map_or(time, |(whole, _)| whole);
    let [hours, minutes, seconds] = three(time, ':')?;
    let real = (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hours < 24
        && minutes < 60
        && seconds <= 60;
    if !real {
        return None;
    }
    // The way back of the same calendar: its years begin in March.
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hours * 3600 + minutes * 60 + seconds) * 1000)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn wr_code_16_times_are_utc_iso8601() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601_utc(951_782_400_000), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601_utc(1_798_761_599_999), "2026-12-31T23:59:59Z");
        assert_eq!(iso8601_utc(1_798_761_600_000), "2027-01-01T00:00:00Z");
    }

    #[test]
    fn a_time_reads_back_as_it_was_written() {
        for days in (0..60_000).step_by(17) {
            let ms = (days * 86_400 + 12_345) * 1000;
            assert_eq!(ms_of_iso8601(&iso8601_utc(ms)), Some(ms));
        }
        let leap = ms_of_iso8601("2000-02-29T00:00:00.987654Z");
        assert_eq!(leap, Some(951_782_400_000));
        for bad in [
            "",
            "2026-12-23",
            "2026-13-01T00:00:00Z",
            "2026-12-23T00:00Z",
            "2026-12-23T24:00:00Z",
            "2026-12-23T00:00:00+03:00",
        ] {
            assert_eq!(ms_of_iso8601(bad), None, "{bad}");
        }
    }
}
