fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=src/voice/audio.m");
    println!("cargo:rerun-if-changed=Info.plist");
    cc::Build::new()
        .file("src/voice/audio.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("tny_audio");
    println!("cargo:rustc-link-lib=objc");
    for framework in ["AudioToolbox", "AVFoundation", "Foundation"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{root}/Info.plist");
}
