/// Now, in UTC with millisecond precision (`2026-11-04T10:00:00.000Z`), as session and plan files record it.
pub fn iso_ms() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Now, in UTC to the second (`2026-11-04T10:00:00Z`), as credential entries record when they were added.
pub fn now() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}
