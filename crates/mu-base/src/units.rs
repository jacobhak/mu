//! Counts and time spans as a person reads them.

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

/// A time span: `38s`, `4m 12s`, `1h 2m`.
pub fn format_span(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}
