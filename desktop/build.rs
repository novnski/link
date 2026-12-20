fn main() {
    println!("cargo:rerun-if-changed=native/host.m");
    println!("cargo:rerun-if-changed=native/symbols.h");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .file("native/host.m")
        .flag_if_supported("-Werror=return-type")
        .flag("-fobjc-arc")
        .flag("-mmacosx-version-min=11.0")
        .flag("-fblocks")
        .compile("link_host");
    for name in ["AppKit", "QuartzCore", "CoreGraphics"] {
        println!("cargo:rustc-link-lib=framework={name}");
    }
}
