//! Counts as a person reads them.

pub use mu_base::units::{format_number, format_span};

/// A size in binary units: `512 B`, `12 KB`, `3.4 MB`.
pub fn format_size(n: u64) -> String {
    const KB: u64 = 1024;
    match n {
        0..KB => format!("{n} B"),
        KB..=0xF_FFFF => format!("{} KB", (n + KB / 2) / KB),
        _ => format!("{:.1} MB", n as f64 / (KB * KB) as f64),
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
