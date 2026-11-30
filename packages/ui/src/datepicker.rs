//! Date picker for filtering date and datetime columns: pick one day, or a range.
//! It writes ordinary filter text: a day `2025-01-31` (matches any time that day) or a
//! range `2025-01-01..2025-01-31` (whole days, both ends included).

use std::time::{SystemTime, UNIX_EPOCH};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdChevronLeft, LdChevronRight},
    Icon,
};

/// A calendar day.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Day {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

impl Day {
    /// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    fn to_days(self) -> i64 {
        let y = if self.m <= 2 { self.y - 1 } else { self.y } as i64;
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (self.m as i64 + 9) % 12;
        let doy = (153 * mp + 2) / 5 + self.d as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    fn from_days(z: i64) -> Self {
        let z = z + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        Day { y: (yoe + era * 400 + i64::from(m <= 2)) as i32, m, d }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let b = s.as_bytes();
        if s.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let day = Day { y: s[..4].parse().ok()?, m: s[5..7].parse().ok()?, d: s[8..].parse().ok()? };
        // Rejects 2025-02-30 and the like.
        (day.m >= 1 && day.m <= 12 && day.d >= 1 && Day::from_days(day.to_days()) == day).then_some(day)
    }

    fn add(self, days: i64) -> Self {
        Day::from_days(self.to_days() + days)
    }

    /// 0 = Monday.
    fn weekday(self) -> u32 {
        (self.to_days() + 3).rem_euclid(7) as u32
    }

    fn month_start(self) -> Self {
        Day { d: 1, ..self }
    }

    fn add_months(self, n: i32) -> Self {
        let months = self.y * 12 + self.m as i32 - 1 + n;
        Day { y: months.div_euclid(12), m: months.rem_euclid(12) as u32 + 1, d: 1 }
    }

    // shortcut: UTC, not the local time zone; near midnight "today" can be a day off.
    fn today() -> Self {
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Day::from_days((secs / 86_400) as i64)
    }
}

impl std::fmt::Display for Day {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.y, self.m, self.d)
    }
}

/// The day after `s` if `s` is a plain `YYYY-MM-DD` date: the exclusive end of a range
/// that includes all of day `s`.
pub fn next_day(s: &str) -> Option<String> {
    Day::parse(s).map(|d| d.add(1).to_string())
}

/// Whether a column type holds dates (with or without a time of day).
pub fn is_date_type(data_type: &str) -> bool {
    let t = data_type.to_ascii_lowercase();
    t.contains("date") || t.contains("timestamp")
}

/// The days a filter text picks: `(from, to)` for a day or a `from..to` range.
fn picked(filter: &str) -> (Option<Day>, Option<Day>) {
    match filter.split_once("..") {
        Some((a, b)) => (Day::parse(a), Day::parse(b)),
        None => {
            let d = Day::parse(filter.trim_start_matches('='));
            (d, d)
        }
    }
}

