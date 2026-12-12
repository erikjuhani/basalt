//! Wiki links between notes, and the rewrite of those links when a note or a directory gets a
//! new name.
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use super::{vault::basename, Result, Vault, VaultEntry};

/// The rewrite of wiki links from the old name of a renamed note or directory to its new name.
///
/// Handles simple links (`[[name]]`), links with aliases (`[[name|alias]]`), and links with
/// headings (`[[name#heading]]`).
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use basalt_core::obsidian::{Error, LinkRename};
///
/// let rename = LinkRename::new(Path::new("Old.md"), Path::new("New.md"))?.unwrap();
///
/// assert_eq!(rename.old_name(), "Old");
/// assert_eq!(rename.apply("[[Old]], [[Old|alias]], [[Old#Heading]]"), "[[New]], [[New|alias]], [[New#Heading]]");
/// assert_eq!(LinkRename::new(Path::new("a/Same.md"), Path::new("b/Same.md"))?, None);
/// # Ok::<(), Error>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct LinkRename {
    old_name: String,
    replacements: [(String, String); 3],
}

impl LinkRename {
    /// Returns `None` if the rename keeps the name, as a move to another directory does.
    pub fn new(old_path: &Path, new_path: &Path) -> Result<Option<Self>> {
        let name = |path: &Path| basename(path, path.extension().and_then(|ext| ext.to_str()));
        let old_name = name(old_path)?;
        let new_name = name(new_path)?;

        Ok((old_name != new_name).then(|| Self {
            replacements: [
                (format!("[[{old_name}]]"), format!("[[{new_name}]]")),
                (format!("[[{old_name}|"), format!("[[{new_name}|")),
                (format!("[[{old_name}#"), format!("[[{new_name}#")),
            ],
            old_name,
        }))
    }

    /// The name that links point at before the rename.
    pub fn old_name(&self) -> &str {
        &self.old_name
    }

    /// Returns `content` with every link to the old name pointing at the new name.
    pub fn apply(&self, content: &str) -> String {
        self.replacements
            .iter()
            .fold(content.to_string(), |content, (old, new)| {
                content.replace(old, new)
            })
    }

    /// Rewrites the links in the note at `path`. Returns true if the note changed.
    pub fn rewrite(&self, path: &Path) -> io::Result<bool> {
        let content = fs::read_to_string(path)?;
        let updated = self.apply(&content);
        let changed = updated != content;
        if changed {
            fs::write(path, updated)?;
        }
        Ok(changed)
    }
}

/// The wiki link targets of every Markdown note in a vault. It finds the notes that link to a
/// name without a read of the vault.
///
/// # Examples
///
/// ```
/// use std::{fs, path::Path};
/// use tempfile::tempdir;
/// use basalt_core::obsidian::{LinkIndex, Vault};
///
/// let dir = tempdir()?;
/// fs::write(dir.path().join("a.md"), "[[b]] and [[c|see c]]")?;
/// fs::write(dir.path().join("b.md"), "[[c#Heading]]")?;
/// let vault = Vault { path: dir.path().to_path_buf(), ..Default::default() };
///
/// let mut index = LinkIndex::build(&vault);
/// assert_eq!(index.linking_to("b").collect::<Vec<_>>(), [dir.path().join("a.md")]);
///
/// fs::remove_file(dir.path().join("a.md"))?;
/// index.refresh(&dir.path().join("a.md"));
/// assert_eq!(index.linking_to("c").collect::<Vec<_>>(), [dir.path().join("b.md")]);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkIndex {
    targets: HashMap<PathBuf, HashSet<String>>,
}

impl LinkIndex {
    /// Reads every Markdown note in the vault, the vault's "Excluded files" included.
    pub fn build(vault: &Vault) -> Self {
        let mut index = Self::default();
        index.refresh(&vault.path);
        index
    }

    /// Reads the notes at or below `path` again, and forgets the notes that are gone.
    pub fn refresh(&mut self, path: &Path) {
        self.targets.retain(|note, _| !note.starts_with(path));
        self.targets.extend(
            VaultEntry::walk_notes(path)
                .into_iter()
                .filter(|note| note.path().extension().is_some_and(|ext| ext == "md"))
                .filter_map(|note| {
                    let content = fs::read_to_string(note.path()).ok()?;
                    Some((note.path().to_path_buf(), link_targets(&content)))
                }),
        );
    }

    /// Returns the notes with a link whose target is exactly `name`.
    pub fn linking_to<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Path> {
        self.targets
            .iter()
            .filter_map(move |(note, targets)| targets.contains(name).then_some(note.as_path()))
    }
}

/// Returns the target of each `[[` in `content`: the text up to the first `]]`, `|`, `#` or line
/// break. A link that a [`LinkRename`] rewrites always has its old name as a target.
fn link_targets(content: &str) -> HashSet<String> {
    content
        .split("[[")
        .skip(1)
        .filter_map(|rest| {
            let end = rest
                .find(['|', '#', '\n'])
                .into_iter()
                .chain(rest.find("]]"))
                .min()?;
            Some(rest[..end].to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sorted(index: &LinkIndex, name: &str) -> Vec<PathBuf> {
        let mut notes: Vec<PathBuf> = index.linking_to(name).map(Path::to_path_buf).collect();
        notes.sort();
        notes
    }

    #[test]
    fn link_targets_stop_at_alias_heading_or_line_end() {
        let targets = link_targets("[[a]] [[b|alias]] [[c#Heading]] [[d|open\n[[e]] [[f\n]] [[");
        assert_eq!(
            targets,
            HashSet::from(["a", "b", "c", "d", "e", "f"].map(String::from))
        );
    }

    #[test]
    fn build_reads_only_markdown_notes() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("a.md"), "[[x]]").unwrap();
        fs::write(dir.path().join("sub/b.md"), "[[x|alias]]").unwrap();
        fs::write(dir.path().join("c.txt"), "[[x]]").unwrap();
        fs::write(dir.path().join("d.png"), [0xff, 0xfe]).unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };

        let index = LinkIndex::build(&vault);

        assert_eq!(
            sorted(&index, "x"),
            [dir.path().join("a.md"), dir.path().join("sub/b.md")]
        );
    }

    #[test]
    fn refresh_follows_edits_and_renamed_directories() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("old")).unwrap();
        fs::write(dir.path().join("a.md"), "[[x]]").unwrap();
        fs::write(dir.path().join("old/b.md"), "[[x]]").unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };
        let mut index = LinkIndex::build(&vault);

        fs::write(dir.path().join("a.md"), "[[y]]").unwrap();
        index.refresh(&dir.path().join("a.md"));
        fs::rename(dir.path().join("old"), dir.path().join("new")).unwrap();
        index.refresh(&dir.path().join("old"));
        index.refresh(&dir.path().join("new"));

        assert_eq!(sorted(&index, "x"), [dir.path().join("new/b.md")]);
        assert_eq!(sorted(&index, "y"), [dir.path().join("a.md")]);
    }
}
