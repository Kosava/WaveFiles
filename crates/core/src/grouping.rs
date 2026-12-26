//! "Group by date" (Windows Explorer's Downloads view): Today, Yesterday, Earlier this week …
//! and the month groups of the Gallery ("November 2026").
//!
//! A group is identified by a small number (`gid`); groups are shown in ascending `gid`
//! order, which is always newest first.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupBy {
    #[default]
    None,
    /// Today, Yesterday, Earlier this week, Last week, …
    Date,
    /// one group per calendar month (Gallery)
    Month,
}

impl GroupBy {
    fn key(self) -> &'static str {
        match self {
            GroupBy::None => "none",
            GroupBy::Date => "date",
            GroupBy::Month => "month",
        }
    }
    fn from_key(s: &str) -> Option<Self> {
        Some(match s {
            "none" => GroupBy::None,
            "date" => GroupBy::Date,
            "month" => GroupBy::Month,
            _ => return None,
        })
    }
}

const DATE_LABELS: &[&str] = &[
    "In the future",
    "Today",
    "Yesterday",
    "Earlier this week",
    "Last week",
    "Earlier this month",
    "Last month",
    "Earlier this year",
    "A long time ago",
];
/// gid of entries without a usable date
pub const UNKNOWN: u32 = 0x7fff_0000;
const MONTH_BASE: u32 = 10_000 * 12;

fn local_midnight(d: NaiveDate) -> i64 {
    let naive = d.and_hms_opt(0, 0, 0).expect("midnight exists");
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(t) => t.timestamp(),
        chrono::LocalResult::Ambiguous(t, _) => t.timestamp(),
        // a DST gap at midnight (rare): an hour later is close enough for grouping
        chrono::LocalResult::None => Local
            .from_local_datetime(&(naive + Duration::hours(1)))
            .earliest()
            .map_or(naive.and_utc().timestamp(), |t| t.timestamp()),
    }
}

/// The group of a file modified at `secs`, as seen at `now`.
pub fn gid(by: GroupBy, secs: Option<i64>, now: DateTime<Local>) -> u32 {
    let Some(t) = secs else { return UNKNOWN };
    match by {
        GroupBy::None => 0,
        GroupBy::Month => match Local.timestamp_opt(t, 0).single() {
            Some(d) => MONTH_BASE - (d.year().clamp(0, 9_999) as u32 * 12 + d.month0()),
            None => UNKNOWN,
        },
        GroupBy::Date => {
            let today = now.date_naive();
            let week = today - Duration::days(today.weekday().num_days_from_monday() as i64);
            let month = today.with_day(1).expect("day 1");
            let last_month = if month.month() == 1 {
                NaiveDate::from_ymd_opt(month.year() - 1, 12, 1)
            } else {
                NaiveDate::from_ymd_opt(month.year(), month.month() - 1, 1)
            }
            .expect("valid month");
            let year = NaiveDate::from_ymd_opt(today.year(), 1, 1).expect("Jan 1");
            let tomorrow = local_midnight(today + Duration::days(1));
            // descending thresholds, checked in Windows' order
            let steps = [
                local_midnight(today),
                local_midnight(today - Duration::days(1)),
                local_midnight(week),
                local_midnight(week - Duration::days(7)),
                local_midnight(month),
                local_midnight(last_month),
                local_midnight(year),
            ];
            if t >= tomorrow {
                return 0;
            }
            for (i, s) in steps.iter().enumerate() {
                if t >= *s {
                    return i as u32 + 1;
                }
            }
            8
        }
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_SR_LATN: [&str; 12] = [
    "januar",
    "februar",
    "mart",
    "april",
    "maj",
    "jun",
    "jul",
    "avgust",
    "septembar",
    "oktobar",
    "novembar",
    "decembar",
];
const MONTHS_SR_CYRL: [&str; 12] = [
    "јануар",
    "фебруар",
    "март",
    "април",
    "мај",
    "јун",
    "јул",
    "август",
    "септембар",
    "октобар",
    "новембар",
    "децембар",
];
const MONTHS_HR: [&str; 12] = [
    "siječanj",
    "veljača",
    "ožujak",
    "travanj",
    "svibanj",
    "lipanj",
    "srpanj",
    "kolovoz",
    "rujan",
    "listopad",
    "studeni",
    "prosinac",
];
const MONTHS_BS: [&str; 12] = [
    "januar",
    "februar",
    "mart",
    "april",
    "maj",
    "juni",
    "juli",
    "august",
    "septembar",
    "oktobar",
    "novembar",
    "decembar",
];
const MONTHS_DE: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];

/// Month names in the language of the user's date settings (LC_ALL, LC_TIME, LANG), as a
/// photo app shows them: "novembar 2026" for sr_RS@latin. English otherwise.
pub fn month_names_for(locale: &str) -> &'static [&'static str; 12] {
    let l = locale.to_ascii_lowercase();
    let lang = l.split(['_', '.', '@', '-']).next().unwrap_or("");
    match lang {
        // Serbian: Cyrillic is the default script of sr_RS, Latin with @latin (or sr-Latn)
        "sr" if l.contains("latin") || l.contains("latn") => &MONTHS_SR_LATN,
        "sr" => &MONTHS_SR_CYRL,
        "hr" => &MONTHS_HR,
        "bs" => &MONTHS_BS,
        "de" => &MONTHS_DE,
        _ => &MONTHS,
    }
}

