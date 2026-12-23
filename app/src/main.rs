#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    mac::run()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Work desktop requires macOS");
    std::process::exit(1)
}
