//! Nothing in the app may build an exchange client: live trading is not
//! connected until the known faults of `crates/trading` are fixed. Whoever
//! connects it has to take this test away on purpose.

use std::{fs, path::Path};

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((path.display().to_string(), fs::read_to_string(&path).unwrap()));
        }
    }
}

#[test]
fn no_code_of_the_app_makes_an_exchange_client() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["src", "../app/src"] {
        sources(&here.join(dir), &mut files);
    }
    assert!(files.len() > 50, "the sources were not found");
    for (path, text) in &files {
        for call in ["trading::Client", "trading::client", "trading::{Client", "rb_exness"] {
            assert!(!text.contains(call), "{path} uses {call}: live trading is not connected yet");
        }
    }
}
