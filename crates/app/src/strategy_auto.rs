//! strategy_live.go's and strategy_runs.go's views: the automatic trading
//! dialog (settings, runs, records). Owner: strategy runs.
//!
//! Paper trading only, and every page says so.

use egui::{Grid, RichText, ScrollArea, Ui, vec2};
use rb_core::{
    strategy_journal::AUTO_ORDERS_ARCHIVE_LIMIT,
    strategy_live::{AutoTradeRuntime, DEFAULT_SIGNAL_MESSAGE, SIGNAL_PLACEHOLDERS},
    strategy_runs::{AutoOrderLog, auto_order_cumulative_pnl, auto_order_time, non_empty, run_time_text, signed_amount_no_unit},
};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, Dialog, TextField, text, theme};

use crate::app::App;

const SIZES: [f64; 4] = [0.1, 0.25, 0.5, 1.0];
const TABS: [&str; 3] = ["设置", "运行管理", "自动交易记录"];

/// Opens the dialog on the strategy shown in the tester.
pub fn open(app: &mut App, ind_id: i64) {
    let m = &mut app.m;
    if ind_id > 0 {
        m.set.auto_trade.ind_id = ind_id;
    }
    let max = m.set.auto_trade.max_orders;
    m.strategy.auto.max_text = if max > 0 { max.to_string() } else { String::new() };
    m.strategy.auto.trade.dialog = true;
    m.publish_ui();
}

fn muted(ui: &Ui, words: impl Into<String>) -> RichText {
    text::rich(words.into(), 12.0, 400, theme::palette(ui.ctx()).muted)
}

fn warn(ui: &Ui, words: impl Into<String>) -> RichText {
    text::rich(words.into(), 12.0, 600, theme::palette(ui.ctx()).down)
}

fn heading(ui: &mut Ui, words: &str) {
    let k = theme::palette(ui.ctx());
    ui.separator();
    ui.label(text::rich(t(words), 13.0, 600, k.text));
}

/// One labelled line of the form.
fn row(ui: &mut Ui, label: &str, controls: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let words = muted(ui, t(label));
        ui.add_sized(vec2(84.0, 20.0), egui::Label::new(words));
        controls(ui);
    });
}

pub fn dialog(app: &mut App, ctx: &egui::Context) {
    if !app.m.strategy.auto.trade.dialog {
        return;
    }
    let out = Dialog::new("strategy-auto", t("策略模拟自动交易")).width(720.0).stays_on_outside_click().show(ctx, |ui| {
        let line = t("仅模拟交易：订单只记在本机的模拟账户里，不会向任何交易所下单。");
        ui.label(warn(ui, line));
        ui.horizontal(|ui| {
            for (i, name) in TABS.iter().enumerate() {
                if ui.add(Button::new(t(name)).ghost().selected(app.m.strategy.auto.tab == i)).clicked() {
                    app.m.strategy.auto.tab = i;
                }
            }
        });
        let height = (ui.ctx().content_rect().height() - 190.0).clamp(120.0, 520.0);
        let mut body = ScrollArea::vertical().id_salt("strategy-auto-body").max_height(height).auto_shrink([false, true]);
        if std::mem::take(&mut app.strategy.scroll_top) {
            body = body.vertical_scroll_offset(0.0);
        }
        body.show(ui, |ui| match app.m.strategy.auto.tab {
            1 => runs(app, ui),
            2 => records(app, ui),
            _ => settings(app, ui),
        });
    });
    if out.close {
        app.m.strategy.auto.trade.dialog = false;
        app.m.save();
    }
}

fn size_controls(ui: &mut Ui, mode: &mut String, pct: &mut f64, amount: &mut String) {
    row(ui, "方式", |ui| {
        let fixed = mode == "fixed";
        if ui.add(Button::new(t("百分比")).ghost().selected(!fixed)).clicked() {
            *mode = "percent".into();
        }
        if ui.add(Button::new(t("固定数量")).ghost().selected(fixed)).clicked() {
            *mode = "fixed".into();
        }
    });
    if mode == "fixed" {
        row(ui, "数量", |ui| {
            TextField::new(amount, t("数量")).width(160.0).show(ui);
        });
    } else {
        row(ui, "仓位", |ui| {
            for p in SIZES {
                if ui.add(Button::new(rb_core::paper_live::size_text(p)).ghost().selected((*pct - p).abs() < 1e-9)).clicked() {
                    *pct = p;
                }
            }
        });
    }
}

