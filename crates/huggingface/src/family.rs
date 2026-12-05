//! Hub search-result row presentation.
//!
//! Mirrors the Windows `HubModelItemViewModel` / `HubRowPresentation`: split a
//! repo id into its short display name and author, compact the Hub counters
//! (`1.2M downloads`), and render a coarse relative age (`updated 2 months
//! ago`). Pure — the clock is passed in — so the formatting is unit-testable.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::HubSearchResult;

/// Splits `org/repo-GGUF` into `("org", "repo-GGUF")`.
///
/// The Windows view-model splits on the *last* slash, so a nested namespace
/// keeps its full prefix as the author. A bare id has an empty author.
pub fn split_repo_id(repo_id: &str) -> (&str, &str) {
    match repo_id.rfind('/') {
        Some(index) => (&repo_id[..index], &repo_id[index + 1..]),
        None => ("", repo_id),
    }
}

/// The short display name (the part after the last `/`).
pub fn display_name(repo_id: &str) -> &str {
    split_repo_id(repo_id).1
}

/// The author/org prefix (everything before the last `/`).
pub fn author(repo_id: &str) -> &str {
    split_repo_id(repo_id).0
}

/// The current Unix time in seconds, for [`format_age`]/[`meta_text`].
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// Compact Hub counter: `999`, `1K`, `1.2K`, `12K`, `1.2M`, `1.2B`.
///
/// Decimal units, one fractional digit below ten and whole numbers at and
/// above — the Windows `HubRowPresentation.FormatCount` style.
pub fn format_count(count: i64) -> String {
    if count < 0 {
        return count.to_string();
    }
    if count >= 1_000_000_000 {
        return format!("{}B", one_decimal(count as f64 / 1_000_000_000.0));
    }
    if count >= 1_000_000 {
        return format!("{}M", one_decimal(count as f64 / 1_000_000.0));
    }
    if count >= 10_000 {
        return format!("{}K", ((count as f64) / 1_000.0).round() as i64);
    }
    if count >= 1_000 {
        return format!("{}K", one_decimal(count as f64 / 1_000.0));
    }
    count.to_string()
}

/// Rounds to one decimal, dropping a trailing `.0` (`1.0` → `1`, `1.25` →
/// `1.3`) — .NET's `0.#` format.
fn one_decimal(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if (rounded.fract()).abs() < f64::EPSILON {
        format!("{rounded:.0}")
    } else {
        format!("{rounded:.1}")
    }
}

/// Coarse relative age for the metadata line: `just now`, `42 minutes ago`,
/// `3 hours ago`, `2 days ago`, `5 weeks ago`, `3 months ago`, `2 years ago`.
///
/// A future timestamp clamps to `just now`; an absent or unparsable one yields
/// `None` so the metadata part drops out entirely.
pub fn format_age(last_modified: Option<&str>, now_unix: i64) -> Option<String> {
    let then = parse_rfc3339_unix(last_modified?)?;
    let delta = now_unix - then;
    if delta < 60 {
        return Some("just now".to_string());
    }
    if delta < 3_600 {
        return Some(age(delta / 60, "minute"));
    }
    if delta < 86_400 {
        return Some(age(delta / 3_600, "hour"));
    }
    let days = delta / 86_400;
    if days < 7 {
        return Some(age(days, "day"));
    }
    if days < 30 {
        return Some(age(days / 7, "week"));
    }
    if days < 365 {
        return Some(age(days / 30, "month"));
    }
    Some(age(days / 365, "year"))
}

fn age(count: i64, unit: &str) -> String {
    let count = count.max(1);
    if count == 1 {
        format!("1 {unit} ago")
    } else {
        format!("{count} {unit}s ago")
    }
}

