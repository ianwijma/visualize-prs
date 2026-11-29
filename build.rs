fn main() {
    // Re-embed the frontend whenever anything under web/ changes.
    println!("cargo:rerun-if-changed=web");
}
