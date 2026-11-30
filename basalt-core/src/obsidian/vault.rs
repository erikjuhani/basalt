//! This module provides functionality operating with Obsidian vaults.
use std::{
    fs, io,
    ops::ControlFlow,
    path::{self, Component, Path, PathBuf},
    result,
};

use serde::{Deserialize, Deserializer};

use crate::obsidian::{
    directory::Directory, vault_entry::VaultEntry, vault_filter, workspace, Error, Note,
    VaultFilter, Workspace,
};

/// Name of the hidden directory Obsidian stores per-vault configuration and state in.
const CONFIG_DIR: &str = ".obsidian";

/// Name of the hidden directory Obsidian stores trashed entries in.
const TRASH_DIR: &str = ".trash";

/// Represents a single Obsidian vault.
///
/// A vault is a folder containing notes and other metadata.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Vault {
    /// The name of the vault, inferred from its directory name.
    pub name: String,

    /// Filesystem path to the vault's directory.
    pub path: PathBuf,

    /// Whether the vault is marked 'open' by Obsidian.
    pub open: bool,

    /// Timestamp of last update or creation.
    pub ts: u64,
}

fn basename(path: &Path, extension: Option<&str>) -> result::Result<String, Error> {
    match extension {
        Some(_) => path.file_stem(),
        None => path.file_name(),
    }
    .and_then(|os_str| os_str.to_str().map(|str| str.to_string()))
    .ok_or_else(|| Error::InvalidPathName(path.to_path_buf()))
}

/// Creates link replacement patterns for updating links when renaming a note or directory.
///
/// Returns a vector of (old_pattern, new_pattern) tuples for:
/// - Simple wikilinks: `[[note]]`, `[[note|`, `[[note#`
fn wiki_link_replacements(old_name: &str, new_name: &str) -> [(String, String); 3] {
    [
        (format!("[[{old_name}]]"), format!("[[{new_name}]]")),
        (format!("[[{old_name}|"), format!("[[{new_name}|")),
        (format!("[[{old_name}#"), format!("[[{new_name}#")),
    ]
}

/// Replaces all occurrences of patterns in content.
fn replace_content(content: &str, replacements: &[(String, String)]) -> String {
    replacements
        .iter()
        .fold(content.to_string(), |content, (old, new)| {
            content.replace(old, new)
        })
}

/// Updates wiki-links for the given path across all notes in the vault with the new path.
///
/// Handles simple links (`[[name]]`), links with aliases (`[[name|alias]]`), and links with
/// headings (`[[name#heading]]`). No updates are performed if the name is unchanged.
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
/// let note_a = obsidian::vault::create_note(&vault.path, "Note A")?;
/// let note_b = obsidian::vault::create_note(&vault.path, "Note B")?;
/// fs::write(note_a.path(), "A link to [[Note B]]")?;
/// fs::write(note_b.path(), "A link to [[Note A]] and link to self [[Note B]]")?;
/// # assert_eq!(fs::read_to_string(note_a.path())?, "A link to [[Note B]]");
/// # assert_eq!(fs::read_to_string(note_b.path())?, "A link to [[Note A]] and link to self [[Note B]]");
///
/// let old_path = note_b.path();
/// let note_b = obsidian::vault::rename_note(note_b.clone(), "Renamed B")?;
/// obsidian::vault::update_wiki_links(&vault, old_path, note_b.path())?;
///
/// let content_a = fs::read_to_string(note_a.path());
/// let content_b = fs::read_to_string(note_b.path());
/// assert_eq!(fs::read_to_string(note_a.path())?, "A link to [[Renamed B]]");
/// assert_eq!(fs::read_to_string(note_b.path())?, "A link to [[Note A]] and link to self [[Renamed B]]");
/// # Ok::<(), Error>(())
/// ```
pub fn update_wiki_links(
    vault: &Vault,
    old_path: &Path,
    new_path: &Path,
) -> result::Result<(), Error> {
    let old_ext = old_path.extension().and_then(|ext| ext.to_str());
    let old_name = basename(old_path, old_ext)?;

    let new_ext = new_path.extension().and_then(|ext| ext.to_str());
    let new_name = basename(new_path, new_ext)?;

    if old_name == new_name {
        return Ok(());
    }

    let replacements = wiki_link_replacements(&old_name, &new_name);

    fn replace_wiki_link<'a>(
        replacements: &'a [(String, String)],
    ) -> impl Fn(Note) -> io::Result<()> + 'a {
        |note| {
            let content = fs::read_to_string(note.path())?;
            let updated_content = replace_content(&content, replacements);

            if content != updated_content {
                fs::write(note.path(), updated_content)?;
            }

            Ok(())
        }
    }

    vault
        .notes()
        .into_iter()
        .try_for_each(replace_wiki_link(&replacements))?;

    Ok(())
}

/// Rename directory with the given name.
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let directory = obsidian::vault::create_dir(&vault.path, "Arbitrary Name")?;
///
/// let directory = obsidian::vault::rename_dir(directory, "/New Name.md")?;
/// assert_eq!(directory.name(), "New Name.md");
/// assert_eq!(directory.path(), tmp_path.join("New Name.md"));
/// assert_eq!(fs::exists(directory.path())?, true);
/// assert_eq!(directory.path().is_dir(), true);
///
/// let directory = obsidian::vault::rename_dir(directory, "Renamed")?;
/// assert_eq!(directory.name(), "Renamed");
/// assert_eq!(directory.path(), tmp_path.join("Renamed"));
/// assert_eq!(fs::exists(directory.path())?, true);
/// # Ok::<(), Error>(())
/// ```
pub fn rename_dir(directory: Directory, new_name: &str) -> result::Result<Directory, Error> {
    if new_name.is_empty() {
        return Err(Error::EmptyFileName(PathBuf::default()));
    }

    let new_name = new_name.trim_start_matches(path::MAIN_SEPARATOR);

    let path = directory.path();
    let parent = path
        .parent()
        .ok_or(Error::EmptyFileName(path.to_path_buf()))?;

    let new_path = parent.join(new_name);

    if fs::exists(&new_path)? {
        return Err(Error::Io(std::io::ErrorKind::AlreadyExists.into()));
    }

    // FIXME: After checking for invalid filenames
    if let Some(path) = new_path.parent() {
        fs::create_dir_all(path)?
    }

    fs::rename(path, &new_path)?;

    Directory::try_from((new_name, new_path))
}

