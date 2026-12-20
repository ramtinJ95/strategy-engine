use std::{fs, io::ErrorKind, path::PathBuf};

pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        for n in 0..1024 {
            let path = base.join(format!("{prefix}-{pid}-{n}"));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create {}: {e}", path.display()),
            }
        }
        panic!("no free {prefix} directory for {pid} in {}", base.display())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            if std::thread::panicking() {
                eprintln!("remove {}: {e}", self.0.display());
            } else {
                panic!("remove {}: {e}", self.0.display());
            }
        }
    }
}