fn settings(app: &mut App, ui: &mut Ui) {
    let note = t("只对新收盘 K 线的信号下单。每次启动都需要重新点击「启动自动交易」，重启程序不会自动下单。");
    ui.label(muted(ui, note));
    heading(ui, "选择自动交易策略");
    ui.horizontal(|ui| {
        if let Some(i) = super::picker(app, ui, app.m.set.auto_trade.ind_id)
            && let Some(choice) = app.m.strategy_choices().get(i)
        {
            app.m.choose_strategy(choice, true);
        }
        if let Some((symbol, interval)) = app.m.c().map(|c| (c.symbol.clone(), c.interval.clone())) {
            ui.label(muted(ui, format!("{symbol} {interval}")));
        }
    });
    let at = &app.m.strategy.auto.trade;
    if at.on {
        ui.label(tf!("运行中 · 已处理 %d 笔 · %s", at.orders, at.last_message));
    }
    if !at.error.is_empty() {
        let e = at.error.clone();
        ui.label(warn(ui, e));
    }

    heading(ui, "下单数量");
    let paper = &app.m.set.paper.acct;
    let account = tf!("模拟账户：现金 %s · 杠杆 %s", format!("{:.2}", paper.cash), rb_core::paper_live::leverage_text(paper.leverage));
    ui.label(muted(ui, account));
    let cfg = &mut app.m.set.auto_trade;
    size_controls(ui, &mut cfg.size_mode, &mut cfg.size_pct, &mut cfg.amount);
    ui.label(muted(ui, t("只限制新增开仓；达到上限后仍会处理平仓信号，不会停止策略。")));
    row(ui, "下单上限", |ui| {
        TextField::new(&mut app.m.strategy.auto.max_text, t("下单上限")).width(96.0).show(ui);
    });
    ui.checkbox(&mut app.m.set.auto_trade.allow_short, t("跟随空头信号"));

    heading(ui, "止盈止损");
    ui.label(muted(ui, t("留空则使用策略脚本 strategy.exit 的价格；脚本没给就不设。")));
    row(ui, "止损价", |ui| {
        TextField::new(&mut app.m.set.auto_trade.sl, t("止损价")).hint(t("自动")).width(160.0).show(ui);
    });
    row(ui, "止盈价", |ui| {
        TextField::new(&mut app.m.set.auto_trade.tp, t("止盈价")).hint(t("自动")).width(160.0).show(ui);
    });

    heading(ui, "通知");
    ui.label(muted(ui, t("模拟订单完成后通知。")));
    ui.checkbox(&mut app.m.set.trade_notify.on, t("桌面通知"));
    row(ui, "Webhook", |ui| {
        TextField::new(&mut app.m.set.trade_notify.webhook, "Webhook").hint("https://").width(420.0).show(ui);
    });

    heading(ui, "策略信号警报");
    ui.label(muted(ui, t("只发策略信号，不发实盘成交；可自定义消息模板，发送时自动替换 {{参数}}。")));
    ui.label(warn(ui, t("{{live_amount}} 按模拟账户计算；接收端若据此真实下单，请自行核对。")));
    ui.label(warn(ui, t("只要开启，信号出现时即按设置推送 Webhook，运行中的策略也不会暂停；接收端若同时直接下单，请自行核对是否重复成交。")));
    ui.checkbox(&mut app.m.set.auto_trade.signal_hook, t("信号出现时发送 Webhook"));
    row(ui, "信号地址", |ui| {
        TextField::new(&mut app.m.set.auto_trade.signal_webhook, t("信号地址")).hint("https://").width(420.0).show(ui);
    });
    row(ui, "信号内容", |ui| {
        TextField::new(&mut app.m.set.auto_trade.signal_message, t("信号内容")).hint(DEFAULT_SIGNAL_MESSAGE).rows(4).width(520.0).show(ui);
    });
    ui.label(muted(ui, tf!("可用参数：%s", SIGNAL_PLACEHOLDERS)));
    if !app.m.strategy.auto.trade.signal_msg.is_empty() {
        let words = app.m.strategy.auto.trade.signal_msg.clone();
        ui.label(muted(ui, words));
    }

    heading(ui, "模拟发送测试");
    ui.label(muted(ui, t("仅发送测试消息；接收端可能执行真实交易，请勿使用交易回调地址测试")));
    row(ui, "模拟信号", |ui| {
        let exit = app.m.strategy.auto.trade.sim_kind == "exit";
        for (kind, label, chosen) in [("entry", "开仓", !exit), ("exit", "平仓", exit)] {
            if ui.add(Button::new(t(label)).ghost().selected(chosen)).clicked() {
                app.m.strategy.auto.trade.sim_kind = kind.into();
                app.m.strategy.auto.trade.sim_preview.clear();
            }
        }
        if ui.add(Button::new(t("生成预览"))).clicked() {
            app.m.build_sim_signal_preview();
        }
        if ui.add(Button::new(t("模拟发送"))).clicked() {
            app.m.send_sim_signal();
        }
    });
    row(ui, "预览内容", |ui| {
        TextField::new(&mut app.m.strategy.auto.trade.sim_preview, t("预览内容")).rows(3).width(520.0).show(ui);
    });
    ui.label(muted(ui, app.m.strategy.auto.trade.sim_status.clone()));

    ui.separator();
    ui.horizontal(|ui| {
        if app.m.strategy.auto.trade.on {
            if ui.add(Button::new(t("停止自动交易")).danger()).clicked() {
                app.m.disarm_auto_trade();
            }
        } else if ui.add(Button::new(t("启动自动交易")).primary()).clicked() {
            start(app);
        }
    });
}