/// Rename note with the given name.
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let note = obsidian::vault::create_note(&vault.path, "Arbitrary Name")?;
///
/// let note = obsidian::vault::rename_note(note, "New Name.md")?;
/// assert_eq!(note.name(), "New Name");
/// assert_eq!(note.path(), tmp_path.join("New Name.md"));
/// assert_eq!(fs::exists(note.path())?, true);
///
/// let note = obsidian::vault::rename_note(note, "Renamed")?;
/// assert_eq!(note.name(), "Renamed");
/// assert_eq!(note.path(), tmp_path.join("Renamed.md"));
/// assert_eq!(fs::exists(note.path())?, true);
/// # Ok::<(), Error>(())
/// ```
pub fn rename_note(note: Note, new_name: &str) -> result::Result<Note, Error> {
    if new_name.is_empty() {
        return Err(Error::EmptyFileName(PathBuf::default()));
    }

    let path = note.path();
    let parent = path
        .parent()
        .ok_or(Error::EmptyFileName(path.to_path_buf()))?;

    let new_name = new_name
        .trim_start_matches(path::MAIN_SEPARATOR)
        .trim_end_matches(".md");
    let new_path = parent.join(format!("{new_name}.md"));

    if fs::exists(&new_path)? {
        return Err(Error::Io(std::io::ErrorKind::AlreadyExists.into()));
    }

    // FIXME: After checking for invalid filenames
    if let Some(path) = new_path.parent() {
        fs::create_dir_all(path)?
    }

    fs::rename(path, &new_path)?;

    Note::try_from((new_name, new_path))
}

/// Moves the note to the given directory.
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let note = obsidian::vault::create_note(&vault.path, "/notes/Arbitrary Name")?;
/// let dir = obsidian::vault::create_dir(&vault.path, "/archive")?;
/// let note = obsidian::vault::move_note_to(note, dir)?;
///
/// assert_eq!(note.name(), "Arbitrary Name");
/// assert_eq!(note.path(), tmp_path.join("archive/Arbitrary Name.md"));
/// assert_eq!(fs::exists(note.path())?, true);
/// # Ok::<(), Error>(())
/// ```
pub fn move_note_to(note: Note, directory: Directory) -> result::Result<Note, Error> {
    let name = basename(note.path(), None)?;

    let new_path = directory.path().join(name);
    if fs::exists(&new_path)? {
        return Err(Error::Io(std::io::ErrorKind::AlreadyExists.into()));
    }

    fs::rename(note.path(), &new_path)?;

    Note::try_from((note.name(), new_path))
}

/// Moves directory to the given directory.
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let dir_a = obsidian::vault::create_dir(&vault.path, "/notes")?;
/// let dir_b = obsidian::vault::create_dir(&vault.path, "/archive")?;
/// let dir = obsidian::vault::move_dir_to(dir_a, dir_b)?;
///
/// assert_eq!(dir.name(), "notes");
/// assert_eq!(dir.path(), tmp_path.join("archive/notes"));
/// assert_eq!(fs::exists(dir.path())?, true);
/// # Ok::<(), Error>(())
/// ```
pub fn move_dir_to(from: Directory, to: Directory) -> result::Result<Directory, Error> {
    let name = basename(from.path(), None)?;

    let new_path = to.path().join(&name);
    if fs::exists(&new_path)? {
        return Err(Error::Io(std::io::ErrorKind::AlreadyExists.into()));
    }

    fs::rename(from.path(), &new_path)?;

    Directory::try_from((from.name(), new_path))
}

/// Creates a new empty directory with the provided name.
///
/// If a directory with the given name already exists, a numbered suffix will be appended
/// (e.g., "Dir 1", "Dir 2", etc.) to find an available name.
///
/// # Errors
///
/// Returns an error if:
/// - I/O operations fail (directory creation, path checks)
/// - No available name is found after 999 attempts ([`Error::MaxAttemptsExceeded`])
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
///
/// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
/// let dir = obsidian::vault::create_dir(&vault.path, "/sub-dir/Arbitrary.Name")?;
/// # assert_eq!(dir.name(), "Arbitrary.Name");
/// # assert_eq!(dir.path().is_dir(), true);
/// # assert_eq!(fs::exists(dir.path())?, true);
/// # Ok::<(), Error>(())
/// ```
pub fn create_dir<T: AsRef<Path>>(path: T, name: &str) -> result::Result<Directory, Error> {
    let (name, path) = find_available_path_name(path, name, None)?;
    fs::create_dir_all(&path)?;
    Directory::try_from((name, path))
}

/// Creates a new empty directory with name "Untitled" or "Untitled {n}".
///
/// This is a convenience method that calls [`Vault::create_dir`] with "Untitled" as the name.
///
/// # Errors
///
/// Returns an error if:
/// - I/O operations fail (file writing or path checks)
/// - No available name is found after 999 attempts ([`Error::MaxAttemptsExceeded`])
///
/// # Examples
///
/// ```
/// # use std::{fs, result};
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let dir = obsidian::vault::create_untitled_dir(&vault.path)?;
///
/// assert_eq!(dir.name(), "Untitled");
/// assert_eq!(fs::exists(dir.path())?, true);
/// assert_eq!(dir.path().is_dir(), true);
/// #
/// # (1..=100).try_for_each(|n| -> result::Result<(), Error> {
/// #   let dir = obsidian::vault::create_untitled_dir(&vault.path)?;
/// #   assert_eq!(dir.name(), format!("Untitled {n}"));
/// #   assert_eq!(fs::exists(dir.path())?, true);
/// #   assert_eq!(dir.path().is_dir(), true);
/// #   Ok(())
/// # })?;
/// # Ok::<(), Error>(())
/// ```
/// FIXME: Support directory parameter to add folders automatically to sub paths
pub fn create_untitled_dir<T: AsRef<Path>>(path: T) -> result::Result<Directory, Error> {
    create_dir(path, "Untitled")
}

