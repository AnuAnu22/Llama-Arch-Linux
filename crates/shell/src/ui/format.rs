//! Pure presentation helpers: friendly quant names, size/count/age text,
//! and parameter-size labels — mirroring the Windows app's presentation-only
//! statics (`QuantizationPresentation`, `HubRowPresentation`,
//! `ModelFamilyViewModel`).

/// The friendly, provider-neutral quality tier for a raw quant label; unknown
/// labels are returned unchanged so a new quant never renders as a blank row.
pub fn friendly_quant(quant: Option<&str>) -> String {
    let Some(quant) = quant.map(str::trim).filter(|quant| !quant.is_empty()) else {
        return String::new();
    };

    if quant.to_ascii_uppercase().starts_with("IQ") {
        return "Compact".to_string();
    }
    if quant.to_ascii_lowercase().starts_with("mxfp") {
        return "Balanced".to_string();
    }
    let upper = quant.to_ascii_uppercase();
    if upper.len() >= 2
        && upper.starts_with('Q')
        && upper[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    {
        match upper.as_bytes()[1] {
            b'2' | b'3' => return "Compact".to_string(),
            b'4' => return "Balanced".to_string(),
            b'5' | b'6' | b'8' => return "Higher quality".to_string(),
            _ => {}
        }
    }
    if upper.starts_with("F16") || upper.starts_with("BF16") || upper.starts_with("F32") {
        return "Higher quality".to_string();
    }
    quant.to_string()
}

/// Formats a byte count with decimal units: whole KB/MB, one fractional digit
/// at GB/TB — matching the Windows app's `FormatBytes` (and therefore the
/// catalog's pre-formatted size strings).
pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000_000 {
        format!("{} TB", one_decimal(bytes as f64 / 1_000_000_000_000.0))
    } else if bytes >= 1_000_000_000 {
        format!("{} GB", one_decimal(bytes as f64 / 1_000_000_000.0))
    } else if bytes >= 1_000_000 {
        format!("{} MB", (bytes as f64 / 1_000_000.0).round() as i64)
    } else if bytes >= 1_000 {
        format!("{} KB", (bytes as f64 / 1_000.0).round() as i64)
    } else {
        format!("{bytes} B")
    }
}

/// One fractional digit, dropping a trailing `.0` (the C# `0.#` pattern).
fn one_decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    match text.strip_suffix(".0") {
        Some(whole) => whole.to_string(),
        None => text,
    }
}

/// Compact counter, e.g. 999 → "999", 1234 → "1.2K", 12345 → "12K",
/// 1234567 → "1.2M" — decimal units, one fractional digit below 10 and whole
/// numbers at and above, matching the Windows `HubRowPresentation.FormatCount`.
pub fn format_count(count: i64) -> String {
    if count >= 1_000_000_000 {
        format!("{}B", one_decimal(count as f64 / 1_000_000_000.0))
    } else if count >= 1_000_000 {
        format!("{}M", one_decimal(count as f64 / 1_000_000.0))
    } else if count >= 10_000 {
        format!("{:.0}K", count as f64 / 1_000.0)
    } else if count >= 1_000 {
        format!("{}K", one_decimal(count as f64 / 1_000.0))
    } else {
        count.to_string()
    }
}

/// Relative repo age for a Hub row's metadata line, or `None` when unknown.
/// Accepts Unix seconds or an RFC 3339 timestamp (the Hub sends ISO-8601).
pub fn format_age(last_modified: Option<&str>, now_unix_seconds: i64) -> Option<String> {
    let modified = parse_timestamp(last_modified?)?;
    let delta = now_unix_seconds.saturating_sub(modified);
    if delta < 60 {
        return Some("just now".to_string());
    }
    let (count, unit) = if delta < 3_600 {
        (delta.max(1) / 60, "minute")
    } else if delta < 86_400 {
        (delta.max(1) / 3_600, "hour")
    } else if delta < 7 * 86_400 {
        (delta.max(1) / 86_400, "day")
    } else if delta < 30 * 86_400 {
        (delta.max(1) / (7 * 86_400), "week")
    } else if delta < 365 * 86_400 {
        (delta.max(1) / (30 * 86_400), "month")
    } else {
        (delta.max(1) / (365 * 86_400), "year")
    };
    Some(if count == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{count} {unit}s ago")
    })
}