/// Arms the current chart's run and shows the paper account's positions.
fn start(app: &mut App) {
    // The one account there is, whatever an imported setting names.
    app.m.set.auto_trade.account_id = app.m.default_auto_account_id();
    app.m.arm_auto_trade();
    if app.m.strategy.auto.trade.on {
        app.m.set.paper.on = true;
        app.m.strategy.auto.tab = 1;
        app.m.save();
    }
}

fn runs(app: &mut App, ui: &mut Ui) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(text::rich(t("运行中的策略"), 13.0, 600, theme::palette(ui.ctx()).text));
        ui.label(muted(ui, tf!("%d 个", app.m.running_auto_runs().len())));
    });
    ui.label(muted(ui, t("每个策略独立启停，使用各自启动时的仓位与止盈止损；同一品种只能有一个运行。")));
    journal_warning(app, ui);
    let list = app.m.all_auto_runs();
    if list.is_empty() {
        ui.label(muted(ui, t("暂无运行记录。在「设置」页选择策略并启动后，会显示在这里。")));
    }
    for ix in list {
        // Deleting shifts the runs after it: look again next frame.
        if ix > app.m.strategy.auto.runs.len() {
            break;
        }
        let (count, last, message) = app.m.auto_run_activity(ix);
        let run: AutoTradeRuntime = app.m.run_at(ix).clone();
        let mut status = app.m.auto_run_status(ix);
        if run.on && run.error.is_empty() && run.wait.is_empty() && !message.is_empty() {
            status = message;
        }
        let (count, last) = if count > 0 { (count, last) } else { (run.orders, run.last_at) };
        let k = theme::palette(ui.ctx());
        ui.push_id(&run.key, |ui| {
            ui.group(|ui| {
                ui.label(text::rich(non_empty(&[&run.strategy, &run.symbol, &run.interval]), 12.5, 600, k.text));
                let line = tf!("%s · %s · %s · %s", status, app.m.auto_account_label(&run.account_id), tf!("%d 笔", count), run_time_text(last));
                ui.label(text::rich(line, 11.0, 400, if run.on { k.up } else { k.muted }));
                ui.horizontal(|ui| {
                    if ui.add(Button::new(t("编辑"))).clicked() {
                        app.m.edit_auto_run(ix);
                    }
                    if run.on {
                        if ui.add(Button::new(t("停止"))).clicked() {
                            app.m.stop_run(ix);
                        }
                    } else {
                        if ui.add(Button::new(t("启动")).primary()).clicked() {
                            app.m.start_run(ix);
                            if app.m.run_at(ix).on {
                                app.m.set.paper.on = true;
                            }
                        }
                        if ui.add(Button::new(t("删除"))).clicked() {
                            app.m.delete_auto_run(ix);
                        }
                    }
                });
                if run.edit_open && ix <= app.m.strategy.auto.runs.len() {
                    editor(app, ui, ix);
                }
            });
        });
    }

    heading(ui, "添加策略");
    let candidates = app.m.auto_candidates();
    if candidates.is_empty() {
        ui.label(muted(ui, t("该账户在当前图表中没有可添加的策略。")));
        return;
    }
    let mut intervals: Vec<String> = candidates.iter().map(|c| c.interval.clone()).collect();
    intervals.sort_by_key(|k| rb_core::chart::interval_of(k).map_or(i64::MAX, |v| v.ms));
    intervals.dedup();
    if !intervals.contains(&app.m.strategy.auto.add_interval) {
        app.m.strategy.auto.add_interval.clear();
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(muted(ui, t("周期筛选")));
        for key in std::iter::once(String::new()).chain(intervals) {
            let label = if key.is_empty() { t("全部") } else { rb_core::chart::interval_of(&key).map_or_else(|| key.clone(), |v| v.name()) };
            if ui.add(Button::new(label).ghost().selected(app.m.strategy.auto.add_interval == key)).clicked() {
                app.m.strategy.auto.add_interval = key;
            }
        }
    });
    let filter = app.m.strategy.auto.add_interval.clone();
    let count = candidates.iter().filter(|c| filter.is_empty() || c.interval == filter).count();
    ui.label(muted(ui, tf!("%s · 可添加策略（%d）", app.m.auto_account_label(&app.m.default_auto_account_id()), count)));
    for cand in candidates.into_iter().filter(|c| filter.is_empty() || c.interval == filter) {
        ui.push_id(&cand.key, |ui| {
            ui.horizontal(|ui| {
                ui.label(non_empty(&[&cand.strategy, &cand.symbol, &cand.interval]));
                if ui.add(Button::new(t("添加")).primary()).clicked() {
                    app.m.add_candidate(cand.clone());
                    app.m.set.paper.on = true;
                    app.strategy.scroll_top = true;
                }
            });
        });
    }
}