/// Creates a new empty note with the provided name.
///
/// If a note with the given name already exists, a numbered suffix will be appended
/// (e.g., "Note 1", "Note 2", etc.) to find an available name.
///
/// # Errors
///
/// Returns an error if:
/// - I/O operations fail (directory creation, file writing, or path checks)
/// - No available name is found after 999 attempts ([`Error::MaxAttemptsExceeded`])
///
/// # Examples
///
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let note = obsidian::vault::create_note(vault.path, "/notes/Arbitrary Name")?;
/// assert_eq!(note.name(), "Arbitrary Name");
/// assert_eq!(note.path(), tmp_path.join("notes/Arbitrary Name.md"));
/// assert_eq!(fs::exists(note.path())?, true);
/// # Ok::<(), Error>(())
/// ```
pub fn create_note<T: AsRef<Path>>(path: T, name: &str) -> result::Result<Note, Error> {
    let name = name.trim_start_matches(path::MAIN_SEPARATOR);
    let path = path.as_ref();

    let base_path = path.join(name);
    if let Some(parent_dir) = base_path.parent() {
        // Create necessary directory structures if we pass dir separated name like
        // /vault/notes/sub-notes/name.md
        fs::create_dir_all(parent_dir)?;
    }

    let (name, path) = find_available_path_name(path, name, Some("md"))?;

    fs::write(&path, "")?;

    Note::try_from((name, path))
}

/// Creates a new empty note with name "Untitled" or "Untitled {n}".
///
/// This is a convenience method that calls [`Vault::create_note`] with "Untitled" as the name.
///
/// # Errors
///
/// Returns an error if:
/// - I/O operations fail (file writing or path checks)
/// - No available name is found after 999 attempts ([`Error::MaxAttemptsExceeded`])
///
/// # Examples
///
/// ```
/// # use std::{fs, result};
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let note = obsidian::vault::create_untitled_note(&vault.path)?;
/// assert_eq!(note.name(), "Untitled");
/// assert_eq!(fs::exists(note.path())?, true);
/// #
/// # (1..=100).try_for_each(|n| -> result::Result<(), Error> {
/// #   let note = obsidian::vault::create_untitled_note(&vault.path)?;
/// #   assert_eq!(note.name(), format!("Untitled {n}"));
/// #   assert_eq!(fs::exists(note.path())?, true);
/// #   Ok(())
/// # })?;
/// # Ok::<(), Error>(())
/// ```
pub fn create_untitled_note<T: AsRef<Path>>(path: T) -> result::Result<Note, Error> {
    create_note(path, "Untitled")
}

/// Find available path name by incrementing number suffix at the end.
///
/// Increments until we find a 'free' name e.g. if "Untitled 1" exists we will
/// try next "Untitled 2", and then "Untitled 3" and so on.
///
/// # Errors
///
/// Returns [`Error::MaxAttemptsExceeded`] if no available name is found after 999 attempts.
///
/// # Examples
///
/// ## Markdown filename
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let note_name = "Arbitrary Name";
/// # fs::write(tmp_path.join(format!("{note_name}.md")), "")?;
///
/// let (name, path) = obsidian::vault::find_available_path_name(&vault.path, note_name, Some("md"))?;
/// assert_eq!(&name, "Arbitrary Name 1");
/// assert_eq!(fs::exists(&path)?, false);
/// # Ok::<(), Error>(())
/// ```
///
/// ## Directory name
/// ```
/// # use std::fs;
/// # use tempfile::tempdir;
/// # use basalt_core::obsidian::{self, Vault, Note, Error};
/// #
/// # let tmp_dir = tempdir()?;
/// # let tmp_path = tmp_dir.path();
/// #
/// let vault = Vault { path: tmp_path.to_path_buf(), ..Default::default() };
/// let dir_name = "Arbitrary.Dir";
/// # fs::create_dir_all(tmp_path.join(dir_name))?;
///
/// let (name, path) = obsidian::vault::find_available_path_name(&vault.path, dir_name, None)?;
/// assert_eq!(&name, "Arbitrary.Dir 1");
/// assert_eq!(fs::exists(&path)?, false);
/// # Ok::<(), Error>(())
/// ```
pub fn find_available_path_name<T: AsRef<Path>>(
    path: T,
    name: &str,
    extension: Option<&str>,
) -> result::Result<(String, PathBuf), Error> {
    let name = name.trim_start_matches(path::MAIN_SEPARATOR);
    let name = extension
        .and_then(|ext| name.strip_suffix(&format!(".{ext}")))
        .unwrap_or(name);
    let path = path.as_ref();

    let name_to_path = |name: &str| match extension {
        Some(ext) => path.join(format!("{name}.{ext}")),
        None => path.join(name),
    };

    let path = name_to_path(name);
    if !fs::exists(&path)? {
        return Ok((basename(&path, extension)?, path));
    }

    // Maximum number of iterations
    const MAX: usize = 999;

    let candidate = (1..=MAX)
        .map(|n| format!("{name} {n}"))
        .try_fold((), |_, name| {
            let path = name_to_path(&name);
            match fs::exists(&path).map_err(Error::from) {
                Ok(false) => {
                    ControlFlow::Break(basename(&path, extension).map(|name| (name, path)))
                }
                Err(e) => ControlFlow::Break(Err(e)),
                _ => ControlFlow::Continue(()),
            }
        });

    match candidate {
        ControlFlow::Break(r) => r,
        ControlFlow::Continue(..) => Err(Error::MaxAttemptsExceeded {
            name: name.to_string(),
            max_attempts: MAX,
        }),
    }
}

