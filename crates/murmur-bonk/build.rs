//! Needs the headers and libraries that come with llama.cpp.

fn main() {
    println!("cargo:rerun-if-changed=src/encoder.c");
    cc::Build::new().file("src/encoder.c").compile("encoder");
    for library in ["mtmd", "llama", "ggml", "ggml-base"] {
        println!("cargo:rustc-link-lib={library}");
    }
}