/// Parses the Hub's ISO-8601 timestamp (`2025-05-16T19:08:30.000Z`) into Unix
/// seconds. Only the date and wall-clock seconds matter for a coarse age, so
/// fractional seconds and a `Z`/numeric offset are accepted but the offset is
/// not applied (the Hub always sends UTC).
pub fn parse_rfc3339_unix(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' && bytes[10] != b' ' {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i64 = value.get(0..4)?.parse().ok()?;
    let month: i64 = value.get(5..7)?.parse().ok()?;
    let day: i64 = value.get(8..10)?.parse().ok()?;
    let hour: i64 = value.get(11..13)?.parse().ok()?;
    let minute: i64 = value.get(14..16)?.parse().ok()?;
    let second: i64 = value.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Days since the Unix epoch for a proleptic Gregorian date (Howard Hinnant's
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

/// The gray metadata line under a Hub result: `author · 1.2M downloads · 312
/// likes · updated 2 months ago`, omitting each unknown part.
pub fn meta_text(result: &HubSearchResult, now_unix: i64) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(4);
    let author = author(&result.id);
    if !author.is_empty() {
        parts.push(author.to_string());
    }
    if result.downloads > 0 {
        parts.push(format!("{} downloads", format_count(result.downloads)));
    }
    if result.likes > 0 {
        parts.push(format!("{} likes", format_count(result.likes)));
    }
    if let Some(age) = format_age(result.last_modified.as_deref(), now_unix) {
        parts.push(format!("updated {age}"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(
        id: &str,
        downloads: i64,
        likes: i64,
        last_modified: Option<&str>,
    ) -> HubSearchResult {
        HubSearchResult {
            id: id.to_string(),
            downloads,
            likes,
            last_modified: last_modified.map(str::to_string),
        }
    }

    #[test]
    fn repo_ids_split_on_the_last_slash() {
        assert_eq!(
            split_repo_id("ggml-org/gemma-3-4b-it-GGUF"),
            ("ggml-org", "gemma-3-4b-it-GGUF")
        );
        assert_eq!(split_repo_id("org/nested/repo"), ("org/nested", "repo"));
        assert_eq!(split_repo_id("bare-repo"), ("", "bare-repo"));
        assert_eq!(
            display_name("unsloth/Inkling-2-Mini-GGUF"),
            "Inkling-2-Mini-GGUF"
        );
        assert_eq!(author("unsloth/Inkling-2-Mini-GGUF"), "unsloth");
    }

    #[test]
    fn counts_use_decimal_units_like_the_catalog() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (1_023, "1K"),
            (1_234, "1.2K"),
            (1_499, "1.5K"),
            (9_999, "10K"),
            (10_000, "10K"),
            (12_345, "12K"),
            (1_000_000, "1M"),
            (1_234_567, "1.2M"),
            (12_345_678, "12.3M"),
            (1_000_000_000, "1B"),
            (1_500_000_000, "1.5B"),
            (-5, "-5"),
        ];
        for (count, expected) in cases {
            assert_eq!(format_count(count), expected, "{count}");
        }
    }

    #[test]
    fn ages_use_coarse_buckets_and_sane_plurals() {
        // 2026-06-15T12:00:00Z
        let now = 1_781_524_800;
        let cases = [
            (0, "just now"),
            (-30, "just now"),
            (30, "just now"),
            (60, "1 minute ago"),
            (300, "5 minutes ago"),
            (3_540, "59 minutes ago"),
            (3_600, "1 hour ago"),
            (18_000, "5 hours ago"),
            (86_400, "1 day ago"),
            (3 * 86_400, "3 days ago"),
            (7 * 86_400, "1 week ago"),
            (13 * 86_400, "1 week ago"),
            (14 * 86_400, "2 weeks ago"),
            (30 * 86_400, "1 month ago"),
            (95 * 86_400, "3 months ago"),
            (365 * 86_400, "1 year ago"),
            (800 * 86_400, "2 years ago"),
        ];
        for (age_seconds, expected) in cases {
            let stamp = format_timestamp(now - age_seconds);
            assert_eq!(
                format_age(Some(&stamp), now).as_deref(),
                Some(expected),
                "{age_seconds}s"
            );
        }
        assert_eq!(format_age(None, now), None);
        assert_eq!(format_age(Some("not a date"), now), None);
    }

    #[test]
    fn metadata_line_omits_unknown_parts() {
        let now = 1_781_524_800;
        let full = result(
            "ggml-org/gemma-3-4b-it-GGUF",
            1_234_567,
            312,
            Some("2026-04-16T12:00:00Z"),
        );
        assert_eq!(
            meta_text(&full, now),
            "ggml-org · 1.2M downloads · 312 likes · updated 2 months ago"
        );

        let sparse = result("org/repo", 999, 0, None);
        assert_eq!(meta_text(&sparse, now), "org · 999 downloads");

        let bare = result("repo", 0, 0, None);
        assert_eq!(meta_text(&bare, now), "");
    }

    /// Formats a Unix second as `YYYY-MM-DDTHH:MM:SSZ` for the age tests.
    fn format_timestamp(unix: i64) -> String {
        let days = unix.div_euclid(86_400);
        let seconds = unix.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let hour = seconds / 3_600;
        let minute = (seconds % 3_600) / 60;
        let second = seconds % 60;
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    }

    /// Inverse of [`days_from_civil`] for the test formatter.
    fn civil_from_days(days: i64) -> (i64, i64, i64) {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let day_of_era = z - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let year = year_of_era + era * 400;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_prime = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
        let month = if month_prime < 10 {
            month_prime + 3
        } else {
            month_prime - 9
        };
        let year = if month <= 2 { year + 1 } else { year };
        (year, month, day)
    }
}