/// The run's settings, edited as a draft and used from its next start.
fn editor(app: &mut App, ui: &mut Ui, ix: usize) {
    ui.separator();
    ui.label(muted(ui, t("修改后需重新启动该策略才会生效；编辑时已停止运行。")));
    let run = app.m.run_at_mut(ix);
    let d = &mut run.edit_draft;
    size_controls(ui, &mut d.size_mode, &mut d.size_pct, &mut d.amount);
    row(ui, "止损", |ui| {
        TextField::new(&mut d.sl, t("止损")).width(160.0).show(ui);
    });
    row(ui, "止盈", |ui| {
        TextField::new(&mut d.tp, t("止盈")).width(160.0).show(ui);
    });
    row(ui, "开仓上限", |ui| {
        TextField::new(&mut run.edit_max, t("开仓上限（平仓不计）")).width(96.0).show(ui);
    });
    let d = &mut run.edit_draft;
    ui.checkbox(&mut d.allow_short, t("允许做空"));
    row(ui, "成交通知", |ui| {
        ui.checkbox(&mut d.notify_on, t("桌面通知"));
        TextField::new(&mut d.notify_webhook, t("通知 Webhook")).hint("https://").width(300.0).show(ui);
    });
    row(ui, "信号警报", |ui| {
        ui.checkbox(&mut d.signal_hook, t("启用"));
        TextField::new(&mut d.signal_webhook, t("警报地址")).hint("https://").width(300.0).show(ui);
    });
    row(ui, "警报内容", |ui| {
        TextField::new(&mut d.signal_message, t("信号消息模板")).hint(DEFAULT_SIGNAL_MESSAGE).rows(3).width(420.0).show(ui);
    });
    ui.horizontal(|ui| {
        if ui.add(Button::new(t("保存")).primary()).clicked() {
            app.m.save_run_edit(ix);
        }
        if ui.add(Button::new(t("取消"))).clicked() {
            app.m.run_at_mut(ix).edit_open = false;
        }
    });
}

fn journal_warning(app: &mut App, ui: &mut Ui) {
    app.m.load_auto_orders();
    let a = &app.m.strategy.auto;
    if !a.archive_err.is_empty() {
        ui.label(warn(ui, a.archive_err.clone()));
    }
    if !a.orders_err.is_empty() {
        ui.label(warn(ui, tf!("交易记录写入失败：%s；本次信号已暂存内存，写入恢复后会自动补齐。", a.orders_err)));
    }
}