impl Vault {
    /// Returns a [`Vec`] of entries as [`VaultEntry`]s. Entries can be either directories or
    /// files. Entries ignored by the vault's [`VaultFilter`], such as hidden entries like
    /// `.obsidian` or `.git` and the vault's "Excluded files", are filtered out at any depth, and
    /// ignored directories are never read.
    ///
    /// The returned entries are not sorted.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::result;
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::{self, Vault, Note, Error};
    ///
    /// let tmp_dir = tempdir()?;
    ///
    /// let vault = Vault {
    ///   path: tmp_dir.path().to_path_buf(),
    ///   ..Default::default()
    /// };
    ///
    /// (1..=5).try_for_each(|n| -> result::Result<(), Error> {
    ///   _ = obsidian::vault::create_untitled_note(&vault.path)?;
    ///   Ok(())
    /// })?;
    ///
    /// assert_eq!(vault.entries().len(), 5);
    ///
    /// # Ok::<(), Error>(())
    /// ```
    pub fn entries(&self) -> Vec<VaultEntry> {
        let filter = self.filter();

        match VaultEntry::walk(&self.path, move |path, is_dir| {
            filter.is_ignored(path, is_dir)
        }) {
            Ok(VaultEntry::Directory { entries, .. }) => entries,
            _ => vec![],
        }
    }

    /// Returns every note in the vault, recursively flattened. Unlike [`Vault::entries`], this
    /// includes the vault's "Excluded files", so links to them resolve and are updated on rename.
    pub fn notes(&self) -> Vec<Note> {
        fn flatten(entry: VaultEntry) -> Vec<Note> {
            match entry {
                VaultEntry::File(note) => vec![note],
                VaultEntry::Directory { entries, .. } => {
                    entries.into_iter().flat_map(flatten).collect()
                }
            }
        }
        let filter = VaultFilter::default();
        VaultEntry::walk(&self.path, move |path, is_dir| {
            filter.is_ignored(path, is_dir)
        })
        .map(flatten)
        .unwrap_or_default()
    }

    /// Resolves a wiki link target (`[[name]]`) to a note by base name, matched
    /// case-insensitively. A target carrying a subpath (`folder/name`) matches on
    /// its final component.
    ///
    /// # Examples
    ///
    /// ```
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::{self, Vault, Error};
    ///
    /// let tmp_dir = tempdir()?;
    /// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
    /// let note = obsidian::vault::create_note(&vault.path, "Meeting Notes")?;
    ///
    /// assert_eq!(vault.find_note("Meeting Notes").as_ref(), Some(&note));
    /// assert_eq!(vault.find_note("meeting notes").as_ref(), Some(&note));
    /// assert_eq!(vault.find_note("notes/Meeting Notes").as_ref(), Some(&note));
    /// assert_eq!(vault.find_note("Missing"), None);
    /// # Ok::<(), Error>(())
    /// ```
    pub fn find_note(&self, name: &str) -> Option<Note> {
        let name = name.rsplit('/').next().unwrap_or(name).to_lowercase();
        self.notes()
            .into_iter()
            .find(|note| note.name().to_lowercase() == name)
    }

    /// Returns the [`VaultFilter`] that decides which entries of the vault are left out, with the
    /// vault's "Excluded files" read from its `.obsidian/app.json` file.
    ///
    /// A missing or malformed `app.json` gives a filter with only the built-in rules.
    pub fn filter(&self) -> VaultFilter {
        vault_filter::load_from(&self.path.join(CONFIG_DIR))
    }

