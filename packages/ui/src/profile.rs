//! Column profile (column menu → "Profile column"): how many values are empty, how many are
//! distinct, the most common ones, min / max / average, and for numbers how they spread.
//! Table tabs ask the server (with the tab's filters, through `Pool::aggregate`); result
//! grids work it out from the rows they hold.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdX},
    Icon,
};

use crate::db::{Agg, Filter, Pool, TableRef, QUERY_ROW_LIMIT};

/// Most common values listed.
const TOP: usize = 8;
/// Bars in the distribution chart.
const BINS: usize = 12;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Profile {
    pub total: u64,
    pub nulls: u64,
    /// None: more distinct values than were counted ([`QUERY_ROW_LIMIT`]).
    pub distinct: Option<u64>,
    pub top: Vec<(String, u64)>,
    pub min: Option<String>,
    pub max: Option<String>,
    pub avg: Option<String>,
    /// Numbers only, when every distinct value was seen: (low, high, count per bin).
    pub histogram: Option<(f64, f64, Vec<u64>)>,
}

/// The profile from value counts (`None` = NULL), most common first or not. `complete`:
/// these are all the distinct values.
fn from_counts(mut counts: Vec<(Option<String>, u64)>, complete: bool, numeric: bool) -> Profile {
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    let nulls = counts.iter().filter(|(v, _)| v.is_none()).map(|(_, n)| n).sum();
    let values: Vec<(&String, u64)> = counts.iter().filter_map(|(v, n)| Some((v.as_ref()?, *n))).collect();
    let top = values.iter().take(TOP).map(|(v, n)| ((*v).clone(), *n)).collect();
    let mut p = Profile {
        total: counts.iter().map(|(_, n)| n).sum(),
        nulls,
        distinct: complete.then_some(values.len() as u64),
        top,
        ..Default::default()
    };
    if numeric && complete {
        let nums: Vec<(f64, u64)> = values.iter().filter_map(|(v, n)| Some((v.trim().parse::<f64>().ok()?, *n))).collect();
        if !nums.is_empty() {
            let lo = nums.iter().map(|x| x.0).fold(f64::INFINITY, f64::min);
            let hi = nums.iter().map(|x| x.0).fold(f64::NEG_INFINITY, f64::max);
            let mut bins = vec![0u64; BINS];
            for (x, n) in &nums {
                let at = if hi > lo { (((x - lo) / (hi - lo)) * BINS as f64) as usize } else { 0 };
                bins[at.min(BINS - 1)] += n;
            }
            let total: f64 = nums.iter().map(|(x, n)| x * *n as f64).sum();
            let count: u64 = nums.iter().map(|x| x.1).sum();
            p.min = Some(fmt(lo));
            p.max = Some(fmt(hi));
            p.avg = Some(fmt(total / count as f64));
            p.histogram = Some((lo, hi, bins));
        }
    } else if complete {
        p.min = values.iter().map(|(v, _)| *v).min().cloned();
        p.max = values.iter().map(|(v, _)| *v).max().cloned();
    }
    p
}

fn bar_width(n: u64, max: u64) -> f64 {
    n as f64 / max as f64 * 100.0
}

