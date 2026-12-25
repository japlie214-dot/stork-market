#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    rustbar::run::run(std::env::args_os().skip(1))
}
