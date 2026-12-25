//! What a web page open in the user's browser must not get the local API to do.

mod common;

use common::{drive, send, serve};
use rb_core::Model;

/// A page's `<img src="http://127.0.0.1:19837/api/edgar?...">` sends no
/// `Origin` and the right `Host`: browsers say where it comes from only in
/// `Sec-Fetch-Site`. Let through, any site could have this machine ask the SEC
/// under the user's name until the SEC shuts it out.
#[tokio::test]
async fn a_web_pages_plain_get_is_refused() {
    let mut m = Model::test();
    let addr = serve(&mut m);
    for site in ["cross-site", "same-site"] {
        let headers = format!("Sec-Fetch-Site: {site}\r\nSec-Fetch-Mode: no-cors\r\n");
        for path in ["/api/state", "/api/edgar?method=nothing&company=AAPL", "/api/snapshot.png"] {
            assert_eq!(drive(&mut m, send(&addr, "GET", path, &headers, b"")).await.status, 403, "{site} {path}");
        }
    }
    // typed into the address bar, and a program that says nothing
    for headers in ["Sec-Fetch-Site: none\r\n", ""] {
        assert_eq!(drive(&mut m, send(&addr, "GET", "/api/state", headers, b"")).await.status, 200, "{headers:?}");
    }
}
