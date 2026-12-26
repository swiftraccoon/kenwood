//! Native libraries for the optional ARM emulator.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    // GCC can lower the bundled ARM backend's 16-byte compare-and-exchange
    // to __atomic_compare_exchange_16 on AArch64 and x86-64 GNU/Linux.
    if std::env::var_os("CARGO_FEATURE_UNICORN").is_some()
        && matches!(
            std::env::var("CARGO_CFG_TARGET_ARCH").as_deref(),
            Ok("aarch64" | "x86_64")
        )
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
    {
        println!("cargo::rustc-link-lib=atomic");
        // Unit tests link this package directly. With --as-needed, the
        // library must also appear after the static Unicorn archive.
        println!("cargo::rustc-link-arg=-latomic");
    }
}
