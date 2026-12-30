use cap_std::{ambient_authority, fs::Dir};
use std::{io::Read, path::Path};

pub const FILE_LIMIT: u64 = 32 * 1024 * 1024;
pub const TOTAL_LIMIT: u64 = 256 * 1024 * 1024;
pub type Result<T> = std::result::Result<T, &'static str>;
pub const DENIED: &str = "ROOT_DENIED";

pub struct Workspace {
    dir: Dir,
    pub id: String,
    pub canonical: std::path::PathBuf,
    pub follows_workspace: bool,
}

pub struct Snapshot {
    pub text: String,
    pub hash: String,
}

pub fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn excluded(name: &str) -> bool {
    [
        ".git",
        ".hg",
        ".svn",
        ".opencode",
        ".veylith",
        "node_modules",
        "target",
        ".cache",
    ]
    .iter()
    .any(|skip| name.eq_ignore_ascii_case(skip))
}

fn component(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !excluded(name)
        && !name.contains([':', '\\', '/', '\0', '?', '*', '|', '<', '>', '"'])
        && !name.chars().any(char::is_control)
}

pub fn script(path: &str) -> bool {
    matches!(
        path.rsplit_once('.'),
        Some((
            _,
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte"
        ))
    )
}

pub fn allowed(path: &str) -> bool {
    path.split('/').all(component) && (script(path) || path.ends_with(".html"))
}

pub fn source_map(path: &str) -> bool {
    path.strip_suffix(".map")
        .is_some_and(|p| script(p) && allowed(p))
}

// Build reports and source maps are opt-in. Keep them out of ordinary workspace discovery.
pub fn build_report(path: &str) -> bool {
    source_map(path)
        || path.split('/').all(component)
            && (path == ".vite/manifest.json"
                || path.ends_with("/.vite/manifest.json")
                || matches!(
                    path.rsplit('/').next(),
                    Some(
                        "vite-manifest.json"
                            | "webpack-stats.json"
                            | "stats.json"
                            | "rspack-stats.json"
                            | "metafile.json"
                            | "esbuild-meta.json"
                            | "esbuild-metafile.json"
                            | "rollup-bundle.json"
                            | "parcel-bundles.json"
                            | "build-manifest.json"
                            | "app-build-manifest.json"
                    )
                ))
}

pub fn chunk_name(name: &str) -> bool {
    name.len() <= 512
        && name.split('/').all(component)
        && matches!(
            name.rsplit_once('.'),
            Some((
                _,
                "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte"
            ))
        )
}

pub fn script_path(page: &str, src: &str) -> Option<String> {
    if src.starts_with('/') || src.contains(['\\', ':', '?', '#', '%']) {
        return None;
    }
    let mut parts: Vec<_> = page.split('/').collect();
    parts.pop()?;
    for part in src.split('/') {
        match part {
            "." => continue,
            ".." => {
                parts.pop()?;
            }
            name if component(name) => parts.push(name),
            _ => return None,
        }
    }
    let path = parts.join("/");
    (allowed(&path) && script(&path)).then_some(path)
}