/// Parses Unix seconds or the `YYYY-MM-DDTHH:MM:SS[.fff]Z` form the Hub sends.
fn parse_timestamp(value: &str) -> Option<i64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<i64>() {
        return Some(seconds);
    }
    let (date, rest) = value.split_once('T')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: i64 = date_parts.next()?.parse().ok()?;
    let day: i64 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() {
        return None;
    }
    let rest = rest.trim_end_matches('Z');
    let rest = rest.split('.').next().unwrap_or(rest);
    let mut time_parts = rest.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if time_parts.next().is_some() {
        return None;
    }
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Joins a family's parameter-size labels with " · ", keeping at most five and
/// appending " · …" when more exist.
pub fn parameter_sizes_text(sizes: &[String]) -> String {
    let labels: Vec<&str> = sizes
        .iter()
        .map(String::as_str)
        .filter(|label| !label.trim().is_empty())
        .take(5)
        .collect();
    let text = labels.join(" · ");
    if sizes.len() > labels.len() {
        format!("{text} · …")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friendly_quant_maps_legacy_and_known_tags() {
        assert_eq!(friendly_quant(Some("Q4_K_M")), "Balanced");
        assert_eq!(friendly_quant(Some("Q2_K")), "Compact");
        assert_eq!(friendly_quant(Some("Q8_0")), "Higher quality");
        assert_eq!(friendly_quant(Some("F16")), "Higher quality");
        assert_eq!(friendly_quant(Some("mxfp4")), "Balanced");
        assert_eq!(friendly_quant(Some("IQ2_XXS")), "Compact");
        assert_eq!(friendly_quant(Some("unknown-thing")), "unknown-thing");
        assert_eq!(friendly_quant(None), "");
    }

    #[test]
    fn format_size_matches_decimal_unit_boundaries() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1_000), "1 KB");
        assert_eq!(format_size(1_500), "2 KB");
        assert_eq!(format_size(1_000_000), "1 MB");
        assert_eq!(format_size(999_999_999), "1000 MB");
        assert_eq!(format_size(1_000_000_000), "1 GB");
        assert_eq!(format_size(2_526_080_992), "2.5 GB");
        assert_eq!(format_size(12_109_566_560), "12.1 GB");
        assert_eq!(format_size(1_500_000_000_000), "1.5 TB");
        // Catalog size strings (llama.app/v1/catalog.json) must agree.
        assert_eq!(format_size(241_410_624), "241 MB");
        assert_eq!(format_size(811_843_488), "812 MB");
        assert_eq!(format_size(5_524_862_368), "5.5 GB");
        assert_eq!(format_size(19_563_570_240), "19.6 GB");
    }

    #[test]
    fn format_count_uses_decimal_units() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1K");
        assert_eq!(format_count(1_023), "1K");
        assert_eq!(format_count(1_234), "1.2K");
        assert_eq!(format_count(9_999), "10K");
        assert_eq!(format_count(10_000), "10K");
        assert_eq!(format_count(12_345), "12K");
        assert_eq!(format_count(1_499), "1.5K");
        assert_eq!(format_count(1_000_000), "1M");
        assert_eq!(format_count(1_234_567), "1.2M");
        assert_eq!(format_count(12_345_678), "12.3M");
        assert_eq!(format_count(1_000_000_000), "1B");
        assert_eq!(format_count(1_500_000_000), "1.5B");
    }

    #[test]
    fn format_age_buckets_round_down_with_sane_plurals() {
        let now = 1_800_000_000_i64;
        let cases: &[(i64, &str)] = &[
            (0, "just now"),
            (-30, "just now"),
            (30, "just now"),
            (60, "1 minute ago"),
            (5 * 60, "5 minutes ago"),
            (59 * 60, "59 minutes ago"),
            (60 * 60, "1 hour ago"),
            (5 * 3600, "5 hours ago"),
            (23 * 3600, "23 hours ago"),
            (24 * 3600, "1 day ago"),
            (3 * 86400, "3 days ago"),
            (6 * 86400, "6 days ago"),
            (7 * 86400, "1 week ago"),
            (13 * 86400, "1 week ago"),
            (14 * 86400, "2 weeks ago"),
            (29 * 86400, "4 weeks ago"),
            (30 * 86400, "1 month ago"),
            (45 * 86400, "1 month ago"),
            (95 * 86400, "3 months ago"),
            (364 * 86400, "12 months ago"),
            (365 * 86400, "1 year ago"),
            (800 * 86400, "2 years ago"),
        ];
        for (age, expected) in cases {
            let modified = now - age;
            assert_eq!(
                format_age(Some(&modified.to_string()), now).as_deref(),
                Some(*expected),
                "age {age}"
            );
        }
        assert_eq!(format_age(None, now), None);
        assert_eq!(format_age(Some("not a date"), now), None);
    }

    #[test]
    fn format_age_parses_iso_timestamps() {
        // 2026-12-01T00:00:00Z == 1,796,083,200.
        assert_eq!(
            format_age(Some("2026-12-01T00:00:00.000Z"), 1_796_083_200 + 300).as_deref(),
            Some("5 minutes ago")
        );
        assert_eq!(
            format_age(Some("2026-12-01T00:00:00Z"), 1_796_083_200).as_deref(),
            Some("just now")
        );
    }

    #[test]
    fn parameter_sizes_join_and_cap() {
        assert_eq!(
            parameter_sizes_text(&[
                "270M".into(),
                "1B".into(),
                "4B".into(),
                "12B".into(),
                "27B".into()
            ]),
            "270M · 1B · 4B · 12B · 27B"
        );
        assert_eq!(
            parameter_sizes_text(&[
                "270M".into(),
                "1B".into(),
                "4B".into(),
                "12B".into(),
                "27B".into(),
                "128B".into()
            ]),
            "270M · 1B · 4B · 12B · 27B · …"
        );
        assert_eq!(parameter_sizes_text(&[]), "");
    }
}
