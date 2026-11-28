/// How long ago `t` was, in words for the session picker.
pub fn ago(t: std::time::SystemTime) -> String {
    let s = t.elapsed().map_or(0, |d| d.as_secs());
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn ages_read_in_the_largest_unit() {
        let at = |s| SystemTime::now() - Duration::from_secs(s);
        assert_eq!(ago(at(5)), "just now");
        assert_eq!(ago(at(120)), "2m ago");
        assert_eq!(ago(at(7300)), "2h ago");
        assert_eq!(ago(at(200_000)), "2d ago");
    }
}
