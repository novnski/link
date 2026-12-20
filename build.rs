fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The single-threaded gateway polls the CLI future on the initial thread.
    // Reserve Unix-sized headroom for unoptimized Windows builds as well.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => println!("cargo:rustc-link-arg=/STACK:8388608"),
            Ok("gnu") => println!("cargo:rustc-link-arg=-Wl,--stack,8388608"),
            _ => {}
        }
    }
}