/// Quick ranges relative to `today` (weeks start on Monday): label, first and last day.
fn presets(today: Day) -> [(&'static str, Day, Day); 8] {
    let week = today.add(-(today.weekday() as i64));
    let month = today.month_start();
    let year = Day { m: 1, d: 1, ..today };
    [
        ("Today", today, today),
        ("Yesterday", today.add(-1), today.add(-1)),
        ("Last 7 days", today.add(-6), today),
        ("This week", week, week.add(6)),
        ("Last week", week.add(-7), week.add(-1)),
        ("This month", month, month.add_months(1).add(-1)),
        ("Last month", month.add_months(-1), month.add(-1)),
        ("This year", year, Day { m: 12, d: 31, ..today }),
    ]
}

/// Filter text for whole days `from` to `to`.
fn range_text(from: Day, to: Day) -> String {
    if from == to {
        from.to_string()
    } else {
        format!("{from}..{to}")
    }
}

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// Calendar popover. `value`: the column's current filter text. `on_pick`: the new filter
/// text (empty to clear).
#[component]
pub fn DatePicker(value: String, on_pick: EventHandler<String>, on_close: EventHandler<()>) -> Element {
    let (from0, to0) = picked(&value);
    let mut range = use_signal(|| from0.is_some() && from0 != to0);
    let from = use_signal(|| from0);
    let mut to = use_signal(|| to0);
    // Range: after the first click only the start is set; hovering previews the end.
    let mut hover = use_signal(|| None::<Day>);
    let mut month = use_signal(|| from0.unwrap_or_else(Day::today).month_start());

    let first = month().month_start();
    let grid_start = first.add(-(first.weekday() as i64));
    let today = Day::today();
    let (a, b) = match (from(), to(), hover()) {
        (Some(a), None, Some(h)) if range() => (Some(a.min(h)), Some(a.max(h))),
        (a, b, _) => (a, b),
    };
    let pick = move |day: Day| {
        let (mut from, mut to) = (from, to);
        if !range() {
            from.set(Some(day));
            to.set(Some(day));
        } else if from().is_none() || to().is_some() {
            from.set(Some(day));
            to.set(None);
        } else {
            let start = from().unwrap_or(day);
            from.set(Some(start.min(day)));
            to.set(Some(start.max(day)));
        }
    };
    let text = match (from(), to()) {
        (Some(a), Some(b)) if a == b && !range() => a.to_string(),
        (Some(a), Some(b)) => format!("{a}..{b}"),
        (Some(a), None) => format!("{a}.."),
        _ => String::new(),
    };
    let summary = if text.is_empty() {
        if range() { "Pick the first day".to_string() } else { "Pick a day".to_string() }
    } else if to().is_none() {
        format!("From {}: pick the last day (or apply for no end)", from().map(|d| d.to_string()).unwrap_or_default())
    } else {
        text.replace("..", " → ")
    };

    rsx! {
        div { class: "guide-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "date-pop",
            role: "dialog",
            aria_label: "Pick dates",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            // Clicks inside must not reach the header (which sorts or opens menus).
            onclick: move |e| e.stop_propagation(),
            div { class: "segmented",
                button {
                    class: if range() { "seg" } else { "seg active" },
                    onclick: move |_| {
                        range.set(false);
                        to.set(from());
                    },
                    "Single day"
                }
                button {
                    class: if range() { "seg active" } else { "seg" },
                    onclick: move |_| range.set(true),
                    "Range"
                }
            }
            div { class: "date-nav",
                button {
                    class: "icon-btn",
                    title: "Previous month",
                    onclick: move |_| month.set(month().add_months(-1)),
                    Icon { icon: LdChevronLeft }
                }
                span { class: "date-month", "{MONTHS[first.m as usize - 1]} {first.y}" }
                button {
                    class: "icon-btn",
                    title: "Next month",
                    onclick: move |_| month.set(month().add_months(1)),
                    Icon { icon: LdChevronRight }
                }
            }
            div { class: "date-grid", onmouseleave: move |_| hover.set(None),
                for w in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
                    span { class: "date-dow", "{w}" }
                }
                for i in 0..42i64 {
                    {
                        let day = grid_start.add(i);
                        let inside = matches!((a, b), (Some(a), Some(b)) if a <= day && day <= b);
                        let edge = Some(day) == a || Some(day) == b;
                        let mut class = String::from("date-day");
                        if day.m != first.m {
                            class += " other";
                        }
                        if inside {
                            class += " in";
                        }
                        if edge {
                            class += " edge";
                        }
                        if day == today {
                            class += " today";
                        }
                        rsx! {
                            button {
                                key: "{i}",
                                class,
                                title: "{day}",
                                onclick: move |_| pick(day),
                                onmouseenter: move |_| hover.set(Some(day)),
                                "{day.d}"
                            }
                        }
                    }
                }
            }
            p { class: "muted date-summary", "{summary}" }
            // One click applies the range.
            div { class: "date-pills",
                for (label, start, end) in presets(today) {
                    button {
                        key: "{label}",
                        class: if a == Some(start) && b == Some(end) { "date-pill on" } else { "date-pill" },
                        title: "{range_text(start, end)}",
                        onclick: move |_| on_pick.call(range_text(start, end)),
                        "{label}"
                    }
                }
            }
            div { class: "actions",
                span { class: "spacer" }
                button {
                    class: "btn btn-small",
                    title: "Remove this column's filter",
                    onclick: move |_| on_pick.call(String::new()),
                    "Clear"
                }
                button {
                    class: "btn btn-small btn-primary",
                    disabled: text.is_empty(),
                    onclick: move |_| on_pick.call(text.clone()),
                    "Apply"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_ranges() {
        // A Wednesday.
        let all = presets(Day::parse("2025-03-05").unwrap());
        let get = |label: &str| all.iter().find(|p| p.0 == label).map(|p| range_text(p.1, p.2)).unwrap();
        assert_eq!(get("Yesterday"), "2025-03-04");
        assert_eq!(get("Last 7 days"), "2025-02-27..2025-03-05");
        assert_eq!(get("This week"), "2025-03-03..2025-03-09");
        assert_eq!(get("Last week"), "2025-02-24..2025-03-02");
        assert_eq!(get("This month"), "2025-03-01..2025-03-31");
        assert_eq!(get("Last month"), "2025-02-01..2025-02-28");
        assert_eq!(get("This year"), "2025-01-01..2025-12-31");
    }

    #[test]
    fn date_math() {
        let d = Day::parse("2024-02-28").unwrap();
        assert_eq!(d.add(1).to_string(), "2024-02-29");
        assert_eq!(d.add(2).to_string(), "2024-03-01");
        assert_eq!(Day::parse("2025-01-01").unwrap().weekday(), 2, "a Wednesday");
        assert_eq!(Day::parse("1970-01-01").unwrap().to_days(), 0);
        assert!(Day::parse("2025-02-30").is_none() && Day::parse("2025-1-01").is_none());
        assert_eq!(next_day("2025-12-31").as_deref(), Some("2026-01-01"));
        assert_eq!(next_day("2025-12-31 10:00"), None);
        assert_eq!(Day::parse("2025-11-15").unwrap().add_months(2).to_string(), "2026-01-01");
        assert_eq!(picked("2025-01-01..2025-01-31").1, Day::parse("2025-01-31"));
        assert!(is_date_type("timestamp without time zone") && is_date_type("DATETIME") && !is_date_type("time"));
    }
}
