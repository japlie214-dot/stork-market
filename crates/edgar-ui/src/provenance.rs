//! Where a figure is from: the filings that state it, what they said before a
//! restatement, and, of a blank, why there is nothing to show.

use egui::{Response, Ui};
use rb_edgar::format::{self, FormatOptions};
use rb_edgar::{Dataset, Source, Told};
use rb_lang::{t, tf};
use rb_ui::kit::{MenuItem, Palette, icons, menu, text};

use crate::{Event, names};

pub(crate) fn flag_words(flag: &str) -> String {
    match flag {
        "restated" => t("后续文件重述过此数"),
        "derived" => t("由申报数字计算得出"),
        "split_adjusted" => t("已按最新股本拆分调整"),
        "own_line" => t("取自公司自己命名的科目"),
        "suspect" => t("疑似申报错误"),
        other => other.to_owned(),
    }
}

/// Why there is no figure, in words; empty when the service gave no reason.
pub(crate) fn why(d: &Dataset, told: &Told) -> String {
    match told.why.as_deref() {
        Some("never_tagged") => t("公司从未在申报数据中单列此项"),
        Some("not_on_statement") => t("公司的现金流量表没有单列此项"),
        Some("not_this_period") => t("公司在其他期间报告过此项，本期没有"),
        Some("only_yearly") => t("只有年度数字，无法拆出季度"),
        Some("needs_parts") => {
            let needs: Vec<String> = told.needs.iter().map(|key| names::of(d, key)).collect();
            tf!("无法计算：本期缺少 %s", needs.join(&t("、")))
        }
        Some("no_borrowings_listed") => t("截至本期末一年内的申报数据未列出任何借款科目，也没有申报为零，因此不填数"),
        Some("debt_incomplete") => t("公司有借款，但 SEC 的结构化数据只含其中一部分或没有余额（自定义标签或按业务分部申报），无法得出总额"),
        Some("bases_differ") => t("年度与季度口径不同，相减得出负数，因此不显示"),
        Some("superseded") => t("后来的申报改变了列报方式，旧数字不再适用"),
        Some("base_not_positive") => t("分母为零或负数，比率没有意义"),
        _ => String::new(),
    }
}

/// The filings a figure is from; the row's, from a service that says no more.
fn sources(d: &Dataset, row: usize, c: usize) -> Vec<&Source> {
    d.cell_sources(row, &d.columns[c].key).unwrap_or_else(|| d.row_sources(row))
}

fn filing(s: &Source) -> String {
    let part = |v: &Option<String>| v.clone().unwrap_or_default();
    format!("{}  {}  {}", part(&s.form), part(&s.filed), part(&s.accession))
}

/// SEC's own record of every value a company gave for the figure's concept,
/// for a figure a filing states outright.
fn sec_record(d: &Dataset, row: usize, c: usize) -> Option<String> {
    let column = &d.columns[c];
    if d.rows[row].cell(c).is_null() || d.flags(row, &column.key).iter().any(|f| f == "derived") {
        return None;
    }
    let told = d.told(row, &column.key);
    let concept = told.and_then(|t| t.concept.as_deref()).or(column.concept.as_deref())?;
    let (taxonomy, name) = concept.split_once(':')?;
    // The registrant that filed it: a company that took over from another
    // has its history under the earlier number.
    let url = sources(d, row, c).first()?.url.as_deref()?;
    let cik = url.split_once("/edgar/data/")?.1.split('/').next()?;
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (plain(taxonomy) && plain(name) && plain(cik))
        .then(|| format!("https://data.sec.gov/api/xbrl/companyconcept/CIK{cik:0>10}/{taxonomy}/{name}.json"))
}

