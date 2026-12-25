//! Two to six companies side by side. Periods are lined up by the date they
//! end, never by the fiscal year's name, and money in different currencies is
//! never drawn or highlighted as if it were the same.

use std::sync::Arc;

use chrono::{Days, Months, NaiveDate};
use egui::{Align2, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use rb_edgar::format::{self, FormatOptions};
use rb_edgar::{ColumnType, Dataset, Error, ErrorKind, Response};
use rb_lang::{t, tf};
use rb_ui::kit::{
    Button, Checkbox, Color, Column, EmptyState, Palette, Segmented, Select, Table, TextField, icons, table, text,
};

use crate::load::{Query, Slot};
use crate::{EdgarUi, Event, data, provenance};

/// The open company and up to five more.
const MOST: usize = 6;
/// A 52/53-week year's end moves by days from one year to the next.
const SLACK: u64 = 14;
/// Annual periods can be looked back on this far.
const BACK: usize = 15;

#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    Income,
    Balance,
    Cash,
    Ratios,
}

struct Figure {
    key: &'static str,
    name: &'static str,
    from: From,
    /// What a figure is, should no company's table have its column.
    kind: ColumnType,
    /// A ratio where more is plainly better: the only kind highlighted.
    better: bool,
}

const fn figure(key: &'static str, name: &'static str, from: From, kind: ColumnType, better: bool) -> Figure {
    Figure { key, name, from, kind, better }
}

use ColumnType::{Money, PerShare, Percent, Ratio};

const GROUPS: [(&str, &[Figure]); 6] = [
    ("规模与增长", &[
        figure("revenue", "营业收入", From::Income, Money, false),
        figure("revenue_growth", "营收同比", From::Ratios, Percent, true),
    ]),
    ("利润率", &[
        figure("gross_margin", "毛利率|财报", From::Ratios, Percent, true),
        figure("operating_margin", "营业利润率", From::Ratios, Percent, true),
        figure("net_margin", "净利率", From::Ratios, Percent, true),
    ]),
    ("盈利", &[
        figure("net_income", "净利润|财报", From::Income, Money, false),
        figure("eps_diluted", "稀释每股收益", From::Income, PerShare, false),
    ]),
    ("现金流", &[
        figure("free_cash_flow", "自由现金流", From::Cash, Money, false),
        figure("fcf_margin", "自由现金流率", From::Ratios, Percent, true),
    ]),
    ("回报", &[
        figure("return_on_equity", "净资产收益率", From::Ratios, Percent, true),
        figure("return_on_assets", "总资产收益率", From::Ratios, Percent, true),
    ]),
    ("债务与流动性", &[
        figure("total_debt", "有息负债", From::Balance, Money, false),
        figure("debt_to_equity", "负债权益比", From::Ratios, Ratio, false),
        figure("current_ratio", "流动比率", From::Ratios, Ratio, false),
    ]),
];

fn figures() -> impl Iterator<Item = &'static Figure> {
    GROUPS.iter().flat_map(|(_, f)| f.iter())
}

/// Amounts of money, which mean nothing across currencies.
fn is_amount(kind: ColumnType) -> bool {
    matches!(kind, Money | PerShare)
}

/// Lines companies' periods up by end date. Slot `n` is the `months` long
/// window ending `n` windows before the newest end date of all of them; of
/// each company it has the latest period ending inside, if any. Slot 0 is the
/// newest. `[slot][company]` is an index into that company's `ends`.
pub(crate) fn align(ends: &[Vec<NaiveDate>], months: u32) -> Vec<Vec<Option<usize>>> {
    let all = || ends.iter().flatten().copied();
    let (Some(newest), Some(oldest)) = (all().max(), all().min()) else { return Vec::new() };
    let edge = |n: u32| newest.checked_sub_months(Months::new(n * months)).and_then(|d| d.checked_add_days(Days::new(SLACK)));
    let mut out = Vec::new();
    for n in 0.. {
        let (Some(from), Some(to)) = (edge(n + 1), edge(n)) else { break };
        if to < oldest {
            break;
        }
        let pick = |company: &Vec<NaiveDate>| {
            (0..company.len()).filter(|&i| company[i] > from && company[i] <= to).max_by_key(|&i| company[i])
        };
        out.push(ends.iter().map(pick).collect());
    }
    out
}

/// A series against its base, gaps kept.
type Indexed = Option<Vec<Option<f64>>>;