fn reparse(meta: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

impl Workspace {
    // Resolve the host's working directory once. Tool requests cannot retarget a running server.
    pub fn current() -> Result<Self> {
        let cwd = std::env::current_dir().map_err(|_| DENIED)?;
        let mut root = Self::open(&cwd)?;
        if root.canonical.parent().is_none() {
            return Err(DENIED);
        }
        for home in ["USERPROFILE", "HOME"]
            .into_iter()
            .filter_map(std::env::var_os)
        {
            if let Ok(home) = Path::new(&home).canonicalize()
                && home.starts_with(&root.canonical)
            {
                return Err(DENIED);
            }
        }
        // A fixed-root client may already own this path with a different approved file list.
        root.id = digest(format!("workspace\0{}", root.id).as_bytes());
        root.follows_workspace = true;
        Ok(root)
    }

    pub fn open(root: &Path) -> Result<Self> {
        if !root.is_absolute() {
            return Err(DENIED);
        }
        #[cfg(windows)]
        {
            use std::{
                os::windows::fs::MetadataExt,
                path::{Component, Prefix},
            };
            let Some(Component::Prefix(prefix)) = root.components().next() else {
                return Err(DENIED);
            };
            let Prefix::Disk(letter) = prefix.kind() else {
                return Err(DENIED);
            };
            if !crate::windows::local_drive(letter) {
                return Err(DENIED);
            }
            for part in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
                let meta = part.symlink_metadata().map_err(|_| DENIED)?;
                if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
                    return Err(DENIED);
                }
            }
        }
        let canonical = root.canonicalize().map_err(|_| DENIED)?;
        let dir = Dir::open_ambient_dir(&canonical, ambient_authority()).map_err(|_| DENIED)?;
        let id = digest(canonical.as_os_str().as_encoded_bytes());
        Ok(Self {
            dir,
            id,
            canonical,
            follows_workspace: false,
        })
    }

    pub fn paths(&self, cancelled: impl Fn() -> bool) -> Result<Vec<String>> {
        let mut paths = Vec::new();
        let mut pending = vec![String::new()];
        while let Some(prefix) = pending.pop() {
            let entries = if prefix.is_empty() {
                self.dir.entries()
            } else {
                self.dir.read_dir(&prefix)
            };
            for entry in entries.map_err(|_| DENIED)? {
                if cancelled() {
                    return Err("CANCELLED");
                }
                let entry = entry.map_err(|_| DENIED)?;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if !component(&name) {
                    continue;
                }
                let path = format!("{prefix}{name}");
                let meta = entry.metadata().map_err(|_| DENIED)?;
                if reparse(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    pending.push(format!("{path}/"));
                } else if meta.is_file() && allowed(&path) {
                    paths.push(path);
                }
                if pending.len() + paths.len() > 50_000 {
                    return Err("LIMIT_EXCEEDED");
                }
            }
        }
        paths.sort();
        Ok(paths)
    }

    #[cfg(test)]
    pub fn read(&self, path: &str, budget: u64) -> Result<Snapshot> {
        self.read_checked(path, budget, || false)
    }

    pub fn read_checked(
        &self,
        path: &str,
        budget: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<Snapshot> {
        if !allowed(path) && !build_report(path) {
            return Err(DENIED);
        }
        let mut subpath = std::path::PathBuf::new();
        for part in path.split('/') {
            subpath.push(part);
            // On Windows the final component is opened without following reparse
            // points below. Check that handle instead of reopening the path.
            #[cfg(windows)]
            if subpath == Path::new(path) {
                break;
            }
            let meta = self
                .dir
                .symlink_metadata(&subpath)
                .map_err(|_| "SOURCE_UNAVAILABLE")?;
            if reparse(&meta) || (subpath == Path::new(path) && !meta.is_file()) {
                return Err(DENIED);
            }
        }
        #[cfg(windows)]
        let file = {
            use cap_std::fs::{OpenOptions, OpenOptionsExt};
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            let mut options = OpenOptions::new();
            options
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            self.dir
                .open_with(path, &options)
                .map_err(|_| "SOURCE_UNAVAILABLE")?
        };
        #[cfg(not(windows))]
        let file = self.dir.open(path).map_err(|_| "SOURCE_UNAVAILABLE")?;
        let meta = file.metadata().map_err(|_| DENIED)?;
        if !meta.is_file() || reparse(&meta) {
            return Err(DENIED);
        }
        let limit = budget.min(FILE_LIMIT);
        if meta.len() > limit {
            return Err("LIMIT_EXCEEDED");
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
        let mut stream = file.take(limit + 1);
        loop {
            if cancelled() {
                return Err("CANCELLED");
            }
            let read = stream
                .by_ref()
                .take(256 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|_| "SOURCE_UNAVAILABLE")?;
            if read == 0 {
                break;
            }
        }
        if bytes.len() as u64 > limit {
            return Err("LIMIT_EXCEEDED");
        }
        let hash = digest(&bytes);
        let text = String::from_utf8(bytes).map_err(|_| "INVALID_UTF8")?;
        Ok(Snapshot { text, hash })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn paths_cannot_grant_new_access() {
        for input in [
            "../x.js",
            "/x.js",
            r"\\share\x.js",
            "a.js:stream.js",
            "x/../y.js",
            "https://host/x.js",
            ".git/a.js",
            "node_modules/a.js",
            "a\\x.js",
            "test.md",
        ] {
            assert!(!allowed(input), "{input}");
        }
        assert_eq!(
            script_path("ui/form.html", "../app.js").as_deref(),
            Some("app.js")
        );
        assert_eq!(script_path("form.html", "../app.js"), None);
        assert_eq!(script_path("form.html", "//cdn/app.js"), None);
        assert!(Workspace::open(Path::new(".")).is_err());
    }

    #[test]
    fn bounded_utf8_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("file.js");
        let root = Workspace::open(tmp.path()).unwrap();
        assert!(root.read("missing.js", FILE_LIMIT).is_err());
        fs::write(&path, []).unwrap();
        assert_eq!(root.read("file.js", 0).unwrap().text, "");
        fs::write(&path, "💾").unwrap();
        assert_eq!(root.read("file.js", 4).unwrap().text, "💾");
        assert_eq!(root.read("file.js", 3).err(), Some("LIMIT_EXCEEDED"));
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(root.read("file.js", 4).err(), Some("INVALID_UTF8"));
    }
}