    /// Returns the vault's workspace state, read from its `.obsidian/workspace.json` file.
    ///
    /// Returns `None` if the file is missing or malformed, since the workspace file is local
    /// state that Obsidian recreates and many vaults exclude it from version control.
    ///
    /// # Examples
    ///
    /// ```
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::Vault;
    ///
    /// let tmp_dir = tempdir()?;
    /// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
    ///
    /// assert_eq!(vault.workspace(), None);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn workspace(&self) -> Option<Workspace> {
        workspace::load_from(&self.path.join(CONFIG_DIR)).ok()
    }

    /// Writes `open_files`/`active_file` (vault-relative paths, in tab order) to
    /// `.obsidian/workspace.json`. Does nothing if the vault has no `.obsidian` directory.
    pub fn save_workspace(
        &self,
        open_files: &[&Path],
        active_file: Option<&Path>,
    ) -> result::Result<(), Error> {
        workspace::save_to(&self.path.join(CONFIG_DIR), open_files, active_file)
    }

    /// Moves a note or directory into `.trash`, resolving collisions with [`find_available_path_name`].
    ///
    /// # Errors
    ///
    /// Returns an error if `entry` is outside the vault, inside `.trash`, a symlink, mismatched
    /// with its filesystem kind, missing, or if renaming fails or exceeds [`MAX_ATTEMPTS`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::{self, Vault, VaultEntry, Error};
    ///
    /// let tmp_dir = tempdir()?;
    /// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
    /// let note = obsidian::vault::create_note(&vault.path, "Note")?;
    /// let trashed = vault.trash(VaultEntry::File(note.clone()))?;
    /// assert!(!note.path().exists());
    /// assert_eq!(trashed.path(), vault.path.join(".trash/Note.md"));
    /// # Ok::<(), Error>(())
    /// ```
    pub fn trash(&self, entry: VaultEntry) -> result::Result<VaultEntry, Error> {
        let vault_root = self.path.canonicalize()?;
        let trash_canon = vault_root.join(TRASH_DIR);
        let src = entry.path();
        let resolved = canonical_within(src, &self.path, &vault_root)?;
        if resolved == vault_root || resolved == trash_canon || resolved.starts_with(&trash_canon) {
            return Err(Error::InvalidPathName(src.to_path_buf()));
        }

        let ext = check_vault_entry(&entry)?.map(str::to_owned);
        let trash_dir = self.path.join(TRASH_DIR);
        if !is_trash_dir(&trash_dir)? {
            fs::create_dir_all(&trash_dir)?;
        }

        let (_, dest) =
            find_available_path_name(&trash_dir, &basename(src, None)?, ext.as_deref())?;
        fs::rename(src, &dest)?;
        VaultEntry::try_from(dest.as_path())
    }

    /// Lists entries currently in `.trash`, sorted by file name.
    ///
    /// # Errors
    ///
    /// Returns an error if `.trash` exists as a non-directory (including a symlink) or cannot be
    /// walked.
    pub fn trashed(&self) -> result::Result<Vec<VaultEntry>, Error> {
        let trash_dir = self.path.join(TRASH_DIR);
        if !is_trash_dir(&trash_dir)? {
            return Ok(Vec::new());
        }

        match VaultEntry::walk(&trash_dir, |_, _| false)? {
            VaultEntry::Directory { entries, .. } => Ok(entries),
            _ => Err(Error::Io(io::ErrorKind::NotADirectory.into())),
        }
    }

    /// Restores a trashed entry from `.trash` into `to` and returns the restored [`VaultEntry`].
    ///
    /// # Errors
    ///
    /// Returns an error if `entry` is not inside `.trash`, `to` is outside the vault, inside
    /// `.trash`, a symlink (other than the vault root), or not a directory, if the destination
    /// already exists, or if an I/O operation fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::{self, directory::Directory, Vault, VaultEntry, Error};
    ///
    /// let tmp_dir = tempdir()?;
    /// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
    /// let note = obsidian::vault::create_note(&vault.path, "Note")?;
    /// let trashed = vault.trash(VaultEntry::File(note.clone()))?;
    /// let root = Directory::try_from(("vault", vault.path.clone()))?;
    /// assert_eq!(vault.restore(trashed, &root)?.path(), note.path());
    /// # Ok::<(), Error>(())
    /// ```
    pub fn restore(&self, entry: VaultEntry, to: &Directory) -> result::Result<VaultEntry, Error> {
        let vault_root = self.path.canonicalize()?;
        let trash_canon = vault_root.join(TRASH_DIR);
        let src = entry.path();
        if canonical_within(src, &self.path.join(TRASH_DIR), &trash_canon)? == trash_canon {
            return Err(Error::InvalidPathName(src.to_path_buf()));
        }

        let resolved_to = canonical_within(to.path(), &self.path, &vault_root)?;
        if resolved_to == trash_canon || resolved_to.starts_with(&trash_canon) {
            return Err(Error::InvalidPathName(to.path().to_path_buf()));
        }

        check_vault_entry(&entry)?;
        let to_meta = fs::symlink_metadata(to.path())?;
        if to.path() != self.path && to_meta.file_type().is_symlink() {
            return Err(Error::InvalidPathName(to.path().to_path_buf()));
        }
        if !to.path().is_dir() {
            return Err(Error::Io(io::ErrorKind::NotADirectory.into()));
        }

        match entry {
            VaultEntry::File(note) => move_note_to(note, to.clone()).map(VaultEntry::File),
            VaultEntry::Directory { name, path, .. } => {
                let restored = move_dir_to(Directory::new(&name, &path), to.clone())?;
                VaultEntry::try_from(restored.path())
            }
        }
    }

    /// Deletes `note` by moving it into `.trash` via [`Vault::trash`], returning the trashed
    /// [`VaultEntry`] so the deletion can be undone with [`Vault::restore`].
    ///
    /// # Errors
    ///
    /// Returns any error produced by [`Vault::trash`].
    ///
    /// # Examples
    ///
    /// ```
    /// use std::fs;
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::{self, directory::Directory, Vault, Error};
    ///
    /// let tmp_dir = tempdir()?;
    /// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
    /// let note = obsidian::vault::create_note(&vault.path, "Note")?;
    /// fs::write(note.path(), "important content")?;
    ///
    /// let trashed = vault.delete_note(note.clone())?;
    /// assert!(!note.path().exists());
    /// assert_eq!(trashed.path(), vault.path.join(".trash/Note.md"));
    ///
    /// let root = Directory::try_from(("vault", vault.path.clone()))?;
    /// let restored = vault.restore(trashed, &root)?;
    /// assert_eq!(restored.path(), note.path());
    /// assert_eq!(fs::read_to_string(restored.path())?, "important content");
    /// # Ok::<(), Error>(())
    /// ```
    pub fn delete_note(&self, note: Note) -> result::Result<VaultEntry, Error> {
        self.trash(VaultEntry::File(note))
    }
}

fn canonical_within(path: &Path, base: &Path, base_canon: &Path) -> result::Result<PathBuf, Error> {
    let rel = path
        .strip_prefix(base)
        .or_else(|_| path.strip_prefix(base_canon))
        .map_err(|_| Error::InvalidPathName(path.to_path_buf()))?;
    if rel.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(Error::InvalidPathName(path.to_path_buf()));
    }
    if rel.as_os_str().is_empty() {
        return Ok(base_canon.to_path_buf());
    }
    let Some(name) = path.file_name() else {
        return Ok(path.canonicalize()?);
    };
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.canonicalize()?,
        _ => Path::new(".").canonicalize()?,
    };
    let resolved = parent.join(name);
    resolved
        .starts_with(base_canon)
        .then_some(resolved)
        .ok_or_else(|| Error::InvalidPathName(path.to_path_buf()))
}

fn check_vault_entry(entry: &VaultEntry) -> result::Result<Option<&str>, Error> {
    let path = entry.path();
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(Error::InvalidPathName(path.to_path_buf()));
    }
    match entry {
        VaultEntry::File(n) if meta.is_file() => Ok(n.path().extension().and_then(|e| e.to_str())),
        VaultEntry::File(_) => Err(Error::Io(io::ErrorKind::IsADirectory.into())),
        VaultEntry::Directory { .. } if meta.is_dir() => Ok(None),
        VaultEntry::Directory { .. } => Err(Error::Io(io::ErrorKind::NotADirectory.into())),
    }
}

