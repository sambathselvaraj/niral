fn main() {
    // sqlx embeds the migrations, and cargo would not notice a new one by itself.
    println!("cargo:rerun-if-changed=migrations");
}