fn records(app: &mut App, ui: &mut Ui) {
    app.m.load_auto_orders();
    let date = app.m.strategy.auto.archive_date.clone();
    if !date.is_empty() && app.m.strategy.auto.archive_orders.is_none() {
        match app.m.load_auto_archive(&date) {
            Ok(rows) => {
                app.m.strategy.auto.archive_orders = Some(rows);
                app.m.strategy.auto.archive_err.clear();
            }
            Err(e) => {
                app.m.strategy.auto.archive_orders = Some(Vec::new());
                app.m.strategy.auto.archive_err = tf!("历史存档读取失败：%s", e);
            }
        }
    }
    let rows = if date.is_empty() { app.m.strategy.auto.orders.clone() } else { app.m.strategy.auto.archive_orders.clone().unwrap_or_default() };
    if date.is_empty() {
        heading(ui, "策略模拟订单记录");
    } else {
        ui.separator();
        ui.label(text::rich(tf!("%s 存档", date), 13.0, 600, theme::palette(ui.ctx()).text));
    }
    ui.horizontal(|ui| {
        ui.label(muted(ui, tf!("%d 条", rows.len())));
        if ui.add(Button::new(t("导出 CSV"))).clicked() {
            app.m.export_auto_orders_csv(&rows);
        }
    });
    let dates = app.m.auto_archive_dates();
    if !dates.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(muted(ui, t("历史存档")));
            let mut pick = None;
            if ui.add(Button::new(t("最近记录")).ghost().selected(date.is_empty())).clicked() {
                pick = Some(String::new());
            }
            for d in dates.iter().take(8) {
                if ui.add(Button::new(d.clone()).ghost().selected(*d == date)).clicked() {
                    pick = Some(d.clone());
                }
            }
            if let Some(d) = pick {
                app.m.strategy.auto.archive_date = d;
                app.m.strategy.auto.archive_orders = None;
            }
        });
    }
    ui.label(muted(ui, tf!("仅记录策略自动镜像的订单，按时间倒序；重启程序后仍保留。超过 %d 条时，较早的整日记录自动存入历史存档。", AUTO_ORDERS_ARCHIVE_LIMIT)));
    journal_warning(app, ui);
    if rows.is_empty() {
        ui.label(muted(ui, t("暂无自动交易订单。")));
    } else {
        table(ui, &rows);
    }
    effective(app, ui);
}

/// What each run trades with and what its webhooks last got.
fn effective(app: &mut App, ui: &mut Ui) {
    let runs = app.m.all_auto_runs();
    heading(ui, "运行参数与推送状态");
    ui.label(muted(ui, t("参数为各运行启动时的快照，互不影响；推送记录显示各策略最近一次信号警报或成交通知的实际内容与结果。")));
    if runs.is_empty() {
        ui.label(muted(ui, t("暂无运行中的策略。")));
    }
    for ix in runs {
        let run = app.m.run_at(ix).clone();
        let entry = app.m.auto_run_entry(ix);
        let (on, url, message) = app.m.signal_alert_settings(&run.key, &entry, &run.symbol, &run.interval);
        let status = app.m.auto_run_status(ix);
        let hook = match (on, url.trim()) {
            (false, _) => t("未启用"),
            (true, "") => t("Webhook 地址未配置"),
            (true, url) => tf!("已启用 · %s", url),
        };
        let message = if message.trim().is_empty() { DEFAULT_SIGNAL_MESSAGE.to_string() } else { message };
        let notify = &app.m.set.trade_notify;
        let webhook = if notify.webhook.trim().is_empty() { t("未填写") } else { notify.webhook.trim().to_string() };
        let notify = tf!("成交通知：桌面 %s · Webhook %s", t(if notify.on { "开" } else { "关" }), webhook);
        let last = app.m.last_auto_hook(&run.key).cloned();
        ui.group(|ui| {
            ui.label(non_empty(&[&run.strategy, &run.symbol, &run.interval]));
            ui.label(muted(ui, tf!("状态：%s · 运行标识：%s", status, run.key)));
            ui.label(muted(ui, tf!("设置参数：%s", rb_core::strategy_runs::auto_params_text(&run.cfg))));
            ui.label(muted(ui, tf!("信号 Webhook：%s", hook)));
            ui.label(muted(ui, tf!("信号内容：%s", short(&message, 400))));
            ui.label(muted(ui, notify));
            let Some(h) = last else {
                ui.label(muted(ui, t("最近推送：暂无记录（未启用或还没有信号/成交）")));
                return;
            };
            let result = if !h.done {
                t("推送中")
            } else if !h.status.is_empty() {
                tf!("推送失败：%s", h.status)
            } else {
                t("已推送")
            };
            let kind = t(if h.kind == "signal" { "信号警报" } else { "成交通知" });
            ui.label(muted(ui, tf!("最近推送（%s · %s）：%s", kind, auto_order_time(&h.time), result)));
            ui.label(muted(ui, tf!("推送内容：%s", short(&h.payload, 400))));
        });
    }
}

