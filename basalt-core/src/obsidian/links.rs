//! Wiki links between notes, and the rewrite of those links when a note or a directory gets a
//! new name.
use std::{fs, io, path::Path};

use super::{vault::basename, Result};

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
