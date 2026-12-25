//! The kit's gallery: `cargo run -p rb-ui --example gallery`, or with
//! `-- --shots <dir>` to save its screenshots.

#![allow(dead_code, unused_imports)]

use rb_ui::kit;


fn main() -> eframe::Result {
    kit::gallery::run(std::env::args().skip(1))
}
