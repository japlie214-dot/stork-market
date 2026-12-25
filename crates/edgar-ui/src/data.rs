//! Reading datasets: periods, changes, paging and the data-quality line.

use egui::Ui;
use rb_edgar::{ColumnType, Dataset};
use rb_lang::{t, tf};
use rb_ui::kit::{Palette, text};

/// `FY2025` → `FY2024`, `FY2026Q3` → `FY2025Q3`: the same period a year before.
pub(crate) fn year_before(key: &str) -> Option<String> {
    let (head, quarter) = match key.find(['Q', 'H']).filter(|&i| i >= 4) {
        Some(i) => key.split_at(i),
        None => (key, ""),
    };
    let at = head.len().checked_sub(4)?;
    let year: i32 = head.get(at..)?.parse().ok()?;
    Some(format!("{}{}{quarter}", &head[..at], year - 1))
}

/// The change from `before` to `now` as text, and its sign. Ratios move by
/// points, amounts by their share of what they were.
pub(crate) fn change(now: f64, before: f64, kind: ColumnType) -> Option<(String, f64)> {
    let (value, unit) = match kind {
        ColumnType::Percent => ((now - before) * 100.0, t("个百分点")),
        ColumnType::Ratio => (now - before, String::new()),
        _ if before == 0.0 => return None,
        _ => ((now - before) / before.abs() * 100.0, "%".into()),
    };
    let digits = if kind == ColumnType::Ratio { 2 } else { 1 };
    let shown = format!("{value:+.digits$}{unit}");
    value.is_finite().then_some((shown, value))
}

/// Pages of one table as one.
pub(crate) fn join<'a>(pages: impl IntoIterator<Item = &'a Dataset>) -> Option<Dataset> {
    let mut pages = pages.into_iter();
    let mut all = pages.next()?.clone();
    for page in pages {
        let offset = all.sources.len();
        all.sources.extend(page.sources.iter().cloned());
        all.rows.extend(page.rows.iter().cloned().map(|mut row| {
            row.src.iter_mut().for_each(|i| *i += offset);
            row
        }));
        all.next = page.next.clone();
    }
    Some(all)
}

/// Failed checks and warnings as one quiet line, with all of it on hover.
pub(crate) fn quality(ui: &mut Ui, k: &Palette, tables: &[&Dataset]) {
    let checks: usize = tables.iter().map(|d| d.checks.len()).sum();
    let failed: Vec<_> = tables.iter().flat_map(|d| d.failed_checks()).collect();
    let warnings: Vec<&String> = tables.iter().flat_map(|d| &d.warnings).collect();
    let cleaned = cleaned(tables);
    if checks == 0 && warnings.is_empty() && cleaned == 0 {
        return;
    }
    let mut parts = Vec::new();
    if checks > 0 {
        parts.push(tf!("核对 %d 项", checks));
    }
    if !failed.is_empty() {
        parts.push(tf!("%d 项不符", failed.len()));
    }
    if !warnings.is_empty() {
        parts.push(tf!("%d 条提示", warnings.len()));
    }
    if cleaned > 0 {
        parts.push(tf!("清洗 %d 处", cleaned));
    }
    let color = if failed.is_empty() && warnings.is_empty() { k.muted } else { k.amber };
    let line = format!("{}: {}", t("数据质量"), parts.join(" · "));
    ui.label(text::rich(line, 12.0, 400, color)).on_hover_ui(|ui| {
        for check in failed.iter().take(12) {
            let row = check.row.as_deref().unwrap_or("");
            let by = check.difference.map_or(String::new(), |d| format!("  Δ {d}"));
            ui.label(format!("✗ {row} {}{by}", check.name));
        }
        for warning in warnings.iter().take(12) {
            ui.label(warning.as_str());
        }
        for c in tables.iter().flat_map(|d| &d.cleaning).take(12) {
            ui.label(format!("{} × {}  {}", c.rule, c.count, c.detail));
        }
    });
}

/// How many values were cleaned. Repeated facts are counted over the whole
/// company, so every table of one says the same number: it counts once.
fn cleaned(tables: &[&Dataset]) -> u64 {
    let mut seen = std::collections::HashSet::new();
    let mut sum = 0;
    for d in tables {
        let company = d.entity.as_ref().and_then(|e| e.cik.as_deref());
        for c in &d.cleaning {
            if c.rule != "dedupe" || company.is_none() || seen.insert((company, c.count)) {
                sum += c.count;
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_companys_repeated_facts_count_once() {
        let table = |cik: &str, restated: u64| -> Dataset {
            serde_json::from_value(serde_json::json!({"entity": {"cik": cik}, "cleaning": [
                {"rule": "dedupe", "count": 100}, {"rule": "restated", "count": restated}]})).unwrap()
        };
        let (a, b, c) = (table("1", 2), table("1", 3), table("2", 4));
        assert_eq!(cleaned(&[&a, &b, &c]), 209);
    }

    #[test]
    fn periods_and_changes() {
        let _en = rb_lang::scoped("en");
        assert_eq!(year_before("FY2025").as_deref(), Some("FY2024"));
        assert_eq!(year_before("FY2026Q3").as_deref(), Some("FY2025Q3"));
        assert_eq!(year_before("FY2021H1").as_deref(), Some("FY2020H1"));
        assert_eq!(year_before("2026Q1").as_deref(), Some("2025Q1"));
        assert_eq!(year_before("x"), None);
        assert_eq!(change(110.0, 100.0, ColumnType::Money).unwrap().0, "+10.0%");
        assert_eq!(change(-50.0, -100.0, ColumnType::Money).unwrap().0, "+50.0%");
        assert_eq!(change(1.0, 0.0, ColumnType::Money), None);
        assert_eq!(change(0.25, 0.2, ColumnType::Percent).unwrap().0, "+5.0 pp");
    }
}
