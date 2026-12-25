# Work of others in this repository

- **OpenBar** (MIT), https://github.com/margbug01/OpenBar: Stork Market is a port of it from Go to Rust.
- **order-flow-screener** (Apache 2.0), https://github.com/zadescoxp/order-flow-screener at `d65197f`:
  part of the order flow code comes from it. It was rewritten from TypeScript to Go with changes in
  OpenBar, and from Go to Rust with changes here.
- **edgartools** (MIT), https://github.com/dgunning/edgartools: the EDGAR service is built on it, and
  `python/tests/recorded` holds filings recorded by that project.

Libraries fetched by Cargo and uv keep their own licences; `Cargo.lock` and `python/uv.lock` list them.