/// Every series as 100 in the first period where all that have a positive
/// figure anywhere have one there; a series without one is `None`. Series run
/// oldest first; what comes before the base is dropped.
pub(crate) fn index_to_100(series: &[Vec<Option<f64>>]) -> Option<(usize, Vec<Indexed>)> {
    let positive = |v: &Option<f64>| v.is_some_and(|v| v > 0.0);
    let usable: Vec<bool> = series.iter().map(|s| s.iter().any(positive)).collect();
    let length = series.iter().map(Vec::len).max()?;
    let base = (0..length).find(|&i| {
        usable.contains(&true)
            && series.iter().zip(&usable).all(|(s, &u)| !u || s.get(i).is_some_and(positive))
    })?;
    let out = series
        .iter()
        .zip(&usable)
        .map(|(s, &u)| {
            let first = s.get(base).copied().flatten().filter(|_| u)?;
            Some(s.iter().enumerate().map(|(i, v)| v.filter(|_| i >= base).map(|v| v / first * 100.0)).collect())
        })
        .collect();
    Some((base, out))
}

/// Another company chosen for comparison.
struct Pick {
    /// Ticker, or CIK where there is none.
    id: String,
    cik: String,
}

/// What the page remembers while the app runs.
#[derive(Default)]
pub(crate) struct Compare {
    others: Vec<Pick>,
    search: String,
    typed: f64,
    /// Enter was pressed: the best match is added once it is known.
    entered: bool,
    /// Annual (0) or trailing twelve months (1).
    basis: usize,
    back: usize,
    figure: usize,
    indexed: bool,
}

/// One company's answers, as they now are.
struct Company {
    id: String,
    name: String,
    cik: String,
    queries: [Query; 4],
    /// Income, balance, cash flow, ratios: the order of [`From`].
    answers: [Option<Arc<Response>>; 4],
    errors: [Option<Error>; 4],
    loading: bool,
}

impl Company {
    fn table(&self, from: From) -> Option<&Dataset> {
        self.answers[from as usize].as_ref()?.dataset().ok()
    }

    fn currency(&self) -> Option<&str> {
        [From::Income, From::Balance, From::Cash].into_iter().find_map(|f| self.table(f)?.currency.as_deref())
    }

    /// The end dates of the income statement's periods, with their rows.
    fn ends(&self) -> (Vec<NaiveDate>, Vec<String>) {
        let Some(d) = self.table(From::Income) else { return Default::default() };
        d.rows
            .iter()
            .filter_map(|r| Some((d.value(&r.key, "period_end").as_str()?.parse::<NaiveDate>().ok()?, r.key.clone())))
            .unzip()
    }
}

/// One figure of one company in one period.
struct Value<'a> {
    at: Option<(&'a Dataset, usize, usize)>,
    number: Option<f64>,
}

fn value<'a>(company: &'a Company, f: &Figure, key: Option<&str>) -> Value<'a> {
    let at = key.and_then(|key| {
        let d = company.table(f.from)?;
        let row = d.rows.iter().position(|r| r.key == key)?;
        Some((d, row, d.column_index(f.key)?))
    });
    let number = at.and_then(|(d, row, c)| d.rows[row].cell(c).as_f64());
    Value { at, number }
}

/// Why a figure with no cell of its own is blank.
fn blank_reason(company: &Company, f: &Figure, key: Option<&str>) -> String {
    if let Some(e) = &company.errors[f.from as usize] {
        return e.message.clone();
    }
    if company.loading {
        return t("正在读取 SEC 数据…");
    }
    if key.is_none() {
        return t("没有在这一时间窗口内结束的期间");
    }
    company
        .table(f.from)
        .and_then(|d| {
            let missing = d.missing.iter().find(|m| m.key == f.key)?;
            Some(provenance::why(d, &missing.told))
        })
        .filter(|words| !words.is_empty())
        .unwrap_or_else(|| t("服务没有给出此项"))
}

/// Why trailing figures, or any, cannot be had.
fn failure_words(error: &Error, trailing: bool) -> String {
    match error.kind {
        ErrorKind::NoData if trailing => {
            t("没有过去十二个月的数字。境外申报人（20-F、40-F）通常只按年提交带数据的报表，请改看年度。")
        }
        ErrorKind::NoData => t("没有此类数据"),
        ErrorKind::NotFound => t("未在 SEC 找到"),
        ErrorKind::RateLimited => t("SEC 请求过于频繁"),
        ErrorKind::Network => t("无法连接 SEC"),
        ErrorKind::Identity => t("SEC 要求填写联系方式"),
        ErrorKind::Unavailable => t("EDGAR 数据服务不可用"),
        ErrorKind::Timeout => t("数据服务没有响应"),
        ErrorKind::BadRequest | ErrorKind::Parse | ErrorKind::Internal => t("读取失败"),
    }
}

