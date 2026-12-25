//! Regenerates the TypeScript types used by the web app. Run from the repository root:
//! `cargo run -p reporter-server --features types --example export-types`

fn main() {
    reporter_server::export_types("web/src/generated").expect("the types can be written");
}
