use chrono::{Local, TimeZone};

use std::sync::atomic::{AtomicU8, Ordering};

/// How dates are written everywhere (lists, Properties, status bar). Set from Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateStyle {
    /// 2026-12-09 08:36 (sorts as text, the default)
    Iso,
    /// 09.12.2026. 08:36 (Serbia, Croatia, Germany …)
    DayMonth,
    /// 09/12/2026 08:36 (UK, France …)
    DayMonthSlash,
    /// 12/09/2026 8:36 AM (US)
    MonthDay,
}

impl DateStyle {
    pub const ALL: [(DateStyle, &'static str); 4] = [
        (DateStyle::Iso, ""),
        (DateStyle::DayMonth, "dmy"),
        (DateStyle::DayMonthSlash, "dmy-slash"),
        (DateStyle::MonthDay, "mdy"),
    ];
    pub fn from_id(id: &str) -> DateStyle {
        Self::ALL
            .iter()
            .find(|(_, i)| *i == id)
            .map_or(DateStyle::Iso, |(d, _)| *d)
    }
    pub fn id(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(d, _)| *d == self)
            .map_or("", |(_, i)| i)
    }
    fn pattern(self) -> &'static str {
        match self {
            DateStyle::Iso => "%Y-%m-%d %H:%M",
            DateStyle::DayMonth => "%d.%m.%Y. %H:%M",
            DateStyle::DayMonthSlash => "%d/%m/%Y %H:%M",
            DateStyle::MonthDay => "%m/%d/%Y %-I:%M %p",
        }
    }
}

/// Which units sizes are written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeUnits {
    /// 1.5 MiB (1024, the default)
    Binary,
    /// 1.6 MB (1000, like GNOME / macOS)
    Decimal,
    /// 1.5 MB counted by 1024 (like Windows)
    Windows,
}

impl SizeUnits {
    pub const ALL: [(SizeUnits, &'static str); 3] = [
        (SizeUnits::Binary, ""),
        (SizeUnits::Decimal, "decimal"),
        (SizeUnits::Windows, "windows"),
    ];
    pub fn from_id(id: &str) -> SizeUnits {
        Self::ALL
            .iter()
            .find(|(_, i)| *i == id)
            .map_or(SizeUnits::Binary, |(u, _)| *u)
    }
    pub fn id(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(u, _)| *u == self)
            .map_or("", |(_, i)| i)
    }
}

static DATE_STYLE: AtomicU8 = AtomicU8::new(0);
static SIZE_UNITS: AtomicU8 = AtomicU8::new(0);

pub fn set_date_style(d: DateStyle) {
    DATE_STYLE.store(
        DateStyle::ALL
            .iter()
            .position(|(x, _)| *x == d)
            .unwrap_or(0) as u8,
        Ordering::Relaxed,
    );
}
pub fn date_style() -> DateStyle {
    DateStyle::ALL
        .get(DATE_STYLE.load(Ordering::Relaxed) as usize)
        .map_or(DateStyle::Iso, |(d, _)| *d)
}
pub fn set_size_units(u: SizeUnits) {
    SIZE_UNITS.store(
        SizeUnits::ALL
            .iter()
            .position(|(x, _)| *x == u)
            .unwrap_or(0) as u8,
        Ordering::Relaxed,
    );
}
pub fn size_units() -> SizeUnits {
    SizeUnits::ALL
        .get(SIZE_UNITS.load(Ordering::Relaxed) as usize)
        .map_or(SizeUnits::Binary, |(u, _)| *u)
}

/// "1.5 MiB" style size (or MB, see [`SizeUnits`]).
pub fn format_size(bytes: u64) -> String {
    format_size_in(bytes, size_units())
}

pub fn format_size_in(bytes: u64, u: SizeUnits) -> String {
    match u {
        SizeUnits::Binary => humansize::format_size(bytes, humansize::BINARY),
        SizeUnits::Decimal => humansize::format_size(bytes, humansize::DECIMAL),
        SizeUnits::Windows => humansize::format_size(bytes, humansize::BINARY).replace("iB", "B"),
    }
}

/// Local "2026-11-19 23:50" (or the chosen [`DateStyle`]) from unix seconds.
pub fn format_date(secs: i64) -> String {
    format_date_in(secs, date_style())
}

pub fn format_date_in(secs: i64, d: DateStyle) -> String {
    match Local.timestamp_opt(secs, 0).single() {
        Some(dt) => dt.format(d.pattern()).to_string(),
        None => String::new(),
    }
}

/// "12,345" with thousands separators.
pub fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_and_size_styles() {
        let t = Local
            .with_ymd_and_hms(2026, 12, 9, 8, 36, 0)
            .unwrap()
            .timestamp();
        assert_eq!(format_date_in(t, DateStyle::Iso), "2026-12-09 08:36");
        assert_eq!(format_date_in(t, DateStyle::DayMonth), "09.12.2026. 08:36");
        assert_eq!(
            format_date_in(t, DateStyle::DayMonthSlash),
            "09/12/2026 08:36"
        );
        assert_eq!(format_date_in(t, DateStyle::MonthDay), "12/09/2026 8:36 AM");
        assert_eq!(format_size_in(1536, SizeUnits::Binary), "1.50 KiB");
        assert_eq!(format_size_in(1536, SizeUnits::Windows), "1.50 KB");
        assert_eq!(format_size_in(1536, SizeUnits::Decimal), "1.54 kB");
        for (d, id) in DateStyle::ALL {
            assert_eq!(DateStyle::from_id(id), d);
        }
        assert_eq!(SizeUnits::from_id("nonsense"), SizeUnits::Binary);
    }

    #[test]
    fn digits() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1000), "1,000");
        assert_eq!(group_digits(1234567), "1,234,567");
    }
}

/// Bytes of `name` that a rename should preselect: everything before the extension
/// (`photo.jpeg` → 5, `backup.tar.gz` → 6, `.bashrc` / folders / no dot → whole name).
pub fn stem_len(name: &str, is_dir: bool) -> usize {
    if is_dir {
        return name.len();
    }
    let lower = name.to_lowercase();
    for double in [
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.lz",
        ".tar.lzma",
    ] {
        if lower.ends_with(double) && name.len() > double.len() {
            return name.len() - double.len();
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => i,
        _ => name.len(),
    }
}

#[cfg(test)]
mod stem_tests {
    use super::stem_len;

    #[test]
    fn extension_is_left_out() {
        assert_eq!(stem_len("photo.jpeg", false), 5);
        assert_eq!(stem_len("backup.tar.gz", false), 6);
        assert_eq!(stem_len("My.Movie.2026.mkv", false), 13);
        assert_eq!(stem_len(".bashrc", false), 7);
        assert_eq!(stem_len("README", false), 6);
        assert_eq!(stem_len("v1.2", true), 4);
        assert_eq!(stem_len("čćž.txt", false), "čćž".len()); // UTF-8 bytes, what Slint wants
    }
}