fn month_names() -> &'static [&'static str; 12] {
    static NAMES: std::sync::OnceLock<&'static [&'static str; 12]> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let loc = ["LC_ALL", "LC_TIME", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        month_names_for(&loc)
    })
}

pub fn label(by: GroupBy, gid: u32) -> String {
    let labels = if crate::i18n::sr() {
        &[
            "U budućnosti",
            "Danas",
            "Juče",
            "Ranije ove nedelje",
            "Prošle nedelje",
            "Ranije ovog meseca",
            "Prošlog meseca",
            "Ranije ove godine",
            "Davno",
        ][..]
    } else {
        DATE_LABELS
    };
    if gid == UNKNOWN {
        return crate::i18n::text("Unknown date", "Nepoznat datum").into();
    }
    match by {
        GroupBy::Month if gid <= MONTH_BASE => {
            let k = MONTH_BASE - gid;
            format!(
                "{} {}",
                (if crate::i18n::sr() {
                    &MONTHS_SR_LATN
                } else {
                    month_names()
                })[(k % 12) as usize],
                k / 12
            )
        }
        _ => labels.get(gid as usize).copied().unwrap_or("").into(),
    }
}

// ───────────────────────── per-folder choice ─────────────────────────

static PREFS: Mutex<Option<HashMap<PathBuf, GroupBy>>> = Mutex::new(None);

fn prefs_file() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "slintcommander")
        .map(|d| d.config_dir().join("groups.conf"))
}

pub(crate) fn parse(text: &str) -> HashMap<PathBuf, GroupBy> {
    text.lines()
        .filter_map(|l| {
            let (k, p) = l.split_once('\t')?;
            Some((PathBuf::from(p), GroupBy::from_key(k)?))
        })
        .collect()
}

fn with_prefs<R>(f: impl FnOnce(&mut HashMap<PathBuf, GroupBy>) -> R) -> R {
    let mut g = PREFS.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(|| {
        prefs_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| parse(&t))
            .unwrap_or_default()
    });
    f(map)
}

/// The XDG Downloads folder (grouped by date unless the user turned it off).
fn downloads() -> Option<PathBuf> {
    directories::UserDirs::new().and_then(|u| u.download_dir().map(Path::to_path_buf))
}

/// How `dir` is grouped when it is opened.
pub fn for_folder(dir: &Path) -> GroupBy {
    if crate::gallery::is_root(dir) {
        return GroupBy::Month;
    }
    if crate::recent::is_root(dir) {
        return GroupBy::Date;
    }
    if let Some(g) = with_prefs(|m| m.get(dir).copied()) {
        return g;
    }
    if downloads().is_some_and(|d| d == dir) {
        GroupBy::Date
    } else {
        GroupBy::None
    }
}

