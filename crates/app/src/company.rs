//! The company window: SEC EDGAR's figures and filings for the market shown,
//! or any filer (`rb-edgar-ui`). Alt+F or the top bar's 公司资料.

use egui::vec2;
use rb_core::host::FileKind;
use rb_edgar::{Client, Params, Settings};
use rb_edgar_ui::{EdgarUi, Event};
use rb_lang::t;
use rb_ui::kit::{Dialog, theme};

use crate::app::App;

#[derive(Default)]
pub struct CompanyUi {
    pub open: bool,
    ui: Option<EdgarUi>,
    /// The symbol the window was opened on.
    shown: String,
}

/// Who the SEC is told asks: the settings', else the environment's.
fn identity(app: &App) -> String {
    let set = crate::settings_view::sec_identity(app);
    if set.is_empty() { std::env::var("EDGAR_IDENTITY").unwrap_or_default() } else { set }
}

/// The service's settings, for whoever starts it.
pub fn settings(app: &App) -> Settings {
    Settings { identity: identity(app), ..Settings::default() }
}

/// Gives a running service the contact as the settings now have it.
pub fn set_identity(app: &mut App) {
    let settings = settings(app);
    // the chart's marks ask through the same service
    app.m.edgar.set_settings(settings.clone());
    if let Some(ui) = app.company.ui.as_mut() {
        ui.set_settings(settings);
    }
}

/// Opens or closes the window on the chart's market.
pub fn toggle(app: &mut App, ctx: &egui::Context) {
    app.company.open = !app.company.open;
    if app.company.open {
        show_company(app, ctx);
    }
}

/// The one client of the EDGAR service, the screens' and the chart marks'.
pub fn client(app: &mut App) -> Client {
    let settings = settings(app);
    app.m.edgar.client(settings)
}

fn screens<'a>(company: &'a mut CompanyUi, client: Client, handle: tokio::runtime::Handle, ctx: &egui::Context) -> &'a mut EdgarUi {
    company.ui.get_or_insert_with(|| {
        // edgartools takes seconds to load: the service starts now, and has
        // it ready by the time a page asks.
        let hello = client.call("hello", Params::new()).send();
        handle.spawn(async move { drop(hello.await) });
        let wake = ctx.clone();
        EdgarUi::new(client, handle, move || wake.request_repaint())
    })
}

/// Starts the EDGAR service once a US stock is on the chart, not before: who
/// charts coins alone never pays for it.
fn warm(app: &mut App, ctx: &egui::Context) {
    if app.company.ui.is_none()
        && app.m.active_cell().symbol.starts_with("US:")
        && let Some(handle) = app.runtime.clone()
    {
        let client = client(app);
        screens(&mut app.company, client, handle, ctx);
    }
}

fn show_company(app: &mut App, ctx: &egui::Context) {
    let Some(handle) = app.runtime.clone() else { return };
    let client = client(app);
    let changed = app.company.shown.clone();
    let ui = screens(&mut app.company, client, handle, ctx);
    let sym = app.m.active_cell().symbol.clone();
    if sym.starts_with("US:") && sym != changed {
        // another company opens on the page last looked at
        let page = ui.page();
        ui.open(&sym);
        ui.go(page);
        app.company.shown = sym;
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    warm(app, ctx);
    if !app.company.open || app.company.ui.is_none() {
        return;
    }
    if let Some(symbol) = app.company.ui.as_mut().and_then(EdgarUi::analysts_wanted) {
        app.m.want_analysts(&symbol, false);
        let (slot, lines) = (app.m.analysts.get(&symbol).cloned(), app.m.set.analyst_lines);
        app.company.ui.as_mut().expect("just asked").set_analysts(slot, lines);
    }
    let k = theme::palette(ctx);
    let size = ctx.content_rect().size();
    // most of the window: the dialog's own bar and margins come off the height
    let height = (size.y - 140.0).max(200.0);
    let out = Dialog::new("company", t("公司资料")).width((size.x - 80.0).max(320.0)).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt("edgar"));
        app.company.ui.as_mut().map(|edgar| edgar.show(&mut body, &k)).unwrap_or_default()
    });
    app.company.open = !out.close;
    let events = out.inner;
    for event in events {
        match event {
            Event::OpenChart(sym) => {
                app.company.open = false;
                let iv = app.m.active_cell().interval.clone();
                app.m.open_synced(&sym, &iv);
                app.m.watch_quotes();
            }
            Event::OpenLink(url) => app.m.host.open_url(&url),
            Event::Copy(text) => app.m.host.copy_text(&text),
            Event::SaveCsv { name, text } => {
                if let Err(e) = app.m.host.save_file(FileKind::Csv, &name, text.as_bytes()) {
                    app.toasts.error(e.to_string());
                }
            }
            Event::RefreshAnalysts(symbol) => app.m.want_analysts(&symbol, true),
            Event::AnalystLines(on) => app.m.set.analyst_lines = on,
            Event::OpenSettings => {
                app.company.open = false;
                crate::bars::open_settings(app, "数据源");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rb_edgar::{Client, Settings, fake::Fake};

    use crate::testing::Harness;

    #[test]
    fn the_company_window_closes_on_escape() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut h = Harness::new();
        let app = h.app_mut();
        app.runtime = Some(rt.handle().clone());
        app.m.edgar.set_client(Client::with(Settings::default(), Fake::recorded()));
        h.click("公司资料");
        assert!(h.app().company.open);
        // Typed beside the fields: it must not reach the chart behind.
        if let Some(id) = h.kit.ctx.memory(|m| m.focused()) {
            h.kit.ctx.memory_mut(|m| m.surrender_focus(id));
        }
        h.type_text("M");
        assert!(!h.app().m.search.open, "typed through the company window");
        h.kit.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.app().company.open);
        h.run();
        h.type_text("M");
        assert!(h.app().m.search.open, "the chart takes no keys any more");
    }
}
