//! Counts as a person reads them.

/// omp's `formatNumber`: `999`, `1.5K`, `25K`, `1M`, `1.5B`.
pub fn format_number(n: u64) -> String {
    let trim1 = |v: f64, unit: &str| {
        let s = format!("{v:.1}");
        format!("{}{unit}", s.strip_suffix(".0").unwrap_or(&s))
    };
    // The unit is chosen after rounding: 999_600 is "1M", not "1000K".
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => trim1(n as f64 / 1e3, "K"),
        10_000..1_000_000 => match (n as f64 / 1e3).round() as u64 {
            1000 => "1M".into(),
            k => format!("{k}K"),
        },
        1_000_000..10_000_000 => trim1(n as f64 / 1e6, "M"),
        10_000_000..1_000_000_000 => match (n as f64 / 1e6).round() as u64 {
            1000 => "1B".into(),
            m => format!("{m}M"),
        },
        1_000_000_000..10_000_000_000 => trim1(n as f64 / 1e9, "B"),
        _ => format!("{}B", (n as f64 / 1e9).round() as u64),
    }
}

/// A size in binary units: `512 B`, `12 KB`, `3.4 MB`.
pub fn format_size(n: u64) -> String {
    const KB: u64 = 1024;
    match n {
        0..KB => format!("{n} B"),
        KB..=0xF_FFFF => format!("{} KB", (n + KB / 2) / KB),
        _ => format!("{:.1} MB", n as f64 / (KB * KB) as f64),
    }
}

/// A time span: `38s`, `4m 12s`, `1h 2m`.
pub fn format_span(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

/// A byte count as a person reads it: `16 B`, `1.2 KB`, `3.4 MB`.
pub fn format_bytes(n: u64) -> String {
    let trim1 = |v: f64, unit: &str| {
        let s = format!("{v:.1}");
        format!("{} {unit}", s.strip_suffix(".0").unwrap_or(&s))
    };
    match n {
        0..1_000 => format!("{n} B"),
        1_000..1_000_000 => trim1(n as f64 / 1e3, "KB"),
        1_000_000..1_000_000_000 => trim1(n as f64 / 1e6, "MB"),
        _ => trim1(n as f64 / 1e9, "GB"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_read_in_the_largest_unit() {
        assert_eq!(format_bytes(16), "16 B");
        assert_eq!(format_bytes(1_234), "1.2 KB");
        assert_eq!(format_bytes(2_000), "2 KB");
        assert_eq!(format_bytes(3_400_000), "3.4 MB");
    }

    #[test]
    fn units_are_chosen_after_rounding() {
        assert_eq!(format_number(999), "999");
        assert_eq!(format_number(1_000_000), "1M");
        assert_eq!(format_number(999_600), "1M");
        assert_eq!(format_number(999_400), "999K");
        assert_eq!(format_number(999_600_000), "1B");
        assert_eq!(format_number(999_400_000), "999M");
        assert_eq!(format_number(200_000), "200K");
        assert_eq!(format_number(1_500), "1.5K");
        assert_eq!(format_number(1_500_000_000), "1.5B");
    }
}
