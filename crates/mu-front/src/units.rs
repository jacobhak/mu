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

#[cfg(test)]
mod tests {
    use super::*;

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
