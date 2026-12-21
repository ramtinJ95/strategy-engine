fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "luau-dispatch")]
    {
        println!("cargo::rerun-if-changed=tests/luau_binding/vm.cpp");
        // Only the binding smoke test requests this archive via #[link].
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .cargo_metadata(false)
            .file("tests/luau_binding/vm.cpp")
            .compile("dispatch_vm");
        println!(
            "cargo::rustc-link-search=native={}",
            std::env::var("OUT_DIR").unwrap()
        );
    }
}