/// What the table and the exports show: the companies and, of the chosen
/// period, each one's row.
struct View<'a> {
    companies: &'a [Company],
    keys: Vec<Option<String>>,
    ends: Vec<Option<NaiveDate>>,
}

impl View<'_> {
    /// Lines down, companies across; values as the service gave them.
    fn matrix(&self) -> Vec<Vec<String>> {
        let inert = |s: &str| if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_owned() };
        let head = |title: String, each: Vec<String>| [vec![title], each].concat();
        let mut out = vec![
            head(t("项目"), self.companies.iter().map(|c| inert(&c.name)).collect()),
            head(t("期间"), self.keys.iter().map(|k| k.as_deref().map(inert).unwrap_or_default()).collect()),
            head(t("期末日期"), self.ends.iter().map(|d| d.map(|d| d.to_string()).unwrap_or_default()).collect()),
            head(t("币种"), self.companies.iter().map(|c| c.currency().map(inert).unwrap_or_default()).collect()),
        ];
        for f in figures() {
            let each = self.companies.iter().zip(&self.keys);
            let each = each.map(|(c, k)| value(c, f, k.as_deref()).number.map(|v| v.to_string()).unwrap_or_default());
            out.push(head(t(f.name), each.collect()));
        }
        out
    }

    fn tsv(&self) -> String {
        self.matrix().iter().map(|row| row.join("\t") + "\n").collect()
    }

    fn csv(&self) -> String {
        let field = |s: &String| {
            if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.clone() }
        };
        self.matrix().iter().map(|row| row.iter().map(field).collect::<Vec<_>>().join(",") + "\r\n").collect()
    }
}

const COLORS: [u32; MOST] = [0x2962ff, 0xf57c00, 0x089981, 0xab47bc, 0xe53965, 0x0097a7];

fn color(i: usize) -> Color32 {
    Color::hex(COLORS[i % MOST]).to32()
}

/// A line of the chart: whose, and a value for each period, oldest first.
struct Series<'a> {
    company: usize,
    name: &'a str,
    values: Vec<Option<f64>>,
    /// Each value's own period end.
    ends: Vec<Option<NaiveDate>>,
}

fn lines(ui: &mut Ui, k: &Palette, name: &str, series: &[Series], periods: &[String], kind: ColumnType) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 240.0), Sense::hover());
    let words = name.to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Image, true, &words));
    let painter = ui.painter_at(rect);
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, k.line.to32()), egui::StrokeKind::Inside);
    let inner = rect.shrink(10.0);
    let present = series.iter().flat_map(|s| s.values.iter().flatten().copied());
    let (low, high) = present.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(v), h.max(v)));
    if !low.is_finite() || periods.is_empty() {
        text::paint(&painter, inner.center(), Align2::CENTER_CENTER, format::MISSING, 13.0, 400, k.muted.to32());
        return;
    }
    let span = if high > low { high - low } else { high.abs().max(1.0) };
    let options = FormatOptions::default();
    let shown = |v: f64| format::number(v, kind, &options);
    let plot = Rect::from_min_max(pos2(inner.left() + 64.0, inner.top() + 6.0), pos2(inner.right() - 8.0, inner.bottom() - 18.0));
    let y = |v: f64| plot.bottom() - ((v - low) / span) as f32 * plot.height();
    let step = plot.width() / periods.len() as f32;
    let x = |i: usize| plot.left() + step * (i as f32 + 0.5);
    for v in [low, low + span / 2.0, low + span] {
        painter.hline(plot.x_range(), y(v), Stroke::new(1.0, k.grid.to32()));
        text::paint(&painter, pos2(plot.left() - 6.0, y(v)), Align2::RIGHT_CENTER, shown(v), 11.0, 400, k.muted.to32());
    }
    if low < 0.0 && high > 0.0 {
        painter.hline(plot.x_range(), y(0.0), Stroke::new(1.0, k.line.to32()));
    }
    for s in series {
        let ink = color(s.company);
        let points: Vec<_> = s.values.iter().enumerate().map(|(i, v)| v.map(|v| pos2(x(i), y(v)))).collect();
        for pair in points.windows(2) {
            if let [Some(a), Some(b)] = pair {
                painter.line_segment([*a, *b], Stroke::new(2.0, ink));
            }
        }
        for p in points.iter().flatten() {
            painter.circle_filled(*p, 2.5, ink);
        }
    }
    let below = inner.bottom();
    for (i, anchor) in [(0, Align2::LEFT_BOTTOM), (periods.len() - 1, Align2::RIGHT_BOTTOM)] {
        let at = if i == 0 { plot.left() } else { plot.right() };
        text::paint(&painter, pos2(at, below), anchor, &periods[i], 11.0, 400, k.muted.to32());
    }
    let hovered = response
        .hover_pos()
        .map(|p| (((p.x - plot.left()) / step).max(0.0) as usize).min(periods.len() - 1));
    if let Some(i) = hovered {
        painter.vline(x(i), plot.y_range(), Stroke::new(1.0, k.cross.to32()));
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(text::rich(&periods[i], 12.0, 600, k.text));
            for s in series {
                let value = s.values[i].map_or_else(|| format::MISSING.to_owned(), shown);
                let end = s.ends[i].map(|d| d.to_string()).unwrap_or_default();
                ui.label(text::rich(format!("{}  {value}  {end}", s.name), 12.0, 500, color(s.company)));
            }
        });
    }
}

