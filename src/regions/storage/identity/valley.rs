//! Disposable built-in valley only. Never sweep custom packages or saves.
use super::{Cache, Canonical, File, Path, Recipe, Result, Section, Store, read_only, recipe_id};
use std::{fs, path::PathBuf};

struct Temporary(PathBuf);

impl Temporary {
    fn new() -> std::io::Result<Self> {
        for n in 0.. {
            let path =
                std::env::temp_dir().join(format!("strategy-valley-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("Removing temporary valley {}: {e}", self.0.display());
        }
    }
}

// Drop after the worker closes SQLite. Other viewers can share the same
// immutable package, but only an unused generation can be collected.
pub(crate) struct Lease {
    _reader: File,
    _temporary: Option<Temporary>,
}

fn lock_file(path: &Path) -> std::io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

fn key(recipe: Recipe, build: &str) -> String {
    let mut id = Section::new("valley");
    build.feed(&mut id);
    recipe.feed(&mut id);
    id.finish()
}

// Bind the complete file to this build, not just its name or SQLite header.
// A partial copy or a renamed package must miss before the worker starts.
fn seal(path: &Path, key: &str) -> Result<String> {
    let info = path.symlink_metadata()?;
    if !info.is_file() || info.len() > 384 << 20 {
        return Err("invalid valley cache file".into());
    }
    let file = File::open(path)?;
    let mut hash = Section::new("valley/package");
    key.feed(&mut hash);
    Ok(hash.file(file)?)
}

fn load(
    dir: &Path,
    key: &str,
    recipe: Recipe,
    renderer: Option<&crate::render::Renderer>,
) -> Result<Cache> {
    let expected = seal(&dir.join("regions.sqlite"), key)?;
    let seal = dir.join("seal");
    let info = seal.symlink_metadata()?;
    if !info.is_file()
        || info.len() != expected.len() as u64
        || fs::read(seal)? != expected.as_bytes()
    {
        return Err("stale or damaged valley cache".into());
    }
    let (store, header) = Store::read(read_only(dir)?)?;
    if recipe_id(header.recipe)? != recipe_id(recipe)? {
        return Err("wrong river recipe".into());
    }
    let cache = Cache::from_store(store, header, renderer)?;
    cache.worker.navigation()?;
    Ok(cache)
}

// The root publication lock excludes every live baker. Clean abandoned
// work even on a cache hit, but never touch a reader's published database.
fn remove_staging(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("bake-")
            && (name.ends_with(".sqlite") || name.ends_with(".sqlite-journal"))
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn sweep(root: &Path, keep: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let dir = entry.path();
        if dir == keep || !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name
            .strip_prefix("river-v1-")
            .or_else(|| name.strip_prefix("river-"))
        else {
            continue;
        };
        if id.len() != 64 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let reader = lock_file(&dir.join("readers"))?;
        match reader.try_lock() {
            Err(fs::TryLockError::WouldBlock) => continue,
            Err(e) => return Err(e.into()),
            Ok(()) => drop(reader),
        }
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

fn package(
    root: &Path,
    recipe: Recipe,
    build: &str,
    renderer: Option<&crate::render::Renderer>,
) -> Result<(Cache, File)> {
    let key = key(recipe, build);
    let dir = root.join(format!("river-{key}"));
    fs::create_dir_all(root)?;
    // Serialize only opening, publication and collection, never gameplay.
    let publish = lock_file(&root.join("publish.lock"))?;
    publish.lock()?;
    fs::create_dir_all(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err("expected valley cache directory".into());
    }
    remove_staging(&dir)?;
    let reader = lock_file(&dir.join("readers"))?;
    let path = dir.join("regions.sqlite");
    let cache = match load(&dir, &key, recipe, renderer) {
        Ok(cache) => cache,
        Err(e) => {
            if path.try_exists()? {
                eprintln!("Rebuilding Riverside Valley: {e}");
            }
            reader.try_lock()?;
            let tmp = dir.join("bake-next.sqlite");
            super::super::bake(recipe, &[], &tmp, true)?;
            let digest = seal(&tmp, &key)?;
            for name in [
                "regions.sqlite-journal",
                "regions.sqlite-wal",
                "regions.sqlite-shm",
                "seal",
            ] {
                if let Err(e) = fs::remove_file(dir.join(name))
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(e.into());
                }
            }
            fs::write(dir.join("seal"), digest)?;
            fs::rename(tmp, path)?;
            reader.unlock()?;
            load(&dir, &key, recipe, renderer)?
        }
    };
    reader.lock_shared()?;
    if let Err(e) = sweep(root, &dir) {
        eprintln!("Cleaning superseded valley packages: {e}");
    }
    Ok((cache, reader))
}

pub(crate) fn open(
    root: Option<PathBuf>,
    recipe: Recipe,
    renderer: &crate::render::Renderer,
) -> std::result::Result<(Cache, Lease), String> {
    let temporary = root
        .is_none()
        .then(Temporary::new)
        .transpose()
        .map_err(|e| format!("Temporary valley: {e}"))?;
    let root = root
        .as_deref()
        .unwrap_or_else(|| &temporary.as_ref().unwrap().0);
    let (cache, reader) = package(root, recipe, env!("VALLEY_BUILD"), Some(renderer))
        .map_err(|e| format!("River cache {}: {e}", root.display()))?;
    Ok((
        cache,
        Lease {
            _reader: reader,
            _temporary: temporary,
        },
    ))
}

#[test]
fn another_build_cannot_supply_the_valley_even_if_renamed() {
    let crate::Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    let root = Temporary::new().unwrap();
    let dir = |build| root.0.join(format!("river-{}", key(recipe, build)));
    let old = package(&root.0, recipe, "previous build", None).unwrap();
    let current = dir("current build");
    fs::create_dir(&current).unwrap();
    for file in ["regions.sqlite", "seal"] {
        fs::copy(dir("previous build").join(file), current.join(file)).unwrap();
    }
    let stale = fs::read(current.join("seal")).unwrap();
    let interrupted = current.join("bake-interrupted.sqlite");
    File::create_new(&interrupted).unwrap();
    drop(package(&root.0, recipe, "current build", None).unwrap());
    assert_ne!(stale, fs::read(current.join("seal")).unwrap());
    assert!(!interrupted.exists());
    assert!(dir("previous build").exists());
    drop(old);
    drop(package(&root.0, recipe, "current build", None).unwrap());
    assert!(!dir("previous build").exists());
}
