// Hash at build time: even a debug executable is much larger than the bake.
// Cover the full source tree so new generator modules cannot silently opt out.
#[cfg(feature = "viewer")]
fn valley_build() {
    use sha2::{Digest, Sha256};
    use std::{fs, path::Path};

    const TEST_ONLY: &[&str] = &[
        "src/test_alloc.rs",
        "src/viewer/drive/tests.rs",
        "src/viewer/drive/survey.rs",
        "src/viewer/drive/effects.rs",
        "src/viewer/drive/streaming.rs",
        "src/viewer/drive/night.rs",
        "src/viewer/drive/custody.rs",
        "src/viewer/drive/uploads.rs",
        "src/viewer/drive/profile.rs",
    ];

    fn excluded(path: &Path) -> bool {
        if path.is_dir() && path.file_name().is_some_and(|name| name == "tests") {
            return true;
        }
        if path.file_name().is_some_and(|name| name == "tests.rs") {
            return true;
        }
        TEST_ONLY.iter().any(|skip| path == Path::new(skip))
    }

    fn feed(hash: &mut Sha256, path: &Path, watch_files: bool) {
        if excluded(path) {
            return;
        }
        if path.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            entries.sort();
            for entry in entries {
                feed(hash, &entry, watch_files);
            }
        } else {
            if watch_files {
                println!("cargo::rerun-if-changed={}", path.display());
            }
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
        "assets",
        "scenes/river.jsonl",
    ] {
        println!("cargo::rerun-if-changed={path}");
        feed(&mut hash, Path::new(path), false);
    }
    feed(&mut hash, Path::new("src"), true);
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
    let content = format!("&[{list}]");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("scripts.rs");
    if fs::read(&out).ok().as_deref() != Some(content.as_bytes()) {
        fs::write(out, content).unwrap();
    }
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
        println!("cargo::rerun-if-changed=src/dispatch/abi.rs");
        let out_dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let archive_name = if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            "dispatch_vm.lib"
        } else {
            "libdispatch_vm.a"
        };
        let archive = out_dir.join(archive_name);
        let fresh = std::fs::metadata(&archive)
            .and_then(|m| m.modified())
            .ok()
            .is_some_and(|built| {
                ["src/dispatch/vm.cpp", "src/dispatch/abi.rs", "build.rs"]
                    .iter()
                    .all(|input| {
                        std::fs::metadata(input)
                            .and_then(|m| m.modified())
                            .is_ok_and(|src| built > src)
                    })
            });
        if !fresh {
            // Only the optional dispatcher requests this archive via #[link].
            cc::Build::new()
                .cpp(true)
                .std("c++17")
                .cargo_metadata(false)
                .define("DISPATCH_ARGS", abi::ARGS.to_string().as_str())
                .file("src/dispatch/vm.cpp")
                .compile("dispatch_vm");
        }
        println!("cargo::rustc-link-search=native={}", out_dir.display());
    }
}