/// Shows a figure's origin while the pointer is on it, and its filings in a
/// menu on a click.
pub(crate) fn attach(response: Response, k: &Palette, d: &Dataset, row: usize, c: usize, events: &mut Vec<Event>) {
    let column = &d.columns[c];
    let blank = d.rows[row].cell(c).is_null();
    let from = if blank { Vec::new() } else { sources(d, row, c) };
    let linked: Vec<_> = from.iter().filter_map(|s| Some((*s, s.url.as_deref()?))).collect();
    if !linked.is_empty() {
        let name = tf!("%s 的出处", names::column(column));
        menu::menu(&response, &name, |ui| {
            for (s, url) in linked.iter().take(8) {
                if ui.add(MenuItem::new(filing(s)).icon(icons::NOTES)).clicked() {
                    events.push(Event::OpenLink((*url).to_owned()));
                }
            }
            if let Some(url) = sec_record(d, row, c)
                && ui.add(MenuItem::new(t("SEC 对此项的原始数据（JSON）")).icon(icons::CSV)).clicked()
            {
                events.push(Event::OpenLink(url));
            }
        });
    }
    response.on_hover_ui(|ui| tip(ui, k, d, row, c, &from));
}

fn tip(ui: &mut Ui, k: &Palette, d: &Dataset, row: usize, c: usize, from: &[&Source]) {
    let column = &d.columns[c];
    let full = FormatOptions { compact: false, ..Default::default() };
    ui.label(text::rich(format!("{} · {}", names::column(column), d.rows[row].key), 12.0, 600, k.text));
    let value = d.rows[row].cell(c).as_f64();
    if let Some(v) = value {
        ui.label(format::number(v, column.kind, &full));
    }
    let date = |key: &str| d.value(&d.rows[row].key, key).as_str().unwrap_or("").to_owned();
    let (start, end) = (date("period_start"), date("period_end"));
    if !end.is_empty() {
        let span = if start.is_empty() { end } else { format!("{start} – {end}") };
        ui.label(text::rich(span, 12.0, 400, k.muted));
    }
    let told = d.told(row, &column.key);
    if value.is_none() {
        let words = told.map(|t| why(d, t)).unwrap_or_default();
        if !words.is_empty() {
            ui.label(text::rich(words, 12.0, 400, k.muted));
        }
        return;
    }
    let flags = d.flags(row, &column.key);
    for flag in flags {
        ui.label(text::rich(flag_words(flag), 12.0, 400, k.amber));
    }
    if let Some((first, v)) = told.and_then(|t| t.first.map(|f| (f, value.unwrap_or(f)))) {
        let was = format::number(first, column.kind, &full);
        let moved = if first == 0.0 { String::new() } else { format!(" ({:+.1}%)", (v / first - 1.0) * 100.0 * first.signum()) };
        ui.label(text::rich(tf!("最初申报：%s%s", was, moved), 12.0, 400, k.text));
        if let Some(s) = told.and_then(|t| t.first_src).and_then(|i| d.sources.get(i)) {
            ui.label(text::rich(filing(s), 12.0, 400, k.muted));
        }
        ui.label(text::rich(t("现行数字出自："), 12.0, 400, k.text));
    }
    for s in from.iter().take(6) {
        ui.label(text::rich(filing(s), 12.0, 400, k.muted));
    }
    if from.len() > 6 {
        ui.label(text::rich(tf!("另有 %d 份申报", from.len() - 6), 12.0, 400, k.muted));
    }
    if from.iter().any(|s| s.url.is_some()) {
        ui.label(text::rich(t("点击选择要打开的申报文件"), 11.0, 400, k.accent));
    }
}

/// One line on the lines left out of a statement; the reasons on hovering.
pub(crate) fn left_out(ui: &mut Ui, k: &Palette, d: &Dataset) {
    if d.missing.is_empty() {
        return;
    }
    let names: Vec<String> = d.missing.iter().map(|m| names::of(d, &m.key)).collect();
    let line = tf!("未列出 %d 项：%s", names.len(), names.join(&t("、")));
    ui.add(egui::Label::new(text::rich(line, 12.0, 400, k.muted)).truncate()).on_hover_ui(|ui| {
        for m in &d.missing {
            ui.label(text::rich(format!("{}: {}", names::of(d, &m.key), why(d, &m.told)), 12.0, 400, k.text));
        }
    });
}