fn short(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn table(ui: &mut Ui, rows: &[AutoOrderLog]) {
    let cumulative = auto_order_cumulative_pnl(rows);
    let num = |v: f64| rb_lang::go::format_float((v * 1e8).round() / 1e8, 'f', -1);
    Grid::new("auto-orders").striped(true).num_columns(7).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
        for h in ["时间", "标的 / 策略", "方向", "数量", "价格", "估算盈亏", "累计盈亏"] {
            ui.label(muted(ui, t(h)));
        }
        ui.end_row();
        for (i, o) in rows.iter().take(100).enumerate() {
            ui.label(auto_order_time(&o.time));
            let mut tip = vec![format!("{} · {} · {}", o.strategy, o.signal, o.account), tf!("参数：%s", o.params)];
            if !o.size_basis.is_empty() {
                tip.push(tf!("数量依据：%s", o.size_basis));
            }
            if o.hook_on {
                tip.push(o.hook_id.clone());
            } else {
                tip.push(o.hook_state.clone());
            }
            ui.vertical(|ui| {
                ui.label(format!("{} · {}", o.symbol, o.interval)).on_hover_text(tip.join("\n"));
                if !o.status.is_empty() {
                    let label = if rb_core::strategy_live::is_auto_pending_status(&o.status) { tf!("状态：%s", o.status) } else { tf!("失败原因：%s", o.status) };
                    ui.add(egui::Label::new(muted(ui, label)).truncate()).on_hover_text(o.status.clone());
                }
            });
            ui.label(&o.action);
            ui.label(num(o.amount));
            ui.label(num(o.price));
            ui.label(if o.has_pnl { signed_amount_no_unit(o.pnl) } else { String::new() });
            ui.label(signed_amount_no_unit(cumulative[i]));
            ui.end_row();
        }
    });
}

/// A line over the active chart while a run is armed; clicking opens the runs.
pub fn pill(app: &mut App, ui: &mut Ui, plot: egui::Rect) {
    let n = app.m.running_auto_runs().len();
    if n == 0 {
        return;
    }
    let at = egui::Rect::from_min_size(egui::pos2(plot.center().x - 120.0, plot.min.y + 6.0), vec2(240.0, 24.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at).id_salt("strategy-auto-pill"));
    let words = tf!("模拟自动交易运行中 · %d 个策略", n);
    if child.add(Button::new(words).height(22.0)).clicked() {
        open(app, 0);
        app.m.strategy.auto.tab = 1;
    }
}

#[cfg(test)]
mod tests {
    use rb_core::strategy_runs::AutoOrderLog;
    use rb_lang::{t, tf};

    use crate::testing::Harness;

    #[test]
    fn the_dialog_says_it_is_paper_and_starts_and_stops_a_run() {
        let mut h = Harness::new();
        let id = h.app_mut().m.add_indicator("strat_ma_cross").unwrap();
        super::open(h.app_mut(), id);
        h.run();
        assert!(h.has_text(&t("仅模拟交易：订单只记在本机的模拟账户里，不会向任何交易所下单。")));
        super::start(h.app_mut());
        h.run();
        assert!(h.app().m.strategy.auto.trade.on && h.app().m.set.paper.on);
        h.app_mut().m.strategy.auto.tab = 1;
        h.run();
        h.click(&t("停止"));
        assert!(!h.app().m.strategy.auto.trade.on);
        h.app_mut().m.strategy.auto.tab = 2;
        h.run();
        assert!(h.has_text(&t("暂无自动交易订单。")));
    }

    use rb_core::indicator::kind_of;

    /// The dialog on tab `tab`.
    fn dialog(tab: usize) -> Harness {
        let mut h = Harness::new();
        h.app_mut().m.strategy.auto.trade.dialog = true;
        h.app_mut().m.strategy.auto.tab = tab;
        h.run();
        h
    }

    /// The dialog on tab `tab` with the MA cross on the chart and chosen.
    fn with_strategy(tab: usize) -> Harness {
        let mut h = dialog(tab);
        let id = h.app_mut().m.add_indicator("strat_ma_cross").unwrap();
        h.app_mut().m.set.auto_trade.ind_id = id;
        h.run();
        h
    }

