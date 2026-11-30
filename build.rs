fn main() {
    // The target triple this binary is built for: the update check only offers a release that has an asset for it.
    println!("cargo:rustc-env=VPR_TARGET={}", std::env::var("TARGET").expect("cargo sets TARGET"));
    // Re-embed the frontend whenever anything under web/ changes.
    println!("cargo:rerun-if-changed=web");
}
