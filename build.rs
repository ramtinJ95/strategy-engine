fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "luau-dispatch")]
    {
        println!("cargo::rerun-if-changed=src/dispatch/vm.cpp");
        // Only the optional dispatcher requests this archive via #[link].
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .cargo_metadata(false)
            .file("src/dispatch/vm.cpp")
            .compile("dispatch_vm");
        println!(
            "cargo::rustc-link-search=native={}",
            std::env::var("OUT_DIR").unwrap()
        );
    }
}