/// Remember the user's choice for `dir` (kept in `~/.config/slintcommander/groups.conf`).
pub fn remember(dir: &Path, by: GroupBy) {
    let text = with_prefs(|m| {
        m.insert(dir.to_path_buf(), by);
        let mut lines: Vec<String> = m
            .iter()
            .map(|(p, g)| format!("{}\t{}", g.key(), p.display()))
            .collect();
        lines.sort();
        lines.join("\n") + "\n"
    });
    if let Some(f) = prefs_file() {
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, m: u32, d: u32, h: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, 0, 0).single().unwrap()
    }
    fn g(t: DateTime<Local>, now: DateTime<Local>) -> &'static str {
        DATE_LABELS[gid(GroupBy::Date, Some(t.timestamp()), now) as usize]
    }

    #[test]
    fn windows_like_date_groups() {
        // Sunday 2026-11-29
        let now = at(2026, 11, 29, 14);
        assert_eq!(g(at(2026, 11, 29, 9), now), "Today");
        assert_eq!(g(at(2026, 11, 28, 23), now), "Yesterday");
        assert_eq!(g(at(2026, 11, 23, 1), now), "Earlier this week"); // Monday
        assert_eq!(g(at(2026, 11, 22, 12), now), "Last week");
        assert_eq!(g(at(2026, 11, 16, 0), now), "Last week");
        assert_eq!(g(at(2026, 11, 15, 12), now), "Earlier this month");
        assert_eq!(g(at(2026, 10, 3, 12), now), "Last month");
        assert_eq!(g(at(2026, 2, 3, 12), now), "Earlier this year");
        assert_eq!(g(at(2025, 12, 31, 12), now), "A long time ago");
        assert_eq!(g(at(2026, 12, 2, 12), now), "In the future");
        assert_eq!(gid(GroupBy::Date, None, now), UNKNOWN);
    }

    #[test]
    fn monday_and_january_edges() {
        // Monday 2026-01-05: yesterday is in last week, last month is last year's December
        let now = at(2026, 1, 5, 10);
        assert_eq!(g(at(2026, 1, 4, 10), now), "Yesterday");
        assert_eq!(g(at(2026, 1, 1, 10), now), "Last week");
        assert_eq!(g(at(2025, 12, 20, 10), now), "Last month");
        assert_eq!(g(at(2025, 11, 20, 10), now), "A long time ago");
    }

    #[test]
    fn months_newest_first() {
        let now = at(2026, 11, 29, 14);
        let nov = gid(GroupBy::Month, Some(at(2026, 11, 2, 1).timestamp()), now);
        let oct = gid(GroupBy::Month, Some(at(2026, 10, 30, 1).timestamp()), now);
        let old = gid(GroupBy::Month, Some(at(2019, 1, 1, 12).timestamp()), now);
        assert!(nov < oct && oct < old);
        let names = month_names();
        assert_eq!(label(GroupBy::Month, nov), format!("{} 2026", names[10]));
        assert_eq!(label(GroupBy::Month, old), format!("{} 2019", names[0]));
        assert_eq!(month_names_for("sr_RS.UTF-8@latin")[10], "novembar");
        assert_eq!(month_names_for("sr_RS.UTF-8")[10], "новембар");
        assert_eq!(month_names_for("hr_HR.UTF-8")[10], "studeni");
        assert_eq!(month_names_for("en_US.UTF-8")[10], "November");
        assert_eq!(month_names_for("")[0], "January");
        assert_eq!(label(GroupBy::Month, UNKNOWN), "Unknown date");
    }

    #[test]
    fn prefs_round_trip() {
        let m = parse("date\t/home/a/Downloads\nnone\t/tmp/x y\nbogus\t/z\n");
        assert_eq!(m.get(Path::new("/tmp/x y")), Some(&GroupBy::None));
        assert_eq!(m.get(Path::new("/home/a/Downloads")), Some(&GroupBy::Date));
        assert_eq!(m.len(), 2);
    }
}
