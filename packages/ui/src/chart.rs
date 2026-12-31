//! A quick chart of result rows: bars or lines of one or more numeric columns against a
//! label column, drawn as SVG. Rows come in the grid's order (after its sort and filters).
//!
//! Colours are the validated reference categorical palette (light/dark steps, see app.css
//! `--series-N`), assigned in fixed order by the Y column's position in the picker, so a
//! series keeps its colour when others are added or removed. The grid stays the table view.

use dioxus::prelude::*;
use dioxus_free_icons::{icons::ld_icons::LdX, Icon};

use crate::dropdown::{Opt, Select};
use crate::db::Column;

/// Series at most (palette slots).
const MAX_SERIES: usize = 6;
/// Points drawn at most.
const MAX_POINTS: usize = 500;
const LEFT: f64 = 56.0;
const RIGHT: f64 = 16.0;
const TOP: f64 = 12.0;
const BOTTOM: f64 = 40.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bar,
    Line,
}

/// Round numbers covering `lo..=hi`, about five of them.
fn ticks(lo: f64, hi: f64) -> Vec<f64> {
    if hi.is_nan() || lo.is_nan() || hi <= lo {
        return vec![lo];
    }
    let raw = (hi - lo) / 5.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(raw);
    let start = (lo / step).floor() * step;
    let mut out = Vec::new();
    let mut v = start;
    while v <= hi + step * 0.5 && out.len() < 12 {
        out.push(v);
        v += step;
    }
    out
}

fn short(n: f64) -> String {
    let a = n.abs();
    if a >= 1e9 {
        format!("{:.1}B", n / 1e9)
    } else if a >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if a >= 1e4 {
        format!("{:.1}k", n / 1e3)
    } else if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        format!("{n:.2}")
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n - 1).collect::<String>()) } else { s.to_string() }
}

/// A bar with 4px-rounded data end, anchored to the baseline `base`.
fn bar_path(x: f64, w: f64, y: f64, base: f64) -> String {
    let h = (base - y).abs();
    let r = 4f64.min(w / 2.0).min(h);
    if y <= base {
        format!("M{x},{base}V{}Q{x},{y} {},{y}H{}Q{},{y} {},{}V{base}Z", y + r, x + r, x + w - r, x + w, x + w, y + r)
    } else {
        // Negative value: rounded at the bottom.
        format!("M{x},{base}V{}Q{x},{y} {},{y}H{}Q{},{y} {},{}V{base}Z", y - r, x + r, x + w - r, x + w, x + w, y - r)
    }
}

