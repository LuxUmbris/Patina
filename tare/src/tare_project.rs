use std::{
    error::Error,
    fs, io,
    path::{Component, Path, PathBuf},
};

use toml::{Table, Value};

pub(super) type Result<T> = std::result::Result<T, Box<dyn Error>>;
const MANIFEST: &str = "Tare.toml";

pub(super) fn discover_manifest(cwd: &Path) -> Result<PathBuf> {
    for directory in cwd.ancestors() {
        let manifest = directory.join(MANIFEST);
        if exists(&manifest)? {
            return Ok(manifest);
        }
    }
    Err(format!("no {MANIFEST} found in {} or its ancestors", cwd.display()).into())
}

pub(super) struct Project {
    pub root: PathBuf,
    pub entry: PathBuf,
    name: String,
}

impl Project {
    pub fn load(manifest: &Path) -> Result<Self> {
        Self::read(manifest).map_err(|error| format!("{}: {error}", manifest.display()).into())
    }

    fn read(manifest: &Path) -> Result<Self> {
        if manifest.file_name().and_then(|name| name.to_str()) != Some(MANIFEST)
            || !fs::symlink_metadata(manifest)?.is_file()
        {
            return Err(format!("expected a regular {MANIFEST} file").into());
        }
        let manifest = manifest.canonicalize()?;
        let root = manifest.parent().unwrap().to_path_buf();
        let config: Table = fs::read_to_string(&manifest)?.parse()?;
        allowed(&config, &["package", "bin"], "")?;
        let package = config
            .get("package")
            .and_then(Value::as_table)
            .ok_or("expected a [package] table")?;
        allowed(package, &["name", "version", "edition"], "package.")?;
        let package_name = name(package, "package.")?.ok_or("package.name is required")?;
        optional_string(package, "version", "package.")?;
        if optional_string(package, "edition", "package.")?.is_some_and(|edition| edition != "2024")
        {
            return Err("only package.edition = \"2024\" is supported".into());
        }
        let (name, entry) = match config.get("bin") {
            Some(Value::Array(bins)) if bins.len() == 1 => {
                let bin = bins[0].as_table().ok_or("expected a [[bin]] table")?;
                allowed(bin, &["name", "path"], "bin.")?;
                let path = optional_string(bin, "path", "bin.")?.ok_or("bin.path is required")?;
                (
                    name(bin, "bin.")?.unwrap_or(package_name),
                    PathBuf::from(path),
                )
            }
            Some(_) => return Err("expected exactly one [[bin]] table".into()),
            None => (package_name, default_entry(&root)?),
        };
        if entry.as_os_str().is_empty()
            || !entry
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            || !matches!(
                entry.extension().and_then(|e| e.to_str()),
                Some("ptn" | "rs")
            )
        {
            return Err(
                "bin.path must be a relative .ptn or .rs path inside the project, without `..`"
                    .into(),
            );
        }
        let entry = root.join(entry);
        let source = entry
            .canonicalize()
            .map_err(|e| format!("{}: {e}", entry.display()))?;
        if !source.starts_with(&root) || !source.is_file() {
            return Err(format!(
                "{} is not a regular source file inside the project",
                entry.display()
            )
            .into());
        }
        Ok(Self {
            root,
            entry,
            name: name.to_owned(),
        })
    }

    pub fn output(&self) -> Result<PathBuf> {
        let parent = self.root.join("target");
        let dir = parent.join("tare-native");
        ensure_directory(&parent)?;
        ensure_directory(&dir)?;
        Ok(dir.join(format!("{}{}", self.name, std::env::consts::EXE_SUFFIX)))
    }
}

fn allowed(table: &Table, keys: &[&str], prefix: &str) -> Result<()> {
    if let Some(key) = table.keys().find(|key| !keys.contains(&key.as_str())) {
        return Err(format!("unsupported manifest key `{prefix}{key}`").into());
    }
    Ok(())
}

fn optional_string<'a>(table: &'a Table, key: &str, prefix: &str) -> Result<Option<&'a str>> {
    table
        .get(key)
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| format!("{prefix}{key} must be a string").into())
        })
        .transpose()
}

fn name<'a>(table: &'a Table, prefix: &str) -> Result<Option<&'a str>> {
    let value = optional_string(table, "name", prefix)?;
    if value.is_some_and(|name| {
        !name
            .as_bytes()
            .first()
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    }) {
        return Err(format!("{prefix}name must start with an ASCII letter, digit, or underscore and contain only those characters or hyphens").into());
    }
    Ok(value)
}

fn default_entry(root: &Path) -> Result<PathBuf> {
    match (
        exists(&root.join("src/main.ptn"))?,
        exists(&root.join("src/main.rs"))?,
    ) {
        (true, false) => Ok("src/main.ptn".into()),
        (false, true) => Ok("src/main.rs".into()),
        (true, true) => Err(
            "both src/main.ptn and src/main.rs exist; select the entry with [[bin]] and bin.path"
                .into(),
        ),
        (false, false) => {
            Err("no src/main.ptn or src/main.rs; specify an entry with [[bin]] and bin.path".into())
        }
    }
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display()).into()),
    }
}

fn ensure_directory(path: &Path) -> Result<()> {
    let check = || -> io::Result<()> {
        match fs::create_dir(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if fs::symlink_metadata(path)?.is_dir() {
                    Ok(())
                } else {
                    Err(io::Error::other(
                        "expected a real output directory, not a file or symlink",
                    ))
                }
            }
            Err(error) => Err(error),
        }
    };
    check().map_err(|error| format!("{}: {error}", path.display()).into())
}
