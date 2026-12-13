use std::{fs, io, path::Path};

use basalt_core::obsidian::Vault;
use tempfile::TempDir;

macro_rules! notes {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../sandbox/", $path)))),*]
    };
}

const NAME: &str = "Basalt Sandbox";

const NOTES: &[(&str, &str)] = notes![
    "Start here.md",
    "Links.md",
    "Formatting/Callouts.md",
    "Formatting/Code blocks.md",
    "Formatting/Headings.md",
    "Formatting/Lists.md",
    "Formatting/Tables.md",
];

/// An ephemeral vault. Dropping it deletes the vault from disk.
pub struct Sandbox(TempDir);

impl Sandbox {
    pub fn empty() -> io::Result<Self> {
        tempfile::Builder::new()
            .prefix("basalt-sandbox-")
            .tempdir()
            .map(Self)
    }

    /// Creates a sandbox filled with the bundled sample notes.
    pub fn create() -> io::Result<Self> {
        let sandbox = Self::empty()?;

        NOTES.iter().try_for_each(|(path, contents)| {
            let path = sandbox.path().join(path);
            path.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::write(path, contents)
        })?;

        Ok(sandbox)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    pub fn vault(&self) -> Vault {
        Vault {
            name: NAME.to_string(),
            path: self.path().to_path_buf(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn files(root: &Path) -> Vec<PathBuf> {
        fs::read_dir(root)
            .unwrap()
            .flatten()
            .flat_map(|entry| match entry.path() {
                path if path.is_dir() => files(&path),
                path => vec![path],
            })
            .collect()
    }

    #[test]
    fn create_writes_every_bundled_note() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("sandbox");
        let sandbox = Sandbox::create().unwrap();
        let vault = sandbox.vault();

        let mut bundled = files(&source)
            .into_iter()
            .map(|path| path.strip_prefix(&source).unwrap().to_path_buf())
            .collect::<Vec<_>>();
        let mut written = files(&vault.path)
            .into_iter()
            .map(|path| path.strip_prefix(&vault.path).unwrap().to_path_buf())
            .collect::<Vec<_>>();
        bundled.sort();
        written.sort();

        assert_eq!(written, bundled);
        assert_eq!(vault.name, NAME);
    }

    #[test]
    fn empty_has_no_notes() {
        let sandbox = Sandbox::empty().unwrap();

        assert!(files(sandbox.path()).is_empty());
    }

    #[test]
    fn drop_deletes_the_vault() {
        let sandbox = Sandbox::create().unwrap();
        let path = sandbox.vault().path;

        drop(sandbox);

        assert!(!path.exists());
    }
}
