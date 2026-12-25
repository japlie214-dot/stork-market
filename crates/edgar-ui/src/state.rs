//! What is on screen while there is no data: loading and each way of failing.

use egui::Ui;
use rb_edgar::{Error, ErrorKind, Response};
use rb_lang::{t, tf};
use rb_ui::kit::{Button, EmptyState, Palette, icons, skeleton_rows, spinner, text};

use crate::load::{Query, Slot};
use crate::{EdgarUi, Event};

impl EdgarUi {
    /// The answer to `query`, or its loading or failure state drawn in `ui`.
    pub(crate) fn answer(&mut self, ui: &mut Ui, k: &Palette, query: &Query) -> Option<std::sync::Arc<Response>> {
        match self.loader.get(query) {
            Slot::Ready(response) => Some(response),
            Slot::Loading(progress) => {
                let starting = self.starting();
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    spinner(ui, 16.0);
                    let words = if starting { t("正在启动 EDGAR 数据服务…") } else { t("正在读取 SEC 数据…") };
                    ui.label(text::rich(words, 13.0, 500, k.text));
                    if let Some(p) = progress {
                        let count = p.total.map_or_else(|| p.done.to_string(), |all| format!("{} / {all}", p.done));
                        ui.label(text::rich(format!("{count}  {}", p.note), 12.0, 400, k.muted));
                    }
                });
                ui.add_space(8.0);
                skeleton_rows(ui, 8, 28.0);
                None
            }
            Slot::Failed(error, at) => {
                let wait = error.retry_after.map_or(0, |s| s.saturating_sub(at.elapsed().as_secs()));
                // Quarters and trailing figures a filer may lack while its years are there.
                let interim = query.params.0.get("period").and_then(|p| p.as_str()).is_some_and(|p| p != "annual");
                if self.failure(ui, k, &error, wait, interim) {
                    self.loader.retry(query, false);
                }
                None
            }
        }
    }

    /// Whether the service has yet to say hello.
    fn starting(&mut self) -> bool {
        matches!(self.loader.get(&Query::new("hello")), Slot::Loading(_))
    }

    /// Draws a failure; true when the user asks to try again.
    fn failure(&mut self, ui: &mut Ui, k: &Palette, error: &Error, wait: u64, interim: bool) -> bool {
        use ErrorKind::*;
        let (title, hint) = match error.kind {
            Identity => (
                t("SEC 要求填写联系方式"),
                t("SEC 只向留下姓名和邮箱的客户端提供文件。请在设置的“数据源”中填写。"),
            ),
            RateLimited if wait > 0 => (t("SEC 请求过于频繁"), tf!("请在 %d 秒后重试。", wait)),
            RateLimited => (t("SEC 请求过于频繁"), t("请稍后重试。")),
            Network => (t("无法连接 SEC"), t("请检查网络连接后重试。")),
            NotFound => (t("未在 SEC 找到"), t("它可能不向 SEC 申报。请在上方按名称、代码或 CIK 搜索。")),
            NoData if interim => (
                t("没有期中数字"),
                t("SEC 的结构化数据中没有这家公司的季度或半年数字。境外申报人（20-F、40-F）的期中报告（6-K）大多不带数据。请改看年度。"),
            ),
            NoData => (t("没有此类数据"), t("该申报人没有提交过可读取的此类数据。")),
            Unavailable => (t("EDGAR 数据服务不可用"), t("请确认已安装 Python 或 uv，然后重试。")),
            Timeout => (t("数据服务没有响应"), t("请重试。")),
            BadRequest | Parse | Internal => (t("读取失败"), t("数据服务无法完成这个请求。")),
        };
        let mut state = EmptyState::new(title).hint(hint).icon(match error.kind {
            Identity => icons::GEAR,
            NotFound | NoData => icons::SEARCH,
            _ => icons::REFRESH,
        });
        if error.kind == Identity {
            state = state.action(t("打开设置"));
        }
        if state.show(ui).is_some() {
            self.events.push(Event::OpenSettings);
        }
        let mut retry = false;
        ui.vertical_centered(|ui| {
            // The service's own words, for a report.
            if !matches!(error.kind, Identity | NotFound) {
                ui.add(egui::Label::new(text::rich(&error.message, 11.0, 400, k.muted)).wrap());
                ui.add_space(8.0);
            }
            if wait > 0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
            // A contact is given in Settings, which asks again by itself.
            if !matches!(error.kind, Identity | NotFound | NoData) {
                retry = ui.add_enabled(wait == 0, Button::new(t("重试"))).clicked();
            }
        });
        retry
    }
}