#[allow(non_snake_case)]
#[component]
pub fn ResultChart(columns: Vec<Column>, rows: Vec<Vec<Option<String>>>, numeric: Vec<bool>, on_close: EventHandler<()>) -> Element {
    let first_text = numeric.iter().position(|n| !n).unwrap_or(0);
    let mut x_col = use_signal(|| first_text);
    let default_y: Vec<usize> =
        numeric.iter().enumerate().filter(|(i, n)| **n && *i != first_text).map(|(i, _)| i).take(1).collect();
    let mut y_cols = use_signal(|| default_y);
    let mut kind = use_signal(|| Kind::Bar);
    let mut hover = use_signal(|| None::<usize>);
    // The plot's size in pixels, so text and strokes keep their size whatever the width.
    let mut size = use_signal(|| (800.0f64, 260.0f64));
    let (W, H) = size();

    let x = x_col().min(columns.len().saturating_sub(1));
    let ys: Vec<usize> = y_cols.read().iter().copied().filter(|&i| i < columns.len() && i != x).collect();
    let numeric_cols: Vec<usize> = numeric.iter().enumerate().filter(|(_, n)| **n).map(|(i, _)| i).collect();
    // Palette slot of a Y column: its place among the numeric columns, so it is stable.
    let slot = |ci: usize| numeric_cols.iter().position(|&c| c == ci).unwrap_or(0) % MAX_SERIES + 1;

    let points = rows.len().min(MAX_POINTS);
    let labels: Vec<String> = rows.iter().take(points).map(|r| r.get(x).cloned().flatten().unwrap_or_else(|| "NULL".into())).collect();
    let series: Vec<(usize, Vec<Option<f64>>)> = ys
        .iter()
        .map(|&ci| (ci, rows.iter().take(points).map(|r| r.get(ci).cloned().flatten().and_then(|v| v.parse::<f64>().ok())).collect()))
        .collect();
    let values = series.iter().flat_map(|(_, v)| v.iter().flatten().copied());
    let (lo, hi) = values.fold((0f64, 0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let tick_list = ticks(lo, if hi == lo { lo + 1.0 } else { hi });
    let (t_lo, t_hi) = (*tick_list.first().unwrap_or(&lo), *tick_list.last().unwrap_or(&hi));
    let span = if t_hi > t_lo { t_hi - t_lo } else { 1.0 };
    let plot_w = W - LEFT - RIGHT;
    let plot_h = H - TOP - BOTTOM;
    let ypos = move |v: f64| TOP + plot_h * (1.0 - (v - t_lo) / span);
    let base = ypos(0f64.clamp(t_lo, t_hi));
    let slot_w = plot_w / points.max(1) as f64;
    let xmid = move |i: usize| LEFT + slot_w * (i as f64 + 0.5);
    // Every n-th label on the axis, so they don't collide.
    let label_every = (points as f64 / 10.0).ceil().max(1.0) as usize;
    let n_series = series.len().max(1);
    let gap = 2.0;
    let bar_w = ((slot_w * 0.8 - gap * (n_series as f64 - 1.0)) / n_series as f64).max(1.0);

    let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
    let tip = hover().filter(|&i| i < points).map(|i| {
        let vals: Vec<(usize, String, String)> = series
            .iter()
            .map(|(ci, v)| (slot(*ci), names[*ci].clone(), v[i].map(short).unwrap_or_else(|| "–".into())))
            .collect();
        (i, labels[i].clone(), vals)
    });

    rsx! {
        div { class: "chart-panel",
            div { class: "chart-controls",
                div { class: "segmented",
                    button {
                        class: if kind() == Kind::Bar { "seg active" } else { "seg" },
                        onclick: move |_| kind.set(Kind::Bar),
                        "Bars"
                    }
                    button {
                        class: if kind() == Kind::Line { "seg active" } else { "seg" },
                        onclick: move |_| kind.set(Kind::Line),
                        "Lines"
                    }
                }
                label { class: "chart-field",
                    span { class: "muted", "X" }
                    Select {
                        value: x.to_string(),
                        options: columns.iter().enumerate().map(|(i, c)| Opt::new(i, &c.name)).collect::<Vec<_>>(),
                        onchange: move |v: String| x_col.set(v.parse().unwrap_or(0)),
                    }
                }
                span { class: "muted", "Y" }
                for ci in numeric_cols.iter().copied() {
                    if ci != x {
                        button {
                            key: "{ci}",
                            class: if ys.contains(&ci) { "chip on" } else { "chip" },
                            disabled: !ys.contains(&ci) && ys.len() >= MAX_SERIES,
                            title: if !ys.contains(&ci) && ys.len() >= MAX_SERIES { "At most {MAX_SERIES} series" } else { "" },
                            onclick: move |_| {
                                let mut list = y_cols.write();
                                if let Some(p) = list.iter().position(|&c| c == ci) {
                                    list.remove(p);
                                } else {
                                    list.push(ci);
                                }
                            },
                            if ys.contains(&ci) {
                                span {
                                    class: "chip-swatch",
                                    style: "background: var(--series-{slot(ci)})",
                                }
                            }
                            "{names[ci]}"
                        }
                    }
                }
                span { class: "spacer" }
                if rows.len() > MAX_POINTS {
                    span { class: "muted", "First {MAX_POINTS} rows" }
                }
                button {
                    class: "icon-btn",
                    title: "Close chart",
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            if series.is_empty() {
                p { class: "empty", "Pick one or more numeric columns for Y." }
            } else {
                if series.len() >= 2 {
                    div { class: "chart-legend",
                        for (ci, _) in series.iter() {
                            span { key: "{ci}", class: "legend-item",
                                span {
                                    class: "legend-swatch",
                                    style: "background: var(--series-{slot(*ci)})",
                                }
                                "{names[*ci]}"
                            }
                        }
                    }
                }
                div {
                    class: "chart-plot",
                    onmouseleave: move |_| hover.set(None),
                    onresize: move |e| {
                        if let Ok(s) = e.get_content_box_size() {
                            if s.width > 0.0 && s.height > 0.0 {
                                size.set((s.width, s.height));
                            }
                        }
                    },
                    svg {
                        view_box: "0 0 {W} {H}",
                        role: "img",
                        "aria-label": "Chart of {ys.len()} columns against {names[x]}",
                        for t in tick_list.iter().copied() {
                            g { key: "{t}",
                                line {
                                    class: "chart-grid",
                                    x1: "{LEFT}",
                                    x2: "{W - RIGHT}",
                                    y1: "{ypos(t)}",
                                    y2: "{ypos(t)}",
                                }
                                text {
                                    class: "chart-tick",
                                    x: "{LEFT - 6.0}",
                                    y: "{ypos(t) + 4.0}",
                                    text_anchor: "end",
                                    "{short(t)}"
                                }
                            }
                        }
                        line {
                            class: "chart-axis",
                            x1: "{LEFT}",
                            x2: "{W - RIGHT}",
                            y1: "{base}",
                            y2: "{base}",
                        }
                        for (i, l) in labels.iter().enumerate() {
                            if i % label_every == 0 {
                                text {
                                    key: "{i}",
                                    class: "chart-tick",
                                    x: "{xmid(i)}",
                                    y: "{H - BOTTOM + 16.0}",
                                    text_anchor: "middle",
                                    "{clip(l, 12)}"
                                }
                            }
                        }
                        if let Some((i, _, _)) = &tip {
                            line {
                                class: "chart-cross",
                                x1: "{xmid(*i)}",
                                x2: "{xmid(*i)}",
                                y1: "{TOP}",
                                y2: "{H - BOTTOM}",
                            }
                        }
                        for (si, (ci, vals)) in series.iter().enumerate() {
                            g {
                                key: "{ci}",
                                style: "--c: var(--series-{slot(*ci)})",
                                if kind() == Kind::Bar {
                                    for (i, v) in vals.iter().enumerate() {
                                        if let Some(v) = v {
                                            path {
                                                key: "{i}",
                                                class: "chart-bar",
                                                d: bar_path(xmid(i) - slot_w * 0.4 + si as f64 * (bar_w + gap), bar_w, ypos(*v), base),
                                            }
                                        }
                                    }
                                } else {
                                    path {
                                        class: "chart-line",
                                        d: {
                                            let mut d = String::new();
                                            let mut pen = false;
                                            for (i, v) in vals.iter().enumerate() {
                                                match v {
                                                    Some(v) => {
                                                        d.push_str(
                                                            &format!(
                                                                "{}{:.1},{:.1}",
                                                                if pen { "L" } else { "M" },
                                                                xmid(i),
                                                                ypos(*v),
                                                            ),
                                                        );
                                                        pen = true;
                                                    }
                                                    None => pen = false,
                                                }
                                            }
                                            d
                                        },
                                    }
                                    if points <= 60 {
                                        for (i, v) in vals.iter().enumerate() {
                                            if let Some(v) = v {
                                                circle {
                                                    key: "{i}",
                                                    class: "chart-dot",
                                                    cx: "{xmid(i)}",
                                                    cy: "{ypos(*v)}",
                                                    r: "4",
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // Hover targets: one full-height slot per point, wider than the marks.
                        for i in 0..points {
                            rect {
                                key: "h{i}",
                                class: "chart-hit",
                                x: "{LEFT + slot_w * i as f64}",
                                y: "{TOP}",
                                width: "{slot_w}",
                                height: "{plot_h}",
                                onmouseenter: move |_| hover.set(Some(i)),
                                onclick: move |_| hover.set(Some(i)),
                            }
                        }
                    }
                    if let Some((i, label, vals)) = tip {
                        div {
                            class: "chart-tip",
                            style: "left: {xmid(i) / W * 100.0}%",
                            class: if xmid(i) > W * 0.7 { "flip" },
                            div { class: "chart-tip-head", "{label}" }
                            for (n, (s, name, v)) in vals.into_iter().enumerate() {
                                div { key: "{n}", class: "chart-tip-row",
                                    span {
                                        class: "legend-swatch",
                                        style: "background: var(--series-{s})",
                                    }
                                    span { class: "muted", "{name}" }
                                    span { class: "num", "{v}" }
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
    fn picks_round_ticks() {
        assert_eq!(ticks(0.0, 100.0), [0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        assert_eq!(ticks(-3.0, 7.0), [-4.0, -2.0, 0.0, 2.0, 4.0, 6.0, 8.0]);
        assert_eq!(short(12500.0), "12.5k");
        assert_eq!(short(3.0), "3");
        assert_eq!(clip("abcdefghijklmnop", 5), "abcd…");
    }
}
