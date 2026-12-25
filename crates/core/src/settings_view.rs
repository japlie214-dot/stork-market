//! settings_view.go: opening the settings dialog, keeping what it was as it
//! opened, 确认 and 取消, the reset buttons: what of it is logic. Owner:
//! settings.

use rb_market as market;

use crate::{
    keys::KeyBinds,
    model::Model,
    settings::OandaSettings,
    style::{Choice, Style, opt},
    twelve::TwelveSettings,
};

/// Those OpenBar speaks, each named in itself.
pub const LANGUAGES: [Choice; 3] = [opt("", "跟随系统"), opt("zh-Hans", "简体中文"), opt("en", "English")];
pub const OANDA_ENVS: [Choice; 2] = [opt("practice", "模拟盘"), opt("live", "实盘")];

/// The settings dialog: open, and what it changes as it was, for 取消.
#[derive(Default)]
pub struct SettingsDialog {
    pub dialog: bool,
    pub editing: bool,
    pub before: Style,
    pub oanda_before: OandaSettings,
    pub before_tq: [String; 2],
    pub ashare_before: market::AShareSource,
    pub twelve_before: TwelveSettings,
    pub before_api: bool,
    pub before_api_port: i64,
    pub ai_scripts_before: bool,
    pub api_port_input: String,
    pub kline_cache_input: String,
    pub keys_before: KeyBinds,
    pub revision: u64,
    // The 下单确认 switches are inverted from the stored skip flags; written
    // back only when 确认 keeps the settings.
    pub confirm_all: bool,
    pub confirm_buy: bool,
    pub confirm_sell: bool,
    pub confirm_close: bool,
    pub confirm_stop: bool,
    pub confirm_cancel: bool,
    pub signal_hook_before: bool,
    pub signal_webhook_before: String,
    pub signal_message_before: String,
    pub lang_before: String,
    pub page: usize,
}

impl Model {}