    fn scroll_down(h: &mut Harness) {
        let at = crate::testing::SIZE / 2.0;
        h.kit.hover_at(at.to_pos2());
        h.kit.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -4000.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        });
        h.kit.run_steps(30);
    }

    /// Go's TestAutoDialogSignalMessage and TestAutoTestSignalWarningVisible.
    #[test]
    fn the_settings_show_the_signal_alert_and_the_test_warning() {
        let h = dialog(0);
        for want in ["策略信号警报", "只要开启，信号出现时即按设置推送 Webhook，运行中的策略也不会暂停；接收端若同时直接下单，请自行核对是否重复成交。", "信号地址", "信号内容", "模拟发送测试", "生成预览", "模拟发送", "仅发送测试消息；接收端可能执行真实交易，请勿使用交易回调地址测试"] {
            assert!(h.has_text(&t(want)), "dialog misses {want}");
        }
        assert!(h.has_text(&tf!("可用参数：%s", rb_core::strategy_live::SIGNAL_PLACEHOLDERS)));
    }

    /// Go's TestAutoDialogStrategyPicker.
    #[test]
    fn the_dialogs_picker_adds_and_chooses_a_strategy() {
        let name = |k: &str| t(&kind_of(k).unwrap().name);
        let add = |k: &str| format!("{} · {}", t("添加"), name(k));
        let mut h = dialog(0);
        h.click(&t("选择策略"));
        for k in ["strat_ma_cross", "strat_supertrend", "strat_trend"] {
            assert!(h.has_text(&add(k)), "menu misses {k}");
        }
        h.click(&add("strat_ma_cross"));
        h.run();
        let ids = |h: &Harness| h.app().m.active_cell().indicators.iter().map(|i| i.id).collect::<Vec<_>>();
        let first = ids(&h)[0];
        assert_eq!(h.app().m.set.auto_trade.ind_id, first);
        h.click(&tf!("策略：%s", name("strat_ma_cross")));
        h.click(&add("strat_trend"));
        h.run();
        assert_eq!((ids(&h).len(), h.app().m.set.auto_trade.ind_id), (2, ids(&h)[1]));
        h.click(&tf!("策略：%s", name("strat_trend")));
        h.click_last(&name("strat_ma_cross"));
        h.run();
        assert_eq!((h.app().m.set.auto_trade.ind_id, ids(&h).len()), (first, 2));
    }

    /// Go's TestAutoDialogSimSignal and TestAutoDialogSimControlsRepaint.
    #[test]
    fn the_test_signals_controls() {
        let mut h = with_strategy(0);
        let (preview, send) = (h.rect(&t("生成预览")), h.rect(&t("模拟发送")));
        assert!(send.min.x > preview.min.x && (send.center().y - preview.center().y).abs() <= 4.0);
        h.app_mut().m.strategy.auto.trade.sim_status = "status-from-model".into();
        h.run();
        assert!(h.has_text("status-from-model"));
        scroll_down(&mut h);
        h.click(&t("生成预览"));
        h.run();
        assert!(!h.app().m.strategy.auto.trade.sim_preview.is_empty());
        h.click(&t("平仓"));
        h.run();
        let at = &h.app().m.strategy.auto.trade;
        assert!(at.sim_kind == "exit" && at.sim_preview.is_empty());
    }

    fn row(strategy: &str, action: &str) -> AutoOrderLog {
        AutoOrderLog {
            time: "2026-01-01T00:00:00Z".into(),
            strategy: strategy.into(),
            signal: "LongBreakout".into(),
            action: action.into(),
            symbol: "BTCUSDT".into(),
            interval: "1h".into(),
            amount: 0.002,
            price: 100.0,
            ..Default::default()
        }
    }

    /// The dialog on the records, holding `rows` rather than the folder's.
    fn records_of(rows: Vec<AutoOrderLog>) -> Harness {
        let mut h = dialog(0);
        h.app_mut().m.load_auto_orders();
        h.app_mut().m.strategy.auto.orders = rows;
        h.app_mut().m.strategy.auto.tab = 2;
        h.run();
        h
    }

    /// Go's TestAutoDialogManagerTab and TestAutoDialogTradeLogTab.
    #[test]
    fn the_runs_page_has_no_order_table_and_the_records_no_fee_column() {
        let h = dialog(1);
        for want in ["运行管理", "自动交易记录", "运行中的策略"] {
            assert!(h.has_text(&t(want)), "runs page misses {want}");
        }
        assert!(!h.has_text(&t("导出 CSV")), "the runs page shows the order table");
        let exit = AutoOrderLog { entry: 100.0, side: "long".into(), pnl: 0.02, fee: 0.01, has_pnl: true, price: 110.0, ..row("MA", "平仓") };
        let h = records_of(vec![row("MA", "买入"), exit]);
        for want in [t("导出 CSV"), t("标的 / 策略"), t("估算盈亏"), t("累计盈亏"), "BTCUSDT · 1h".into(), "+0.02".into()] {
            assert!(h.has_text(&want), "records miss {want}");
        }
        assert!(!h.has(&t("手续费")) && !h.has_text("+0.02 USDT"));
    }

    /// Go's TestAutoDialogTradeLogRowHoverShowsFullText.
    #[test]
    fn hovering_a_record_shows_all_of_it() {
        let long = "超级趋势均线交叉加仓策略长名称";
        let mut h = records_of(vec![AutoOrderLog {
            account: "币安真钱主账户A".into(),
            params: "fast=12 slow=26 threshold=0.0045".into(),
            size_basis: "按账户保证金 1000 USDT 与杠杆 5x 计算".into(),
            status: "API 返回 400，订单数量小于最小名义价值 5 USDT".into(),
            ..row(long, "买入")
        }]);
        let fields = [long, "LongBreakout", "币安真钱主账户A", "fast=12 slow=26 threshold=0.0045", "按账户保证金 1000 USDT 与杠杆 5x 计算"];
        let count = |h: &Harness, f: &str| h.painted().iter().filter(|s| s.contains(f)).count();
        let before: Vec<usize> = fields.iter().map(|f| count(&h, f)).collect();
        h.hover("BTCUSDT · 1h");
        h.kit.run_steps(90);
        for (f, n) in fields.iter().zip(before) {
            assert!(count(&h, f) > n, "hover did not show {f}: {:?}", h.painted());
        }
    }

    /// Go's TestAutoOrdersViewShowsDatedArchive and TestAutoArchiveSwitchRepaints.
    #[test]
    fn an_archived_day_is_shown_without_changing_the_journal() {
        let mut h = records_of(vec![row("MA", "买入"), row("MA", "卖出")]);
        let auto = &mut h.app_mut().m.strategy.auto;
        auto.archive_date = "2026-12-08".into();
        auto.archive_orders = Some(vec![row("old", "买入")]);
        h.run();
        assert!(h.has_text(&tf!("%s 存档", "2026-12-08")) && h.has_text(&tf!("%d 条", 1)));
        assert_eq!(h.app().m.strategy.auto.orders.len(), 2);
    }

    /// Go's TestAutoManagerStartStopButtons.
    #[test]
    fn a_runs_row_starts_and_stops_it() {
        let mut h = with_strategy(0);
        super::start(h.app_mut());
        h.run();
        assert!(h.app().m.strategy.auto.trade.on, "{}", h.app().m.strategy.auto.trade.error);
        h.click(&t("停止"));
        h.run();
        assert!(!h.app().m.strategy.auto.trade.on && h.has_text(&t("已停止")));
        h.click(&t("启动"));
        h.run();
        assert!(h.app().m.strategy.auto.trade.on && h.has_text(&t("已启动")));
    }

    /// Go's TestAutoRunEditorSaveAndCancelRepaint.
    #[test]
    fn a_runs_editor_saves_and_cancels() {
        let mut h = with_strategy(0);
        super::start(h.app_mut());
        h.run();
        let hint = t("修改后需重新启动该策略才会生效；编辑时已停止运行。");
        h.click(&t("编辑"));
        h.run();
        assert!(h.app().m.run_at(0).edit_open && h.has_text(&hint));
        scroll_down(&mut h);
        h.click(&t("取消"));
        h.run();
        assert!(!h.app().m.run_at(0).edit_open && !h.has_text(&hint));
        h.app_mut().m.edit_auto_run(0);
        h.run();
        scroll_down(&mut h);
        h.click(&t("固定数量"));
        h.run();
        scroll_down(&mut h);
        h.click(&t("保存"));
        h.run();
        let run = h.app().m.run_at(0);
        assert!(!run.edit_open && run.edit.as_ref().is_some_and(|e| e.size_mode == "fixed"), "{:?}", run.edit);
    }

    /// Go's TestAddCandidateAppearsInRunList and TestAddStrategyIntervalFilter.
    #[test]
    fn a_strategy_is_added_from_the_charts_and_filtered_by_period() {
        let mut h = with_strategy(1);
        assert!(h.has_text(&t("周期筛选")));
        let account = h.app().m.auto_account_label(&h.app().m.default_auto_account_id());
        assert!(h.has_text(&tf!("%s · 可添加策略（%d）", account.clone(), 1)));
        let before = h.app_mut().m.all_auto_runs().len();
        h.app_mut().m.strategy.auto.add_interval = "3m".into();
        h.run();
        assert_eq!(h.app().m.strategy.auto.add_interval, "", "a period no chart has is kept");
        h.click(&t("添加"));
        h.run();
        assert_eq!(h.app_mut().m.all_auto_runs().len(), before + 1);
        assert!(h.has_text(&tf!("%d 个", 1)) && h.has_text("BTCUSDT"));
    }
}
