fn main() {
    std::fs::write(
        concat!(env!("CARGO_MANIFEST_DIR"), "/desktop.d.ts"),
        handoff::declarations(),
    )
    .expect("write desktop declarations");
}