fn is_trash_dir(trash_dir: &Path) -> result::Result<bool, Error> {
    match fs::symlink_metadata(trash_dir) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(Error::Io(io::ErrorKind::NotADirectory.into())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

impl<'de> Deserialize<'de> for Vault {
    fn deserialize<D>(deserializer: D) -> result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Json {
            path: PathBuf,
            open: Option<bool>,
            ts: Option<u64>,
        }

        impl TryFrom<Json> for Vault {
            type Error = String;
            fn try_from(Json { path, open, ts }: Json) -> result::Result<Self, Self::Error> {
                let name = basename(&path, None).map_err(|e| e.to_string())?;

                Ok(Vault {
                    name,
                    path,
                    open: open.unwrap_or(false),
                    ts: ts.unwrap_or(0),
                })
            }
        }

        let deserialized: Json = Deserialize::deserialize(deserializer)?;
        deserialized.try_into().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn names(entries: &[VaultEntry]) -> Vec<&str> {
        let mut names: Vec<&str> = entries.iter().map(VaultEntry::name).collect();
        names.sort();
        names
    }

    #[test]
    fn entries_skips_hidden_top_level_entries() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join(".obsidian")).unwrap();
        fs::write(dir.path().join(".obsidian/app.json"), "{}").unwrap();
        fs::write(dir.path().join("note.md"), "").unwrap();

        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };

        assert_eq!(names(&vault.entries()), ["note"]);
    }

    #[test]
    fn entries_skips_hidden_nested_entries() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("notes/.trash")).unwrap();
        fs::write(dir.path().join("notes/.trash/deleted.md"), "").unwrap();
        fs::write(dir.path().join("notes/.hidden.md"), "").unwrap();
        fs::write(dir.path().join("notes/note.md"), "").unwrap();

        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };

        let entries = vault.entries();
        let [VaultEntry::Directory { entries, .. }] = entries.as_slice() else {
            panic!("expected a single directory, got {entries:?}");
        };
        assert_eq!(names(entries), ["note"]);
    }

    #[test]
    fn entries_skips_ignored_entries() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join(".obsidian")).unwrap();
        fs::write(
            dir.path().join(".obsidian/app.json"),
            r#"{"userIgnoreFilters":["Archive/","/\\.excalidraw\\.md$/"]}"#,
        )
        .unwrap();
        fs::create_dir_all(dir.path().join("Archive")).unwrap();
        fs::write(dir.path().join("Archive/old.md"), "").unwrap();
        fs::write(dir.path().join("Drawing.excalidraw.md"), "").unwrap();
        fs::write(dir.path().join("note.md"), "").unwrap();

        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };

        assert_eq!(names(&vault.entries()), ["note"]);
        assert!(vault.find_note("old").is_some());
    }

    #[test]
    fn find_available_path_name_keeps_dots_in_name() {
        let dir = tempdir().unwrap();
        let find = || find_available_path_name(dir.path(), "57.02 Notes", Some("md")).unwrap();

        assert_eq!(
            find(),
            ("57.02 Notes".to_string(), dir.path().join("57.02 Notes.md"))
        );

        fs::write(dir.path().join("57.02 Notes.md"), "").unwrap();
        assert_eq!(
            find(),
            (
                "57.02 Notes 1".to_string(),
                dir.path().join("57.02 Notes 1.md")
            )
        );
    }

    #[test]
    fn find_available_path_name_strips_extension_from_name() {
        let dir = tempdir().unwrap();
        assert_eq!(
            find_available_path_name(dir.path(), "Note.md", Some("md")).unwrap(),
            ("Note".to_string(), dir.path().join("Note.md"))
        );
    }

    #[test]
    fn create_note_keeps_dots_in_name() {
        let dir = tempdir().unwrap();
        let note = create_note(dir.path(), "57.02 Notes").unwrap();

        assert_eq!(note.name(), "57.02 Notes");
        assert_eq!(note.path(), dir.path().join("57.02 Notes.md"));
        assert!(note.path().exists());
    }

    #[test]
    fn rename_note_keeps_dots_in_name() {
        let dir = tempdir().unwrap();
        let note = create_note(dir.path(), "Note").unwrap();
        let note = rename_note(note, "57.02 Notes").unwrap();

        assert_eq!(note.name(), "57.02 Notes");
        assert_eq!(note.path(), dir.path().join("57.02 Notes.md"));
        assert!(note.path().exists());
    }

    #[test]
    fn trash_moves_files_and_folders_with_collisions_and_dots() {
        let dir = tempdir().unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };
        assert!(vault.trashed().unwrap().is_empty());

        let sub = create_dir(&vault.path, "sub").unwrap();
        for note in [
            create_note(&vault.path, "57.02 Notes").unwrap(),
            create_note(sub.path(), "57.02 Notes").unwrap(),
        ] {
            vault.trash(VaultEntry::File(note)).unwrap();
        }
        for rel in ["image.png", "sub/image.png", "README", "sub/README"] {
            let p = vault.path.join(rel);
            fs::write(&p, "").unwrap();
            vault
                .trash(VaultEntry::try_from(p.as_path()).unwrap())
                .unwrap();
        }

        let folder = create_dir(&vault.path, "57.02 Archive").unwrap();
        fs::write(create_note(folder.path(), "Inner").unwrap().path(), "x").unwrap();
        let trashed_dir = vault
            .trash(VaultEntry::try_from(folder.path()).unwrap())
            .unwrap();
        assert!(!folder.path().exists());
        let VaultEntry::Directory { entries, .. } = trashed_dir else {
            panic!("expected directory");
        };
        assert_eq!(
            entries[0].path(),
            vault.path.join(".trash/57.02 Archive/Inner.md")
        );

        let trashed: Vec<String> = vault
            .trashed()
            .unwrap()
            .into_iter()
            .map(|e| e.name().to_owned())
            .collect();
        assert_eq!(
            trashed,
            [
                "57.02 Archive",
                "57.02 Notes 1",
                "57.02 Notes",
                "README",
                "README 1",
                "image 1",
                "image"
            ]
        );
    }

    #[test]
    fn trash_rejects_invalid_and_missing_entries() {
        let dir = tempdir().unwrap();
        let vault = Vault {
            path: dir.path().join("sub/../vault"),
            ..Default::default()
        };
        fs::create_dir_all(dir.path().join("sub")).unwrap();
        fs::create_dir_all(&vault.path).unwrap();

        let outside = dir.path().join("outside.md");
        fs::write(&outside, "").unwrap();
        assert!(matches!(
            vault.trash(VaultEntry::try_from(outside.as_path()).unwrap()),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.trash(VaultEntry::File(Note::new_unchecked("Missing", &vault.path.join("Missing.md")))),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound
        ));

        let note = create_note(&vault.path, "Note").unwrap();
        let folder = create_dir(&vault.path, "folder").unwrap();
        assert!(matches!(
            vault.trash(VaultEntry::try_from(vault.path.as_path()).unwrap()),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.trash(VaultEntry::File(Note::new_unchecked("folder", folder.path()))),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::IsADirectory
        ));
        assert!(matches!(
            vault.trash(VaultEntry::Directory {
                name: "Note".into(),
                path: note.path().to_path_buf(),
                entries: vec![],
            }),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotADirectory
        ));

        let trashed = vault.trash(VaultEntry::File(note)).unwrap();
        assert!(matches!(
            vault.trash(trashed),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.trash(VaultEntry::try_from(vault.path.join(TRASH_DIR).as_path()).unwrap()),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.trash(VaultEntry::File(Note::new_unchecked(
                "Note",
                &vault.path.join("sub/../.trash/Note.md")
            ))),
            Err(Error::InvalidPathName(_))
        ));

        #[cfg(unix)]
        {
            let ext_dir = dir.path().join("ext_dir");
            fs::create_dir(&ext_dir).unwrap();
            let ext_note = create_note(&ext_dir, "Ext").unwrap();
            let link = vault.path.join("Link.md");
            let dir_link = vault.path.join("link_dir");
            std::os::unix::fs::symlink(create_note(&vault.path, "T").unwrap().path(), &link)
                .unwrap();
            std::os::unix::fs::symlink(&ext_dir, &dir_link).unwrap();
            assert!(matches!(
                vault.trash(VaultEntry::try_from(link.as_path()).unwrap()),
                Err(Error::InvalidPathName(_))
            ));
            assert!(matches!(
                vault.trash(VaultEntry::Directory {
                    name: "link_dir".into(),
                    path: dir_link.clone(),
                    entries: vec![],
                }),
                Err(Error::InvalidPathName(_))
            ));
            assert!(matches!(
                vault.trash(VaultEntry::File(Note::new_unchecked(
                    "Ext",
                    &dir_link.join(ext_note.path().file_name().unwrap())
                ))),
                Err(Error::InvalidPathName(_))
            ));
        }

        let file_trash = Vault {
            path: dir.path().join("file_trash"),
            ..Default::default()
        };
        fs::create_dir(&file_trash.path).unwrap();
        fs::write(file_trash.path.join(TRASH_DIR), "not a dir").unwrap();
        let ft_note = create_note(&file_trash.path, "Note").unwrap();
        assert!(matches!(
            file_trash.trashed(),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotADirectory
        ));
        assert!(matches!(
            file_trash.trash(VaultEntry::File(ft_note)),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotADirectory
        ));

        #[cfg(unix)]
        {
            let link_trash = Vault {
                path: dir.path().join("link_trash"),
                ..Default::default()
            };
            fs::create_dir(&link_trash.path).unwrap();
            std::os::unix::fs::symlink(dir.path(), link_trash.path.join(TRASH_DIR)).unwrap();
            let lt_note = create_note(&link_trash.path, "Note").unwrap();
            assert!(matches!(
                link_trash.trashed(),
                Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotADirectory
            ));
            assert!(matches!(
                link_trash.trash(VaultEntry::File(lt_note)),
                Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotADirectory
            ));
        }
    }

    #[test]
    fn restore_moves_entries_and_enforces_conflicts_and_boundaries() {
        let dir = tempdir().unwrap();
        let vault = Vault {
            path: dir.path().join("vault"),
            ..Default::default()
        };
        fs::create_dir(&vault.path).unwrap();
        let root = Directory::try_from(("vault", vault.path.clone())).unwrap();
        let sub = create_dir(&vault.path, "restored").unwrap();

        let note = create_note(&vault.path, "Note").unwrap();
        fs::write(note.path(), "original").unwrap();
        let trashed = vault.trash(VaultEntry::File(note)).unwrap();

        let conflict = create_note(&vault.path, "Note").unwrap();
        assert!(matches!(
            vault.restore(trashed.clone(), &root),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::AlreadyExists
        ));
        let restored = vault.restore(trashed, &sub).unwrap();
        assert_eq!(fs::read_to_string(restored.path()).unwrap(), "original");

        let folder = create_dir(&vault.path, "Folder").unwrap();
        create_note(folder.path(), "Inner").unwrap();
        let trashed_dir = vault
            .trash(VaultEntry::try_from(folder.path()).unwrap())
            .unwrap();
        let dir_conflict = create_dir(&vault.path, "Folder").unwrap();
        assert!(matches!(
            vault.restore(trashed_dir.clone(), &root),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::AlreadyExists
        ));
        fs::remove_dir_all(dir_conflict.path()).unwrap();
        let VaultEntry::Directory { entries, .. } = vault.restore(trashed_dir, &root).unwrap()
        else {
            panic!("expected directory");
        };
        assert_eq!(entries[0].path(), vault.path.join("Folder/Inner.md"));

        assert!(matches!(
            vault.restore(VaultEntry::File(conflict.clone()), &root),
            Err(Error::InvalidPathName(_))
        ));
        let trashed_conflict = vault.trash(VaultEntry::File(conflict)).unwrap();
        let outside = Directory::try_from(("outside", dir.path().to_path_buf())).unwrap();
        let trash_dir = Directory::try_from((".trash", vault.path.join(TRASH_DIR))).unwrap();
        let trash_sub = create_dir(trash_dir.path(), "sub").unwrap();
        assert!(matches!(
            vault.restore(VaultEntry::try_from(trash_dir.path()).unwrap(), &root),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.restore(trashed_conflict.clone(), &outside),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.restore(trashed_conflict.clone(), &trash_dir),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.restore(trashed_conflict.clone(), &trash_sub),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.restore(trashed_conflict.clone(), &Directory::new("file", restored.path())),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotADirectory
        ));

        let rel = Path::new("src");
        assert_eq!(
            canonical_within(rel, rel, &rel.canonicalize().unwrap()).unwrap(),
            rel.canonicalize().unwrap()
        );

        #[cfg(unix)]
        {
            let link_to = vault.path.join("link_to");
            std::os::unix::fs::symlink(sub.path(), &link_to).unwrap();
            assert!(matches!(
                vault.restore(
                    trashed_conflict.clone(),
                    &Directory::new("link_to", &link_to)
                ),
                Err(Error::InvalidPathName(_))
            ));
            let ext_dir = dir.path().join("ext_restore_dir");
            fs::create_dir(&ext_dir).unwrap();
            let ext_nested = create_dir(&ext_dir, "nested").unwrap();
            let ext_link = vault.path.join("ext_link");
            std::os::unix::fs::symlink(&ext_dir, &ext_link).unwrap();
            assert!(matches!(
                vault.restore(
                    trashed_conflict.clone(),
                    &Directory::new(
                        "nested",
                        &ext_link.join(ext_nested.path().file_name().unwrap())
                    )
                ),
                Err(Error::InvalidPathName(_))
            ));

            let trash_link = trash_dir.path().join("Link.md");
            std::os::unix::fs::symlink(restored.path(), &trash_link).unwrap();
            assert!(matches!(
                vault.restore(
                    VaultEntry::File(Note::new_unchecked("Link", &trash_link)),
                    &root
                ),
                Err(Error::InvalidPathName(_))
            ));

            let linked_vault_path = dir.path().join("linked_vault");
            std::os::unix::fs::symlink(&vault.path, &linked_vault_path).unwrap();
            let linked_vault = Vault {
                path: linked_vault_path.clone(),
                ..Default::default()
            };
            let linked_root = Directory::try_from(("vault", linked_vault_path.clone())).unwrap();
            let lv_note = create_note(&linked_vault.path, "LinkedNote").unwrap();
            let lv_trashed = linked_vault
                .trash(VaultEntry::File(lv_note.clone()))
                .unwrap();
            assert!(linked_vault
                .trashed()
                .unwrap()
                .iter()
                .any(|e| e.path() == lv_trashed.path()));
            let lv_restored = linked_vault.restore(lv_trashed, &linked_root).unwrap();
            assert_eq!(lv_restored.path(), lv_note.path());
        }
    }

    #[test]
    fn delete_note_moves_to_trash_preserves_collisions_and_restores() {
        let dir = tempdir().unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };
        let notes_dir = create_dir(&vault.path, "notes").unwrap();

        let first = create_note(notes_dir.path(), "Draft").unwrap();
        fs::write(first.path(), "v1").unwrap();
        let trashed_first = vault.delete_note(first.clone()).unwrap();
        assert!(!first.path().exists());
        assert_eq!(trashed_first.path(), vault.path.join(".trash/Draft.md"));

        let second = create_note(notes_dir.path(), "Draft").unwrap();
        fs::write(second.path(), "v2").unwrap();
        let trashed_second = vault.delete_note(second.clone()).unwrap();
        assert!(!second.path().exists());
        assert_eq!(trashed_second.path(), vault.path.join(".trash/Draft 1.md"));
        assert_eq!(fs::read_to_string(trashed_second.path()).unwrap(), "v2");

        let dotted = create_note(notes_dir.path(), "57.02 Café").unwrap();
        let trashed_dotted = vault.delete_note(dotted).unwrap();
        assert_eq!(
            trashed_dotted.path(),
            vault.path.join(".trash/57.02 Café.md")
        );
        assert_eq!(vault.trashed().unwrap().len(), 3);

        let restored = vault.restore(trashed_first, &notes_dir).unwrap();
        assert_eq!(restored.path(), first.path());
        assert_eq!(fs::read_to_string(restored.path()).unwrap(), "v1");
        assert_eq!(vault.trashed().unwrap().len(), 2);
    }

    #[test]
    fn delete_note_rejects_outside_missing_and_invalid_notes() {
        let dir = tempdir().unwrap();
        let vault = Vault {
            path: dir.path().join("vault"),
            ..Default::default()
        };
        fs::create_dir(&vault.path).unwrap();

        let outside = dir.path().join("outside.md");
        fs::write(&outside, "").unwrap();
        assert!(matches!(
            vault.delete_note(Note::new_unchecked("outside", &outside)),
            Err(Error::InvalidPathName(_))
        ));
        assert!(matches!(
            vault.delete_note(Note::new_unchecked("Missing", &vault.path.join("Missing.md"))),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound
        ));

        let folder = create_dir(&vault.path, "Folder").unwrap();
        assert!(matches!(
            vault.delete_note(Note::new_unchecked("Folder", folder.path())),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::IsADirectory
        ));

        let note = create_note(&vault.path, "Note").unwrap();
        let VaultEntry::File(trashed_note) = vault.delete_note(note).unwrap() else {
            panic!("expected file");
        };
        assert!(matches!(
            vault.delete_note(trashed_note),
            Err(Error::InvalidPathName(_))
        ));

        #[cfg(unix)]
        {
            let target = create_note(&vault.path, "Target").unwrap();
            let link = vault.path.join("Link.md");
            std::os::unix::fs::symlink(target.path(), &link).unwrap();
            assert!(matches!(
                vault.delete_note(Note::new_unchecked("Link", &link)),
                Err(Error::InvalidPathName(_))
            ));
        }
    }
}
