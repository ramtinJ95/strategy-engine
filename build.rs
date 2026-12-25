// Hash at build time: even a debug executable is much larger than the bake.
// Cover the full source tree so new generator modules cannot silently opt out.
#[cfg(feature = "viewer")]
fn valley_build() {
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};

    fn feed(hash: &mut Sha256, path: &Path) {
        if path.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            entries.sort();
            for entry in entries {
                feed(hash, &entry);
            }
        } else {
            let bytes = fs::read(path).unwrap();
            hash.update(path.as_os_str().as_encoded_bytes());
            hash.update([0]);
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
    }

    let mut hash = Sha256::new();
    for path in [
        "build.rs",
        "Cargo.toml",
        "Cargo.lock",
        "src",
        "assets",
        "scenes/river.jsonl",
    ] {
        println!("cargo::rerun-if-changed={path}");
        feed(&mut hash, Path::new(path));
    }
    let mut config: Vec<_> = std::env::vars_os()
        .filter(|(k, _)| {
            let k = k.to_string_lossy();
            k.starts_with("CARGO_FEATURE_")
                || matches!(k.as_ref(), "TARGET" | "PROFILE" | "CARGO_ENCODED_RUSTFLAGS")
        })
        .collect();
    config.sort();
    hash.update(format!("{config:?}"));
    println!(
        "cargo::rustc-env=VALLEY_BUILD={:02x?}",
        hash.finalize().as_slice()
    );
}

/// List the scripts that come with the game from their folder, so that a new
/// one is a file and no more.
fn scripts() {
    use std::{env, fs, path::PathBuf};
    let folder = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets/scripts");
    println!("cargo::rerun-if-changed=assets/scripts");
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|end| end == "luau"))
        .collect();
    files.sort();
    let entry = |path: &PathBuf| {
        let name = path.file_stem().unwrap().to_str().unwrap();
        format!("({:?}, include_str!({path:?})),", name.replace('-', "_"))
    };
    let list: String = files.iter().map(entry).collect();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("scripts.rs");
    fs::write(out, format!("&[{list}]")).unwrap();
}

fn main() {
    scripts();
    #[cfg(feature = "viewer")]
    valley_build();
    #[cfg(not(feature = "viewer"))]
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(feature = "luau-dispatch")]
    {
        #[path = "src/dispatch/abi.rs"]
        #[allow(dead_code)]
        mod abi;
        println!("cargo::rerun-if-changed=src/dispatch/vm.cpp");
        // Only the optional dispatcher requests this archive via #[link].
        cc::Build::new()
            .cpp(true)
            .std("c++17")
            .cargo_metadata(false)
            .define("DISPATCH_ARGS", abi::ARGS.to_string().as_str())
            .file("src/dispatch/vm.cpp")
            .compile("dispatch_vm");
        println!(
            "cargo::rustc-link-search=native={}",
            std::env::var("OUT_DIR").unwrap()
        );
    }
}