impl EdgarUi {
    /// Compares the open company with these too.
    pub fn compare_with(&mut self, companies: &[&str]) {
        for id in companies {
            self.add_to_comparison(id, "");
        }
    }

    /// Annual or trailing figures, how many years back, and the chart's figure
    /// by its key, indexed to 100 or not.
    pub fn set_compare_view(&mut self, trailing: bool, back: usize, figure: &str, indexed: bool) {
        let c = &mut self.compare;
        (c.basis, c.back, c.indexed) = (usize::from(trailing), back, indexed);
        c.figure = figures().position(|f| f.key == figure).unwrap_or(c.figure);
    }

    fn add_to_comparison(&mut self, id: &str, cik: &str) {
        let same = |a: &str| a.eq_ignore_ascii_case(id);
        let others = &self.compare.others;
        if id.is_empty() || same(&self.company) || others.iter().any(|p| same(&p.id)) || others.len() >= MOST - 1 {
            return;
        }
        self.compare.others.push(Pick { id: id.to_owned(), cik: cik.to_owned() });
    }

    fn comparison_queries(&self, id: &str) -> [Query; 4] {
        let period = ["annual", "ttm"][self.compare.basis];
        let ask = |method: &'static str| {
            Query::new(method).with("company", id).with("period", period).with("limit", 40)
        };
        let statement = |s: &str| ask("financials").with("statement", s);
        [statement("income"), statement("balance"), statement("cash_flow"), ask("ratios")]
    }

    fn compared(&mut self) -> Vec<Company> {
        let ids: Vec<(String, String)> = std::iter::once((self.company.clone(), String::new()))
            .chain(self.compare.others.iter().map(|p| (p.id.clone(), p.cik.clone())))
            .collect();
        let mut out: Vec<Company> = Vec::new();
        for (id, cik) in ids {
            let queries = self.comparison_queries(&id);
            let mut c = Company {
                name: id.clone(),
                id,
                cik,
                answers: Default::default(),
                errors: Default::default(),
                loading: false,
                queries,
            };
            for i in 0..4 {
                match self.loader.get(&c.queries[i]) {
                    Slot::Ready(r) => c.answers[i] = Some(r),
                    Slot::Failed(e, _) => c.errors[i] = Some(e),
                    Slot::Loading(_) => c.loading = true,
                }
            }
            let entity = c.answers.iter().flatten().find_map(|a| a.dataset().ok()?.entity.clone());
            if let Some(entity) = entity {
                c.name = entity.tickers.first().cloned().or(entity.name).unwrap_or_else(|| c.name.clone());
                c.cik = entity.cik.unwrap_or_else(|| c.cik.clone());
            }
            // One company under two names (GOOG, GOOGL) is one company.
            if !c.cik.is_empty() && out.iter().any(|o| o.cik == c.cik) {
                self.compare.others.retain(|p| p.id != c.id);
                continue;
            }
            out.push(c);
        }
        out
    }

    /// The companies compared, each but the open one removed by a click, and
    /// the search that adds one.
    fn chooser(&mut self, ui: &mut Ui, k: &Palette, companies: &[Company]) {
        ui.horizontal_wrapped(|ui| {
            for (i, c) in companies.iter().enumerate() {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color(i));
                if i == 0 {
                    ui.label(text::rich(&c.name, 13.0, 600, k.text));
                } else {
                    let remove = tf!("移除 %s", c.name);
                    let button = Button::new(format!("{}  ×", c.name)).name(remove.clone()).tooltip(remove);
                    if ui.add(button).clicked() {
                        self.compare.others.retain(|p| p.id != c.id);
                        ui.ctx().request_repaint();
                    }
                }
                ui.add_space(6.0);
            }
            if companies.len() < MOST {
                let out = TextField::search(&mut self.compare.search, t("添加公司"))
                    .hint(t("名称、代码或 CIK"))
                    .width(220.0)
                    .show(ui);
                if out.response.changed() {
                    self.compare.typed = ui.input(|i| i.time);
                    self.compare.entered = false;
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
                }
            }
        });
        let words = self.compare.search.trim().to_owned();
        if words.is_empty() || companies.len() >= MOST {
            return;
        }
        self.compare.entered |= ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !self.compare.entered && ui.input(|i| i.time) - self.compare.typed < 0.35 {
            return;
        }
        let query = Query::new("search_companies").with("query", words.as_str()).with("limit", 8);
        let Some(response) = self.answer(ui, k, &query) else { return };
        let Ok(d) = response.dataset() else { return };
        if d.rows.is_empty() {
            ui.label(text::rich(t("没有找到"), 12.0, 400, k.muted));
        }
        // Enter takes the symbol typed, or else the first match.
        let ticker_of = |key: &str| d.value(key, "ticker").as_str().unwrap_or("").to_owned();
        let entered = std::mem::take(&mut self.compare.entered);
        let best = d.rows.iter().position(|r| ticker_of(&r.key).eq_ignore_ascii_case(&words)).unwrap_or(0);
        for (i, r) in d.rows.iter().enumerate() {
            let of = |key: &str| d.value(&r.key, key).as_str().unwrap_or("").to_owned();
            let (ticker, cik, name) = (of("ticker"), of("cik"), of("name"));
            let label = if ticker.is_empty() { format!("{name} · CIK {cik}") } else { format!("{name} · {ticker}") };
            if ui.add(Button::new(tf!("添加 %s", label)).ghost()).clicked() || entered && i == best {
                let id = if ticker.is_empty() { cik.clone() } else { ticker };
                self.add_to_comparison(&id, &cik);
                self.compare.search.clear();
                ui.ctx().request_repaint();
            }
        }
    }

    pub(crate) fn compare_page(&mut self, ui: &mut Ui, k: &Palette) {
        let companies = self.compared();
        self.chooser(ui, k, &companies);
        ui.add_space(6.0);
        if companies.len() < 2 {
            EmptyState::new(t("再添加一家公司"))
                .hint(t("用上面的搜索添加 1 至 5 家公司，与当前公司并排比较。"))
                .icon(icons::SEARCH)
                .show(ui);
            return;
        }

        let ends: Vec<(Vec<NaiveDate>, Vec<String>)> = companies.iter().map(Company::ends).collect();
        let dates: Vec<Vec<NaiveDate>> = ends.iter().map(|e| e.0.clone()).collect();
        let years = align(&dates, 12);
        let mut back = self.compare.back;
        ui.horizontal(|ui| {
            let labels = [t("年度"), t("过去十二个月")];
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            Segmented::new(&mut self.compare.basis, &labels, &t("期间")).show(ui);
            let choices: Vec<String> = (0..years.len().clamp(1, BACK))
                .map(|n| if n == 0 { t("最新一期") } else { tf!("%d 年前", n) })
                .collect();
            back = back.min(choices.len() - 1);
            if ui.add(Select::new(&mut back, &choices, t("哪一期"))).changed() {
                self.compare.back = back;
            }
        });
        let slot = years.get(back);
        let view = View {
            companies: &companies,
            keys: (0..companies.len())
                .map(|i| slot.and_then(|s| s[i]).map(|row| ends[i].1[row].clone()))
                .collect(),
            ends: (0..companies.len()).map(|i| slot.and_then(|s| s[i]).map(|row| ends[i].0[row])).collect(),
        };
        let mut currencies: Vec<&str> = companies.iter().filter_map(Company::currency).collect();
        currencies.sort_unstable();
        currencies.dedup();
        let mixed = currencies.len() > 1;

        ui.horizontal(|ui| {
            ui.label(text::rich(
                t("各公司按期末日期对齐。比率中最高的标蓝，最低的标黄；金额不作高低标记。"),
                12.0,
                400,
                k.muted,
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(Button::new("CSV").icon(icons::CSV)).clicked() {
                    let names: Vec<&str> = companies.iter().map(|c| c.name.as_str()).collect();
                    let basis = ["annual", "ttm"][self.compare.basis];
                    let name = format!("compare-{}-{basis}.csv", names.join("-"));
                    self.events.push(Event::SaveCsv { name, text: view.csv() });
                }
                if ui.add(Button::new(t("复制")).icon(icons::COPY)).clicked() {
                    self.events.push(Event::Copy(view.tsv()));
                }
            });
        });
        if mixed {
            let words = tf!("币种不同（%s）：金额不能直接比较，每个金额后注明币种。", currencies.join(&t("、")));
            ui.label(text::rich(words, 12.0, 400, k.amber));
        }
        self.failures(ui, k, &companies);
        // A company with figures, none of them of this time: say where they are.
        for (i, c) in companies.iter().enumerate() {
            if view.keys[i].is_none() && let Some(newest) = ends[i].0.iter().max() {
                let words = tf!("%s 在这一时间窗口内没有期间；它最新的期末是 %s。", c.name, newest);
                ui.label(text::rich(words, 12.0, 400, k.amber));
            }
        }
        self.compare_table(ui, k, &view, mixed);
        let tables: Vec<&Dataset> =
            companies.iter().flat_map(|c| c.answers.iter().flatten()).filter_map(|a| a.dataset().ok()).collect();
        data::quality(ui, k, &tables);
        ui.add_space(12.0);
        self.compare_chart(ui, k, &companies, &ends);
    }

    fn failures(&mut self, ui: &mut Ui, k: &Palette, companies: &[Company]) {
        let trailing = self.compare.basis == 1;
        for c in companies {
            // The income statement's failure speaks for the company; else the first.
            let Some((i, error)) = c.errors.iter().enumerate().find_map(|(i, e)| Some((i, e.as_ref()?))) else {
                continue;
            };
            ui.horizontal_wrapped(|ui| {
                let words = format!("{}: {}", c.name, failure_words(error, trailing));
                ui.label(text::rich(words, 12.0, 400, k.amber)).on_hover_text(&error.message);
                if !matches!(error.kind, ErrorKind::NoData | ErrorKind::NotFound | ErrorKind::Identity)
                    && ui.add(Button::new(t("重试")).name(tf!("重试 %s", c.name)).ghost()).clicked()
                {
                    for (query, failed) in c.queries.iter().zip(&c.errors).skip(i) {
                        if failed.is_some() {
                            self.loader.retry(query, false);
                        }
                    }
                }
            });
            if error.kind == ErrorKind::NoData {
                ui.label(text::rich(&error.message, 11.0, 400, k.muted));
            }
        }
    }

    fn compare_table(&mut self, ui: &mut Ui, k: &Palette, view: &View, mixed: bool) {
        enum Line {
            Ends,
            Group(&'static str),
            Figure(&'static Figure),
        }
        let mut rows = vec![Line::Ends];
        for (group, figures) in &GROUPS {
            rows.push(Line::Group(group));
            rows.extend(figures.iter().map(Line::Figure));
        }
        let companies = view.companies;
        let mut columns = vec![Column::new(t("项目"), 180.0).grow(1.0)];
        columns.extend(companies.iter().map(|c| Column::new(c.name.clone(), 122.0).grow(1.0).right()));
        columns.push(Column::new("", 12.0));
        let label = |i: usize| match &rows[i] {
            Line::Ends => t("期末日期"),
            Line::Group(g) => t(g),
            Line::Figure(f) => t(f.name),
        };
        let options = FormatOptions::default();
        let events = &mut self.events;
        // All of the table's height, so that the page scrolls and not the table.
        let height = 28.0 * rows.len() as f32 + 40.0;
        ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
        ui.set_min_height(height);
        Table::new("compare", t("公司对比"), &columns).row_height(28.0).shrink().show(ui, rows.len(), label, |ui, i, col, _| {
            if col == 0 {
                let weight = if matches!(rows[i], Line::Group(_)) { 600 } else { 400 };
                let ink = if matches!(rows[i], Line::Figure(_)) { k.text } else { k.muted };
                table::cell(ui, &label(i), weight, ink.to32());
                return;
            }
            let at = col - 1;
            let Some(company) = companies.get(at) else { return };
            let key = view.keys[at].as_deref();
            let f = match &rows[i] {
                Line::Group(_) => return,
                Line::Ends => {
                    let end = match view.ends[at] {
                        Some(end) => end.to_string(),
                        None if company.loading => t("读取中"),
                        None => format::MISSING.to_owned(),
                    };
                    let currency = company.currency().unwrap_or("");
                    let words = format!("{end}  {currency}");
                    let response = ui.label(text::rich(&words, 12.0, 600, k.muted));
                    let name = format!("{} {} {words}", company.name, t("期末日期"));
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Label, true, &name));
                    if let Some(key) = key {
                        response.on_hover_text(key);
                    }
                    return;
                }
                Line::Figure(f) => f,
            };
            let v = value(company, f, key);
            let flags = v.at.map_or(&[][..], |(d, row, _)| d.flags(row, f.key));
            let kind = v.at.map_or(f.kind, |(d, _, c)| d.columns[c].kind);
            let mut shown = v.number.map_or_else(|| format::MISSING.to_owned(), |n| format::number(n, kind, &options));
            if mixed && is_amount(kind) && v.number.is_some() {
                shown = format!("{shown} {}", company.currency().unwrap_or("?"));
            }
            if flags.iter().any(|f| f == "restated") {
                shown.push_str(" *");
            }
            // Best and worst, among all the companies that have the figure.
            let mut rank = None;
            if f.better && let Some(mine) = v.number {
                let all: Vec<f64> = companies
                    .iter()
                    .zip(&view.keys)
                    .filter_map(|(c, k)| value(c, f, k.as_deref()).number)
                    .collect();
                let high = all.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let low = all.iter().copied().fold(f64::INFINITY, f64::min);
                if high > low && mine == high {
                    rank = Some((k.accent, t("最高")));
                } else if high > low && mine == low {
                    rank = Some((k.amber, t("最低")));
                }
            }
            // Clear of the column's edge, so that a mark surrounds its figure.
            ui.add_space(6.0);
            if let Some((fill, _)) = &rank {
                ui.painter().rect_filled(ui.max_rect().shrink2(vec2(0.0, 3.0)), 4.0, fill.alpha(0.18).to32());
            }
            let ink = match v.number {
                None => k.muted,
                _ if flags.iter().any(|f| f == "suspect") => k.amber,
                _ => k.text,
            };
            let response = ui.label(text::rich(&shown, 13.0, if rank.is_some() { 600 } else { 400 }, ink));
            let response = ui.interact(response.rect, ui.scope_id().with("value"), Sense::click());
            let word = rank.map(|(_, word)| format!(" ({word})")).unwrap_or_default();
            let name = format!("{} {} {shown}{word}", company.name, t(f.name));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, &name));
            match v.at {
                Some((d, row, c)) => provenance::attach(response, k, d, row, c, events),
                None => {
                    response.on_hover_text(blank_reason(company, f, key));
                }
            }
        });
        });
    }

    fn compare_chart(&mut self, ui: &mut Ui, k: &Palette, companies: &[Company], ends: &[(Vec<NaiveDate>, Vec<String>)]) {
        let all: Vec<&Figure> = figures().collect();
        let names: Vec<String> = all.iter().map(|f| t(f.name)).collect();
        let mut chosen = self.compare.figure.min(all.len() - 1);
        ui.horizontal(|ui| {
            ui.label(text::rich(t("走势"), 14.0, 600, k.text));
            if ui.add(Select::new(&mut chosen, &names, t("图表指标")).width(220.0)).changed() {
                self.compare.figure = chosen;
            }
            ui.add(Checkbox::new(&mut self.compare.indexed, t("首个共同期间 = 100")));
        });
        let f = all[chosen];
        let months = if self.compare.basis == 1 { 3 } else { 12 };
        let dates: Vec<Vec<NaiveDate>> = ends.iter().map(|e| e.0.clone()).collect();
        let mut slots = align(&dates, months);
        slots.reverse();
        let indexed = self.compare.indexed;
        let own = companies.iter().find_map(Company::currency);
        let mut left_out = Vec::new();
        let mut series = Vec::new();
        for (i, c) in companies.iter().enumerate() {
            let rows: Vec<Option<usize>> = slots.iter().map(|s| s[i]).collect();
            let values: Vec<Option<f64>> = rows
                .iter()
                .map(|row| row.and_then(|row| value(c, f, Some(&ends[i].1[row])).number))
                .collect();
            if values.iter().all(Option::is_none) {
                if !c.loading {
                    left_out.push(tf!("%s（没有数字）", c.name));
                }
            } else if !indexed && is_amount(f.kind) && c.currency() != own {
                left_out.push(tf!("%s（币种 %s）", c.name, c.currency().unwrap_or("?")));
            } else {
                let ends = rows.iter().map(|row| row.map(|row| ends[i].0[row])).collect();
                series.push(Series { company: i, name: &c.name, values, ends });
            }
        }
        let mut periods: Vec<String> = (0..slots.len())
            .map(|n| {
                let newest = series.iter().filter_map(|s| s.ends[n]).max();
                let any = slots[n].iter().enumerate().filter_map(|(i, r)| Some(ends[i].0[(*r)?])).max();
                newest.or(any).map(|d| d.format("%Y-%m").to_string()).unwrap_or_default()
            })
            .collect();
        let mut kind = f.kind;
        let mut note = None;
        if indexed {
            let values: Vec<_> = series.iter().map(|s| s.values.clone()).collect();
            match index_to_100(&values) {
                Some((base, values)) => {
                    note = Some(tf!("以 %s 前后结束的期间为 100（各公司首个同时为正数的期间）。", periods[base]));
                    for (s, v) in series.iter_mut().zip(values) {
                        match v {
                            Some(v) => s.values = v,
                            None => {
                                left_out.push(tf!("%s（没有正数，无法作基数）", s.name));
                                s.values.clear();
                            }
                        }
                    }
                    series.retain(|s| !s.values.is_empty());
                    for s in &mut series {
                        s.values.drain(..base);
                        s.ends.drain(..base);
                    }
                    periods.drain(..base);
                    kind = ColumnType::Float;
                }
                None => {
                    note = Some(t("没有各公司同时为正数的期间，无法指数化。"));
                    series.clear();
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            for s in &series {
                let (mark, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                ui.painter().hline(mark.x_range(), mark.center().y, Stroke::new(3.0, color(s.company)));
                let currency = companies[s.company].currency().filter(|_| !indexed && is_amount(f.kind));
                let words = currency.map_or_else(|| s.name.to_owned(), |c| format!("{} ({c})", s.name));
                ui.label(text::rich(words, 12.0, 500, k.text));
                ui.add_space(8.0);
            }
        });
        if !left_out.is_empty() {
            let words = tf!("未画出：%s", left_out.join(&t("、")));
            ui.label(text::rich(words, 12.0, 400, k.amber));
        }
        if let Some(note) = note {
            ui.label(text::rich(note, 12.0, 400, k.muted));
        }
        lines(ui, k, &tf!("%s 走势图", names[chosen]), &series, &periods, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(list: &[&str]) -> Vec<NaiveDate> {
        list.iter().map(|d| d.parse().unwrap()).collect()
    }

    #[test]
    fn periods_line_up_by_end_date_not_by_name() {
        // Apple's year ends in September, Microsoft's in June, TSMC's in December.
        let ends = [
            days(&["2026-09-26", "2025-09-27", "2024-09-28"]),
            days(&["2026-06-30", "2025-06-30"]),
            days(&["2025-12-31", "2024-12-31", "2023-12-31"]),
        ];
        assert_eq!(
            align(&ends, 12),
            vec![
                vec![Some(0), Some(0), Some(0)],
                vec![Some(1), Some(1), Some(1)],
                vec![Some(2), None, Some(2)],
            ]
        );
        // A company that has not reported for over a year is not the latest.
        let stale = [days(&["2026-12-31"]), days(&["2025-09-30"])];
        assert_eq!(align(&stale, 12), vec![vec![Some(0), None], vec![None, Some(0)]]);
        // A 53-week year ending days later than the newest's is the same year.
        let weeks = [days(&["2026-09-26", "2025-09-27"]), days(&["2025-10-03"])];
        assert_eq!(align(&weeks, 12)[1], vec![Some(1), Some(0)]);
        assert!(align(&[Vec::new()], 12).is_empty());
    }

    #[test]
    fn trailing_periods_step_by_quarters() {
        let ends = [days(&["2026-09-26", "2026-06-27", "2026-03-28"]), days(&["2026-06-30", "2026-03-31"])];
        assert_eq!(align(&ends, 3), vec![vec![Some(0), None], vec![Some(1), Some(0)], vec![Some(2), Some(1)]]);
    }

    #[test]
    fn indexing_starts_at_the_first_period_all_share() {
        let a = vec![Some(50.0), Some(100.0), Some(150.0)];
        let b = vec![None, Some(-5.0), Some(10.0)];
        let c = vec![None, None, None];
        let (base, out) = index_to_100(&[a.clone(), vec![None, Some(20.0), Some(30.0)], c]).unwrap();
        assert_eq!(base, 1);
        assert_eq!(out[0], Some(vec![None, Some(100.0), Some(150.0)]));
        assert_eq!(out[1], Some(vec![None, Some(100.0), Some(150.0)]));
        assert_eq!(out[2], None);
        // A loss is no base.
        assert_eq!(index_to_100(&[a.clone(), b]).unwrap().0, 2);
        assert!(index_to_100(&[vec![Some(1.0), None], vec![None, Some(1.0)]]).is_none());
    }
}
