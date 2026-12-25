//! The window without a screen, on `Model::test()`: offline, 600 fake BTCUSDT
//! 1h bars. Controls are found by their accessible names, Go's labels and
//! tooltips; the chart is driven by positions from [`Harness::plot`].
//!
//! ```ignore
//! let mut h = Harness::new();
//! h.click("切换周期");
//! assert!(h.has_text("分钟"));
//! ```

use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, Vec2, vec2};
use egui_kittest::kittest::Queryable;
use rb_core::{Model, host::FakeHost};

use crate::app::App;

pub const SIZE: Vec2 = vec2(1320.0, 820.0);

pub struct Harness {
    pub kit: egui_kittest::Harness<'static, App>,
    /// What left the window.
    pub host: FakeHost,
}

impl Harness {
    pub fn new() -> Harness {
        Harness::with(Model::test())
    }

    pub fn with(model: Model) -> Harness {
        Harness::sized(model, SIZE)
    }

    pub fn sized(mut model: Model, size: Vec2) -> Harness {
        let host = FakeHost::default();
        model.host = Box::new(host.clone());
        let kit = egui_kittest::Harness::builder()
            .with_size(size)
            // two clicks of a test are a double click
            .with_step_dt(1.0 / 60.0)
            .with_context_setup(|ctx| rb_ui::kit::theme::apply(ctx, &rb_ui::kit::palette_for(true)))
            .build_ui_state(|ui, app: &mut App| app.frame(ui), App::new(model));
        let mut h = Harness { kit, host };
        h.run();
        h
    }

    pub fn app(&self) -> &App {
        self.kit.state()
    }

    pub fn app_mut(&mut self) -> &mut App {
        self.kit.state_mut()
    }

    /// A few frames: what a click opened is laid out and settled. The window
    /// asks for more on its own (the clock), so this does not wait for quiet.
    pub fn run(&mut self) {
        self.kit.run_steps(4);
    }

    pub fn has(&self, name: &str) -> bool {
        self.kit.query_all_by_label(name).next().is_some()
    }

    /// Whether some control or label reads something holding `text`.
    pub fn has_text(&self, text: &str) -> bool {
        self.kit.query_all_by_label_contains(text).next().is_some()
    }

    /// The words painted in the last frame: what rows drawn by hand read,
    /// which have no label of their own.
    pub fn painted(&self) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        self.kit.output().shapes.iter().for_each(|s| walk(&s.shape, &mut out));
        out
    }

    pub fn rect(&self, name: &str) -> Rect {
        let node = self.kit.query_all_by_label(name).next();
        node.unwrap_or_else(|| panic!("nothing is named {name:?}")).rect()
    }

    pub fn click(&mut self, name: &str) {
        let at = self.rect(name).center();
        self.click_at(at);
    }

    pub fn right_click_at(&mut self, at: Pos2) {
        self.button_at(at, PointerButton::Secondary);
    }

    /// Clicks the last of those named `name`: a dialog's over the window's.
    pub fn click_last(&mut self, name: &str) {
        let at = self.kit.query_all_by_label(name).last().unwrap_or_else(|| panic!("nothing is named {name:?}")).rect().center();
        self.click_at(at);
    }

    pub fn right_click(&mut self, name: &str) {
        let at = self.rect(name).center();
        self.button_at(at, PointerButton::Secondary);
    }

    pub fn hover(&mut self, name: &str) {
        let at = self.rect(name).center();
        self.hover_at(at);
    }

    pub fn hover_at(&mut self, at: Pos2) {
        self.kit.hover_at(at);
        self.run();
    }

    pub fn click_at(&mut self, at: Pos2) {
        self.button_at(at, PointerButton::Primary);
    }

    fn button_at(&mut self, at: Pos2, button: PointerButton) {
        self.kit.hover_at(at);
        self.kit.step();
        self.button(at, button, true);
        self.button(at, button, false);
        self.run();
    }

    fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) {
        let modifiers = self.kit.ctx.input(|i| i.modifiers);
        self.kit.event(Event::PointerButton { pos: at, button, pressed, modifiers });
        self.kit.step();
    }

    /// Two clicks in a row, as a double click.
    pub fn double_click_at(&mut self, at: Pos2) {
        self.kit.hover_at(at);
        self.kit.step();
        for _ in 0..2 {
            self.button(at, PointerButton::Primary, true);
            self.button(at, PointerButton::Primary, false);
        }
        self.run();
    }

    /// Presses at `from`, moves to `to` in two steps and lets go.
    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        self.kit.hover_at(from);
        self.kit.step();
        self.button(from, PointerButton::Primary, true);
        for at in [from.lerp(to, 0.5), to] {
            self.kit.hover_at(at);
            self.kit.step();
        }
        self.button(to, PointerButton::Primary, false);
        self.run();
    }

    /// Turns the wheel `notches` at `at`, up (zooming in) positive.
    pub fn wheel_at(&mut self, at: Pos2, notches: f32) {
        self.kit.hover_at(at);
        self.kit.step();
        self.kit.event(Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, notches),
            modifiers: Modifiers::NONE,
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        });
        self.run();
    }

    pub fn key(&mut self, key: Key) {
        self.key_with(Modifiers::NONE, key);
    }

    pub fn key_with(&mut self, modifiers: Modifiers, key: Key) {
        self.kit.key_press_modifiers(modifiers, key);
        self.run();
    }

    pub fn type_text(&mut self, text: &str) {
        self.kit.event(Event::Text(text.into()));
        self.run();
    }

    /// The place `x`, `y` in the active chart's pane, as the Go tests' clickPlot.
    pub fn xy(&self, x: f32, y: f32) -> Pos2 {
        self.plot().min + vec2(x, y)
    }

    /// Holds `mods` down for what `f` does.
    pub fn holding(&mut self, mods: Modifiers, f: impl FnOnce(&mut Harness)) {
        self.kit.event(Event::ModifiersChanged(mods));
        self.kit.step();
        f(self);
        self.kit.event(Event::ModifiersChanged(Modifiers::NONE));
        self.run();
    }

    /// The candles' pane of the active chart, on the screen.
    pub fn plot(&self) -> Rect {
        let app = self.app();
        app.charts.frame(app.m.active_id()).expect("the chart is drawn").plot
    }
}