fn fmt(x: f64) -> String {
    let s = format!("{:.4}", x);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

/// From rows already fetched (result grids).
pub fn for_rows(rows: &[Vec<Option<String>>], ci: usize, numeric: bool) -> Profile {
    let mut counts: std::collections::HashMap<Option<String>, u64> = std::collections::HashMap::new();
    for r in rows {
        *counts.entry(r.get(ci).cloned().flatten()).or_default() += 1;
    }
    from_counts(counts.into_iter().collect(), true, numeric)
}

/// From the server: the table's rows matching `filters`.
pub async fn for_table(pool: &Pool, table: &TableRef, filters: &[Filter], column: &str, numeric: bool) -> Result<Profile, String> {
    let groups = pool.aggregate(table, filters, &[column.to_string()], &[]).await?;
    let complete = !groups.truncated && groups.rows.len() <= QUERY_ROW_LIMIT;
    let counts: Vec<(Option<String>, u64)> =
        groups.rows.iter().map(|r| (r.first().cloned().flatten(), r.get(1).cloned().flatten().and_then(|n| n.parse().ok()).unwrap_or(0))).collect();
    let mut p = from_counts(counts, complete, numeric);
    if !complete {
        // Too many distinct values to count them all: exact totals from one more query.
        let aggs = [(Agg::Count, column.to_string()), (Agg::Min, column.to_string()), (Agg::Max, column.to_string())];
        let mut aggs = aggs.to_vec();
        if numeric {
            aggs.push((Agg::Avg, column.to_string()));
        }
        let totals = pool.aggregate(table, filters, &[], &aggs).await?;
        let cell = |name: &str| {
            let i = totals.columns.iter().position(|c| c == name)?;
            totals.rows.first()?.get(i).cloned().flatten()
        };
        let total: u64 = cell("rows").and_then(|n| n.parse().ok()).unwrap_or(p.total);
        let non_null: u64 = cell(&format!("count({column})")).and_then(|n| n.parse().ok()).unwrap_or(total);
        p.total = total;
        p.nulls = total.saturating_sub(non_null);
        p.min = cell(&format!("min({column})"));
        p.max = cell(&format!("max({column})"));
        p.avg = cell(&format!("avg({column})")).map(|a| a.parse::<f64>().map(fmt).unwrap_or(a));
    }
    Ok(p)
}

#[component]
pub fn ProfileDialog(column: String, profile: Option<Result<Profile, String>>, on_close: EventHandler<()>) -> Element {
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal column-profile",
            role: "dialog",
            aria_label: "Profile of {column}",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Profile · {column}" }
                button { class: "icon-btn", title: "Close", onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            match profile {
                None => rsx! {
                    div { class: "table-note",
                        Icon { class: "spin", icon: LdLoaderCircle }
                        "Counting…"
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Ok(p)) => {
                    let pct = |n: u64| if p.total == 0 { 0.0 } else { n as f64 * 100.0 / p.total as f64 };
                    let null_pct = pct(p.nulls);
                    let distinct = p.distinct.map_or(format!("{}+", QUERY_ROW_LIMIT), |d| d.to_string());
                    let top_max = p.top.first().map_or(1, |t| t.1.max(1));
                    rsx! {
                        div { class: "profile-stats",
                            div {
                                span { "Rows" }
                                b { "{p.total}" }
                            }
                            div {
                                span { "Empty (NULL)" }
                                b { "{p.nulls} · {null_pct:.1}%" }
                            }
                            div {
                                span { "Distinct" }
                                b { "{distinct}" }
                            }
                            if let Some(v) = &p.min {
                                div {
                                    span { "Min" }
                                    b { title: "{v}", "{v}" }
                                }
                            }
                            if let Some(v) = &p.max {
                                div {
                                    span { "Max" }
                                    b { title: "{v}", "{v}" }
                                }
                            }
                            if let Some(v) = &p.avg {
                                div {
                                    span { "Average" }
                                    b { "{v}" }
                                }
                            }
                        }
                        if let Some((lo, hi, bins)) = &p.histogram {
                            {
                                let peak = bins.iter().copied().max().unwrap_or(1).max(1);
                                rsx! {
                                    p { class: "section-label", "Distribution" }
                                    div { class: "profile-hist",
                                        for (i, n) in bins.iter().copied().enumerate() {
                                            {
                                                // A sliver for small non-empty bins, so they still show.
                                                let height = (n as f64 / peak as f64 * 100.0).max(if n > 0 { 3.0 } else { 0.0 });
                                                rsx! {
                                                    div {
                                                        key: "{i}",
                                                        class: "profile-bar",
                                                        title: "{n} rows",
                                                        style: "height: {height}%",
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    div { class: "profile-axis",
                                        span { "{fmt(*lo)}" }
                                        span { "{fmt(*hi)}" }
                                    }
                                }
                            }
                        }
                        if !p.top.is_empty() {
                            p { class: "section-label", "Most common" }
                            div { class: "profile-top",
                                for (i, (v, n)) in p.top.iter().enumerate() {
                                    div { key: "{i}", class: "profile-top-row",
                                        span { class: "profile-value", title: "{v}", "{v}" }
                                        span { class: "profile-track",
                                            span { class: "profile-fill", style: "width: {bar_width(*n, top_max)}%" }
                                        }
                                        span { class: "profile-count", "{n}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_rows() {
        let rows: Vec<Vec<Option<String>>> =
            ["1", "2", "2", "10"].iter().map(|v| vec![Some(v.to_string())]).chain([vec![None]]).collect();
        let p = for_rows(&rows, 0, true);
        assert_eq!((p.total, p.nulls, p.distinct), (5, 1, Some(3)));
        assert_eq!(p.top[0], ("2".into(), 2));
        assert_eq!((p.min.as_deref(), p.max.as_deref(), p.avg.as_deref()), (Some("1"), Some("10"), Some("3.75")));
        let (_, _, bins) = p.histogram.unwrap();
        assert_eq!(bins.iter().sum::<u64>(), 4);
        assert_eq!((bins[0], bins[1], bins[BINS - 1]), (1, 2, 1), "1, then 2 twice, then 10");
        // Text: min/max by text, no chart.
        let text = for_rows(&[vec![Some("b".into())], vec![Some("a".into())]], 0, false);
        assert_eq!((text.min.as_deref(), text.max.as_deref(), text.histogram), (Some("a"), Some("b"), None));
    }

    #[tokio::test]
    async fn profiles_a_table_on_the_server() {
        let pool = crate::db::Pool::Sqlite(sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap());
        pool.run("main", "CREATE TABLE t (n INTEGER); INSERT INTO t VALUES (1), (1), (5), (NULL);").await.unwrap();
        let table = TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() };
        let p = for_table(&pool, &table, &[], "n", true).await.unwrap();
        assert_eq!((p.total, p.nulls, p.distinct), (4, 1, Some(2)));
        assert_eq!(p.top[0], ("1".into(), 2));
    }
}