impl Default for Harness {
    fn default() -> Self {
        Harness::new()
    }
}

#[cfg(test)]
mod tests {
    use rb_lang::t;

    use super::*;

    fn view(h: &Harness) -> rb_core::chart::View {
        h.app().m.active_cell().view
    }

    #[test]
    fn the_window_shows_the_indicators_button() {
        assert!(Harness::new().has(&t("指标")));
    }

    #[test]
    fn indicators_are_added_from_the_list_and_drawn() {
        let dir = std::env::temp_dir().join(format!("rustbar-ind-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mine.pine"), "//@version=5\nindicator(\"Mine\", overlay=true)\nplot(close, \"c\")\nplotshape(close > open)\nif barstate.islast\n    line.new(bar_index - 5, low, bar_index, high)\n    label.new(bar_index, high, \"hi\")\n").unwrap();
        let mut model = Model::test();
        model.custom.dir = Some(dir.clone());
        let mut h = Harness::with(model);
        let full = h.app().charts.cells.values().next().unwrap().frame.as_ref().unwrap().plot.height();
        h.click(&t("指标"));
        for key in ["ma", "rsi", "pine:mine"] {
            let k = rb_core::indicator::kind_of(key).unwrap();
            let name = if k.custom.is_empty() { t(&k.name) } else { k.name.clone() };
            let listed = if k.custom.is_empty() { k.short.clone() } else { "mine".to_string() };
            h.app_mut().m.ind.query = k.name.clone();
            h.run();
            h.click(&rb_lang::tf!("添加 %s", listed));
        }
        h.click(&t("关闭"));
        let cell = h.app().m.active_cell();
        assert_eq!(cell.indicators.len(), 3);
        for ind in &cell.indicators {
            let s = &cell.series[&ind.id];
            assert!(s.out[0][599].is_finite(), "{}", ind.kind);
        }
        let frame = h.app().charts.cells.values().next().unwrap().frame.as_ref().unwrap();
        assert_eq!(frame.panes.len(), 1);
        assert!(frame.plot.height() < full);
        assert!(h.has_text("RSI") && h.has_text("Mine"));
        // the settings dialog opens from the legend and cancels
        h.hover("MA 5");
        h.kit.query_all_by_label(&t("指标设置")).next().unwrap().click();
        h.run();
        assert!(h.has(&t("恢复默认")));
        h.click(&t("取消"));
        h.hover("MA 5");
        h.kit.query_all_by_label(&t("删除指标")).next().unwrap().click();
        h.run();
        assert_eq!(h.app().m.active_cell().indicators.len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_window_shows_its_parts() {
        let h = Harness::new();
        for name in ["切换品种", "警报", "回放", "选择布局", "图表类型", "图表设置", "公司资料", "打开品种搜索", "新建标签", "时区"] {
            assert!(h.has(&t(name)), "no {name}");
        }
        assert!(h.has(&t("图表")), "the chart");
        assert!(h.has_text("BTC"));
        let plot = h.plot();
        assert!(plot.width() > 700.0 && plot.height() > 600.0, "{plot:?}");
    }

    #[test]
    fn the_wheel_zooms_and_a_drag_pans_and_a_double_click_goes_back() {
        let mut h = Harness::new();
        let at = h.plot().center();
        let start = view(&h);
        h.wheel_at(at, 2.0);
        std::thread::sleep(std::time::Duration::from_millis(400)); // the glide runs out
        h.run();
        assert!(view(&h).spacing > start.spacing, "zoomed in: {:?}", view(&h));
        let zoomed = view(&h);
        h.drag(at, at + vec2(200.0, 0.0));
        assert!(view(&h).offset < zoomed.offset - 10.0, "panned to older bars: {:?} from {zoomed:?}", view(&h));
        assert!(h.has(&t("回到最新")));
        h.double_click_at(at);
        assert_eq!(view(&h).offset, start.offset);
        assert_eq!(view(&h).spacing, start.spacing);
    }

    #[test]
    fn a_drag_on_the_price_axis_scales_until_a_double_click() {
        let mut h = Harness::new();
        let plot = h.plot();
        let axis = egui::pos2(plot.max.x + 40.0, plot.center().y);
        h.drag(axis, axis + vec2(0.0, 100.0));
        assert!(h.app().m.active_cell().scale.manual);
        std::thread::sleep(std::time::Duration::from_millis(400));
        h.double_click_at(axis);
        assert!(!h.app().m.active_cell().scale.manual);
    }

    #[test]
    fn intervals_and_layouts_are_picked_from_the_top_bar() {
        let mut h = Harness::new();
        let four = rb_core::chart::interval_of("4h").unwrap().name();
        h.click(&rb_lang::tf!("顶栏周期 %s", four));
        assert_eq!(h.app().m.active_cell().interval, "4h");
        h.click(&t("选择布局"));
        h.click(&rb_lang::tf!("布局 %s", "4"));
        assert_eq!(h.app().m.shown_cells(), 4);
        let ids = h.app().m.cell_ids();
        let rects: Vec<Rect> = ids.iter().map(|&id| h.app().charts.cells[&id].rect).collect();
        assert!(rects[0].max.x <= rects[2].min.x && rects[0].max.y <= rects[1].min.y, "{rects:?}");
        // the line between the columns drags
        let before = rects[0].width();
        let line = h.rect("splitter-1-0").center();
        h.drag(line, line + vec2(60.0, 0.0));
        assert!(h.app().charts.cells[&ids[0]].rect.width() > before + 40.0);
    }

    #[test]
    fn typing_over_the_chart_opens_the_search_or_the_bar_size() {
        let mut h = Harness::new();
        h.type_text("5");
        assert!(h.app().m.iv_quick.open);
        h.key(Key::Enter);
        assert_eq!(h.app().m.active_cell().interval, "5m");
        h.type_text("e");
        assert!(h.app().m.search.open);
        h.key(Key::Escape); // clears what is typed
        h.key(Key::Escape);
        assert!(!h.app().m.search.open);
    }

    #[test]
    fn the_watchlist_and_the_tabs_change_the_market() {
        let mut h = Harness::new();
        h.click("ETH/USDT");
        assert_eq!(h.app().m.active_cell().symbol, "ETHUSDT");
        h.key(Key::Space);
        assert_eq!(h.app().m.active_cell().symbol, "SOLUSDT");
        h.click(&t("新建标签"));
        h.click(&t("快速创建"));
        assert!(h.app().m.search.open, "a new tab asks for its market first");
        h.click("BNBUSDT · Binance");
        assert_eq!(h.app().m.tabs.len(), 2);
        assert_eq!(h.app().m.active_cell().symbol, "BNBUSDT");
    }

    #[test]
    fn the_chart_menu_copies_the_price_and_resets() {
        let mut h = Harness::new();
        let at = h.plot().center();
        h.drag(at, at + vec2(300.0, 0.0));
        h.button_at(at, PointerButton::Secondary);
        h.click(&t("重置图表"));
        assert_eq!(view(&h).offset, h.app().m.home());
        h.button_at(at, PointerButton::Secondary);
        let copy = h.kit.query_all_by_label_contains(&t("复制价格 %s").replace("%s", "")).next().expect("the price's row").rect();
        h.click_at(copy.center());
        assert_eq!(h.host.log.lock().texts.len(), 1);
    }

    #[test]
    fn a_chart_with_no_bars_says_so() {
        let mut h = Harness::new();
        let id = h.app().m.active_id();
        h.app_mut().m.cell_mut(id).unwrap().bars = Default::default();
        h.run();
        assert!(h.has_text("BTC"));
        h.app_mut().m.cell_mut(id).unwrap().err = "offline".into();
        h.run();
        assert!(h.has_text(&t("K 线没加载上")) && h.has_text("offline") && h.has(&t("重试")));
    }
}
