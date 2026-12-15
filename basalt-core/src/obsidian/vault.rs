//! The [`Vault`] type and the file operations on the notes and folders of a vault.
//!
//! The free functions create, rename and move notes and folders, and rewrite the wiki links to
//! a renamed note. The methods of [`Vault`] list, find, trash, restore and delete its entries,
//! and read and write its workspace state.
use std::{
    fs, io,
    ops::ControlFlow,
    path::{self, Component, Path, PathBuf},
    result,
};

use serde::{Deserialize, Deserializer};

use crate::obsidian::{
    directory::Directory, links::LinkRename, vault_entry::VaultEntry, vault_filter, workspace,
    Error, Note, VaultFilter, Workspace,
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

pub(crate) fn basename(path: &Path, extension: Option<&str>) -> result::Result<String, Error> {
    match extension {
        Some(_) => path.file_stem(),
        None => path.file_name(),
    }
    .and_then(|os_str| os_str.to_str().map(|str| str.to_string()))
    .ok_or_else(|| Error::InvalidPathName(path.to_path_buf()))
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
    let Some(rename) = LinkRename::new(old_path, new_path)? else {
        return Ok(());
    };

    vault
        .notes()
        .iter()
        .filter(|note| note.path().extension().is_some_and(|ext| ext == "md"))
        .try_for_each(|note| rename.rewrite(note.path()).map(drop))?;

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
/// This is a convenience function that calls [`create_dir`] with "Untitled" as the name.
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
/// This is a convenience function that calls [`create_note`] with "Untitled" as the name.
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
        VaultEntry::walk_notes(&self.path)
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
    /// with its filesystem kind, missing, or if renaming fails. Returns
    /// [`Error::MaxAttemptsExceeded`] if no free name is found in `.trash`.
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
        let path = entry.path();
        let resolved = canonical_within(path, &self.path, &vault_root)?;
        if resolved == vault_root || resolved.starts_with(vault_root.join(TRASH_DIR)) {
            return Err(Error::InvalidPathName(path.to_path_buf()));
        }
        ensure_entry_kind(&entry)?;

        let trash_dir = self.path.join(TRASH_DIR);
        if !dir_exists(&trash_dir)? {
            fs::create_dir(&trash_dir)?;
        }

        let extension = match &entry {
            VaultEntry::File(_) => path.extension().and_then(|extension| extension.to_str()),
            VaultEntry::Directory { .. } => None,
        };
        let (_, destination) =
            find_available_path_name(&trash_dir, &basename(path, None)?, extension)?;
        fs::rename(path, &destination)?;
        VaultEntry::try_from(destination.as_path())
    }

    /// Lists entries currently in `.trash`, sorted by file name.
    ///
    /// # Errors
    ///
    /// Returns an error if `.trash` exists as a non-directory (including a symlink) or cannot be
    /// walked.
    pub fn trashed(&self) -> result::Result<Vec<VaultEntry>, Error> {
        let trash_dir = self.path.join(TRASH_DIR);
        if !dir_exists(&trash_dir)? {
            return Ok(Vec::new());
        }

        match VaultEntry::walk(&trash_dir, |_, _| false)? {
            VaultEntry::Directory { entries, .. } => Ok(entries),
            VaultEntry::File(_) => Err(Error::Io(io::ErrorKind::NotADirectory.into())),
        }
    }

    /// Restores a trashed entry from `.trash` into `to` and returns the restored [`VaultEntry`].
    ///
    /// The entry keeps its name in `.trash`. [`Vault::trash`] records no original name or
    /// location, so an entry that got a numbered suffix on a name collision in `.trash`, such as
    /// `Note 1.md`, is restored as `Note 1.md`. The caller keeps track of where to restore it.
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
        let trash_root = vault_root.join(TRASH_DIR);
        let path = entry.path();
        if canonical_within(path, &self.path.join(TRASH_DIR), &trash_root)? == trash_root {
            return Err(Error::InvalidPathName(path.to_path_buf()));
        }

        if canonical_within(to.path(), &self.path, &vault_root)?.starts_with(&trash_root) {
            return Err(Error::InvalidPathName(to.path().to_path_buf()));
        }

        ensure_entry_kind(&entry)?;
        let is_symlink = fs::symlink_metadata(to.path())?.file_type().is_symlink();
        if is_symlink && to.path() != self.path {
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

    /// Deletes `note` by moving it into `.trash` via [`Vault::trash`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tempfile::tempdir;
    /// use basalt_core::obsidian::{self, directory::Directory, Vault, Error};
    ///
    /// let tmp_dir = tempdir()?;
    /// let vault = Vault { path: tmp_dir.path().to_path_buf(), ..Default::default() };
    /// let note = obsidian::vault::create_note(&vault.path, "Note")?;
    /// let trashed = vault.delete_note(note.clone())?;
    /// assert!(!note.path().exists());
    /// assert_eq!(trashed.path(), vault.path.join(".trash/Note.md"));
    ///
    /// let root = Directory::try_from(("vault", vault.path.clone()))?;
    /// assert_eq!(vault.restore(trashed, &root)?.path(), note.path());
    /// # Ok::<(), Error>(())
    /// ```
    pub fn delete_note(&self, note: Note) -> result::Result<VaultEntry, Error> {
        self.trash(VaultEntry::File(note))
    }
}

fn canonical_within(
    path: &Path,
    base: &Path,
    canonical_base: &Path,
) -> result::Result<PathBuf, Error> {
    let invalid = || Error::InvalidPathName(path.to_path_buf());
    let relative = path
        .strip_prefix(base)
        .or_else(|_| path.strip_prefix(canonical_base))
        .map_err(|_| invalid())?;
    if relative
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return Err(invalid());
    }
    if relative.as_os_str().is_empty() {
        return Ok(canonical_base.to_path_buf());
    }
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(invalid());
    };
    let resolved = parent.canonicalize()?.join(name);
    resolved
        .starts_with(canonical_base)
        .then_some(resolved)
        .ok_or_else(invalid)
}

fn ensure_entry_kind(entry: &VaultEntry) -> result::Result<(), Error> {
    let path = entry.path();
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(Error::InvalidPathName(path.to_path_buf()));
    }
    match entry {
        VaultEntry::File(_) if metadata.is_file() => Ok(()),
        VaultEntry::File(_) => Err(Error::Io(io::ErrorKind::IsADirectory.into())),
        VaultEntry::Directory { .. } if metadata.is_dir() => Ok(()),
        VaultEntry::Directory { .. } => Err(Error::Io(io::ErrorKind::NotADirectory.into())),
    }
}

fn dir_exists(path: &Path) -> result::Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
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
    fn update_wiki_links_rewrites_only_markdown_notes() {
        let dir = tempdir().unwrap();
        let attachment = dir.path().join("a.png");
        let text = dir.path().join("b.txt");
        let note = dir.path().join("c.md");
        fs::write(&attachment, [0xff, 0xfe, 0x00]).unwrap();
        fs::write(&text, "[[Old]]").unwrap();
        fs::write(&note, "[[Old]]").unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };

        update_wiki_links(
            &vault,
            &dir.path().join("Old.md"),
            &dir.path().join("New.md"),
        )
        .unwrap();

        assert_eq!(fs::read(&attachment).unwrap(), [0xff, 0xfe, 0x00]);
        assert_eq!(fs::read_to_string(&text).unwrap(), "[[Old]]");
        assert_eq!(fs::read_to_string(&note).unwrap(), "[[New]]");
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

    fn vault_at(path: PathBuf) -> Vault {
        fs::create_dir_all(&path).unwrap();
        Vault {
            path,
            ..Default::default()
        }
    }

    fn root(vault: &Vault) -> Directory {
        Directory::try_from(("vault", vault.path.clone())).unwrap()
    }

    fn entry(path: &Path) -> VaultEntry {
        VaultEntry::try_from(path).unwrap()
    }

    fn trash_note(vault: &Vault, name: &str) -> VaultEntry {
        let note = create_note(&vault.path, name).unwrap();
        vault.trash(VaultEntry::File(note)).unwrap()
    }

    fn is_invalid_path<T>(result: result::Result<T, Error>) -> bool {
        matches!(result, Err(Error::InvalidPathName(_)))
    }

    fn is_io_error<T>(result: result::Result<T, Error>, kind: io::ErrorKind) -> bool {
        matches!(result, Err(Error::Io(err)) if err.kind() == kind)
    }

    #[test]
    fn trashed_is_empty_without_trash_dir() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());

        assert!(vault.trashed().unwrap().is_empty());
    }

    #[test]
    fn trash_numbers_colliding_names_and_keeps_dots() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let sub = create_dir(&vault.path, "sub").unwrap();
        for parent in [vault.path.as_path(), sub.path()] {
            for name in ["57.02 Notes.md", "README"] {
                fs::write(parent.join(name), "").unwrap();
                vault.trash(entry(&parent.join(name))).unwrap();
            }
            let folder = create_dir(parent, "57.02 Archive").unwrap();
            vault.trash(entry(folder.path())).unwrap();
        }

        let paths: Vec<PathBuf> = vault
            .trashed()
            .unwrap()
            .iter()
            .map(|trashed| trashed.path().to_path_buf())
            .collect();
        assert_eq!(
            paths,
            [
                "57.02 Archive",
                "57.02 Archive 1",
                "57.02 Notes 1.md",
                "57.02 Notes.md",
                "README",
                "README 1",
            ]
            .map(|name| vault.path.join(TRASH_DIR).join(name))
        );
    }

    #[test]
    fn trash_and_restore_move_nested_entries_of_a_directory() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let folder = create_dir(&vault.path, "Folder").unwrap();
        create_note(folder.path(), "Inner").unwrap();

        let trashed = vault.trash(entry(folder.path())).unwrap();
        assert_eq!(trashed, entry(&vault.path.join(".trash/Folder")));

        let restored = vault.restore(trashed, &root(&vault)).unwrap();
        assert_eq!(restored, entry(folder.path()));
        assert!(vault.path.join("Folder/Inner.md").is_file());
    }

    #[test]
    fn trash_rejects_entry_outside_vault() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().join("vault"));
        let outside = dir.path().join("outside.md");
        fs::write(&outside, "").unwrap();
        let escaping = Note::new_unchecked("outside", &vault.path.join("../outside.md"));

        assert!(is_invalid_path(vault.trash(entry(&outside))));
        assert!(is_invalid_path(vault.trash(VaultEntry::File(escaping))));
    }

    #[test]
    fn trash_rejects_missing_entry() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let missing = Note::new_unchecked("Missing", &vault.path.join("Missing.md"));

        assert!(is_io_error(
            vault.trash(VaultEntry::File(missing)),
            io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn trash_rejects_vault_root() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());

        assert!(is_invalid_path(vault.trash(entry(&vault.path))));
    }

    #[test]
    fn trash_rejects_entry_kind_that_does_not_match_the_filesystem() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let note = create_note(&vault.path, "Note").unwrap();
        let folder = create_dir(&vault.path, "Folder").unwrap();
        let folder_as_note = VaultEntry::File(Note::new_unchecked("Folder", folder.path()));
        let note_as_folder = VaultEntry::Directory {
            name: "Note".into(),
            path: note.path().to_path_buf(),
            entries: vec![],
        };

        assert!(is_io_error(
            vault.trash(folder_as_note),
            io::ErrorKind::IsADirectory
        ));
        assert!(is_io_error(
            vault.trash(note_as_folder),
            io::ErrorKind::NotADirectory
        ));
    }

    #[test]
    fn trash_rejects_trash_dir_and_its_entries() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let trashed = trash_note(&vault, "Note");

        assert!(is_invalid_path(vault.trash(trashed)));
        assert!(is_invalid_path(
            vault.trash(entry(&vault.path.join(TRASH_DIR)))
        ));
    }

    #[test]
    fn trash_and_trashed_reject_trash_path_that_is_a_file() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        fs::write(vault.path.join(TRASH_DIR), "").unwrap();
        let note = create_note(&vault.path, "Note").unwrap();

        assert!(is_io_error(vault.trashed(), io::ErrorKind::NotADirectory));
        assert!(is_io_error(
            vault.trash(VaultEntry::File(note)),
            io::ErrorKind::NotADirectory
        ));
    }

    #[cfg(unix)]
    #[test]
    fn trash_and_trashed_reject_symlinked_trash_dir() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().join("vault"));
        std::os::unix::fs::symlink(dir.path(), vault.path.join(TRASH_DIR)).unwrap();
        let note = create_note(&vault.path, "Note").unwrap();

        assert!(is_io_error(vault.trashed(), io::ErrorKind::NotADirectory));
        assert!(is_io_error(
            vault.trash(VaultEntry::File(note)),
            io::ErrorKind::NotADirectory
        ));
    }

    #[cfg(unix)]
    #[test]
    fn trash_rejects_symlinks() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().join("vault"));
        let outside = create_dir(dir.path(), "outside").unwrap();
        create_note(outside.path(), "Outside").unwrap();
        let note = create_note(&vault.path, "Note").unwrap();
        symlink(note.path(), vault.path.join("Link.md")).unwrap();
        symlink(outside.path(), vault.path.join("linked")).unwrap();
        let linked_folder = VaultEntry::Directory {
            name: "linked".into(),
            path: vault.path.join("linked"),
            entries: vec![],
        };

        assert!(is_invalid_path(
            vault.trash(entry(&vault.path.join("Link.md")))
        ));
        assert!(is_invalid_path(vault.trash(linked_folder)));
        assert!(is_invalid_path(
            vault.trash(entry(&vault.path.join("linked/Outside.md")))
        ));
    }

    #[test]
    fn restore_rejects_existing_destination() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let trashed_note = trash_note(&vault, "Note");
        let folder = create_dir(&vault.path, "Folder").unwrap();
        let trashed_folder = vault.trash(entry(folder.path())).unwrap();
        create_note(&vault.path, "Note").unwrap();
        create_dir(&vault.path, "Folder").unwrap();

        assert!(is_io_error(
            vault.restore(trashed_note, &root(&vault)),
            io::ErrorKind::AlreadyExists
        ));
        assert!(is_io_error(
            vault.restore(trashed_folder, &root(&vault)),
            io::ErrorKind::AlreadyExists
        ));
    }

    #[test]
    fn restore_rejects_entry_outside_trash() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let note = create_note(&vault.path, "Note").unwrap();

        assert!(is_invalid_path(
            vault.restore(VaultEntry::File(note), &root(&vault))
        ));
    }

    #[test]
    fn restore_rejects_trash_dir() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        trash_note(&vault, "Note");

        assert!(is_invalid_path(
            vault.restore(entry(&vault.path.join(TRASH_DIR)), &root(&vault))
        ));
    }

    #[test]
    fn restore_rejects_destination_outside_vault_or_inside_trash() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().join("vault"));
        let trashed = trash_note(&vault, "Note");
        let outside = Directory::try_from(("outside", dir.path().to_path_buf())).unwrap();
        let trash_dir = Directory::try_from((".trash", vault.path.join(TRASH_DIR))).unwrap();
        let inside_trash = create_dir(trash_dir.path(), "sub").unwrap();

        for destination in [outside, trash_dir, inside_trash] {
            assert!(is_invalid_path(
                vault.restore(trashed.clone(), &destination)
            ));
        }
    }

    #[test]
    fn restore_rejects_destination_that_is_not_a_directory() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let trashed = trash_note(&vault, "Note");
        let other = create_note(&vault.path, "Other").unwrap();

        assert!(is_io_error(
            vault.restore(trashed, &Directory::new("Other", other.path())),
            io::ErrorKind::NotADirectory
        ));
    }

    #[cfg(unix)]
    #[test]
    fn restore_rejects_symlinked_destination() {
        use std::os::unix::fs::symlink;

        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().join("vault"));
        let trashed = trash_note(&vault, "Note");
        let folder = create_dir(&vault.path, "Folder").unwrap();
        let outside = create_dir(dir.path(), "outside").unwrap();
        create_dir(outside.path(), "nested").unwrap();
        symlink(folder.path(), vault.path.join("linked folder")).unwrap();
        symlink(outside.path(), vault.path.join("linked outside")).unwrap();
        let destinations = [
            Directory::new("linked folder", &vault.path.join("linked folder")),
            Directory::new("nested", &vault.path.join("linked outside/nested")),
        ];

        for destination in destinations {
            assert!(is_invalid_path(
                vault.restore(trashed.clone(), &destination)
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn restore_rejects_symlinked_entry() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        trash_note(&vault, "Note");
        let other = create_note(&vault.path, "Other").unwrap();
        let link = vault.path.join(".trash/Link.md");
        std::os::unix::fs::symlink(other.path(), &link).unwrap();

        assert!(is_invalid_path(vault.restore(
            VaultEntry::File(Note::new_unchecked("Link", &link)),
            &root(&vault)
        )));
    }

    #[cfg(unix)]
    #[test]
    fn trash_and_restore_work_through_symlinked_vault() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("vault")).unwrap();
        let link = dir.path().join("linked vault");
        std::os::unix::fs::symlink(dir.path().join("vault"), &link).unwrap();
        let vault = vault_at(link);
        let note = create_note(&vault.path, "Note").unwrap();

        let trashed = vault.trash(VaultEntry::File(note.clone())).unwrap();
        assert_eq!(vault.trashed().unwrap(), std::slice::from_ref(&trashed));

        let restored = vault.restore(trashed, &root(&vault)).unwrap();
        assert_eq!(restored.path(), note.path());
    }

    #[test]
    fn delete_note_moves_to_trash_preserves_collisions_and_restores() {
        let dir = tempdir().unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };
        let notes_dir = create_dir(&vault.path, "notes").unwrap();

        let first = create_note(notes_dir.path(), "57.02 Café").unwrap();
        fs::write(first.path(), "v1").unwrap();
        let trashed_first = vault.delete_note(first.clone()).unwrap();
        assert!(!first.path().exists());
        assert_eq!(
            trashed_first.path(),
            vault.path.join(".trash/57.02 Café.md")
        );

        let second = create_note(notes_dir.path(), "57.02 Café").unwrap();
        let trashed_second = vault.delete_note(second).unwrap();
        assert_eq!(
            trashed_second.path(),
            vault.path.join(".trash/57.02 Café 1.md")
        );

        let restored = vault.restore(trashed_first, &notes_dir).unwrap();
        assert_eq!(restored.path(), first.path());
        assert_eq!(fs::read_to_string(restored.path()).unwrap(), "v1");
        assert!(matches!(
            vault.delete_note(Note::new_unchecked("Missing", &vault.path.join("Missing.md"))),
            Err(Error::Io(err)) if err.kind() == io::ErrorKind::NotFound
        ));
    }

    fn write_note(path: &Path, content: &str) -> Note {
        fs::write(path, content).unwrap();
        Note::try_from((basename(path, Some("md")).unwrap(), path.to_path_buf())).unwrap()
    }

    #[test]
    fn rename_note_keeps_content() {
        let dir = tempdir().unwrap();
        let note = write_note(&dir.path().join("Note.md"), "content");

        let renamed = rename_note(note.clone(), "Renamed").unwrap();

        assert_eq!(renamed.name(), "Renamed");
        assert_eq!(renamed.path(), dir.path().join("Renamed.md"));
        assert_eq!(fs::read_to_string(renamed.path()).unwrap(), "content");
        assert!(!note.path().exists());
    }

    #[test]
    fn rename_note_rejects_existing_name_and_keeps_both_notes() {
        let dir = tempdir().unwrap();
        let note = write_note(&dir.path().join("Note.md"), "note");
        let other = write_note(&dir.path().join("Other.md"), "other");

        assert!(is_io_error(
            rename_note(note.clone(), "Other.md"),
            io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read_to_string(note.path()).unwrap(), "note");
        assert_eq!(fs::read_to_string(other.path()).unwrap(), "other");
    }

    #[test]
    fn rename_note_rejects_empty_name() {
        let dir = tempdir().unwrap();
        let note = create_note(dir.path(), "Note").unwrap();

        assert!(matches!(
            rename_note(note, ""),
            Err(Error::EmptyFileName(_))
        ));
    }

    #[test]
    fn rename_dir_moves_nested_entries() {
        let dir = tempdir().unwrap();
        let folder = create_dir(dir.path(), "Folder").unwrap();
        create_note(folder.path(), "Inner").unwrap();

        let renamed = rename_dir(folder.clone(), "Renamed").unwrap();

        assert_eq!(renamed.name(), "Renamed");
        assert_eq!(renamed.path(), dir.path().join("Renamed"));
        assert!(renamed.path().join("Inner.md").is_file());
        assert!(!folder.path().exists());
    }

    #[test]
    fn rename_dir_rejects_existing_name_and_keeps_both_entries() {
        let dir = tempdir().unwrap();
        let folder = create_dir(dir.path(), "Folder").unwrap();
        create_note(folder.path(), "Inner").unwrap();
        create_dir(dir.path(), "Other").unwrap();
        fs::write(dir.path().join("File"), "").unwrap();

        for taken in ["Other", "File"] {
            assert!(is_io_error(
                rename_dir(folder.clone(), taken),
                io::ErrorKind::AlreadyExists
            ));
        }
        assert!(folder.path().join("Inner.md").is_file());
        assert!(dir.path().join("Other").is_dir());
        assert!(dir.path().join("File").is_file());
    }

    #[test]
    fn rename_dir_rejects_empty_name() {
        let dir = tempdir().unwrap();
        let folder = create_dir(dir.path(), "Folder").unwrap();

        assert!(matches!(
            rename_dir(folder, ""),
            Err(Error::EmptyFileName(_))
        ));
    }

    #[test]
    fn move_note_to_keeps_name_and_content() {
        let dir = tempdir().unwrap();
        let note = write_note(&dir.path().join("Note.md"), "content");
        let archive = create_dir(dir.path(), "archive").unwrap();

        let moved = move_note_to(note.clone(), archive).unwrap();

        assert_eq!(moved.name(), "Note");
        assert_eq!(moved.path(), dir.path().join("archive/Note.md"));
        assert_eq!(fs::read_to_string(moved.path()).unwrap(), "content");
        assert!(!note.path().exists());
    }

    #[test]
    fn move_note_to_rejects_existing_name_and_keeps_both_notes() {
        let dir = tempdir().unwrap();
        let note = write_note(&dir.path().join("Note.md"), "source");
        let archive = create_dir(dir.path(), "archive").unwrap();
        let existing = write_note(&archive.path().join("Note.md"), "existing");

        assert!(is_io_error(
            move_note_to(note.clone(), archive),
            io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read_to_string(note.path()).unwrap(), "source");
        assert_eq!(fs::read_to_string(existing.path()).unwrap(), "existing");
    }

    #[test]
    fn move_dir_to_moves_nested_entries() {
        let dir = tempdir().unwrap();
        let notes = create_dir(dir.path(), "notes").unwrap();
        create_note(notes.path(), "Inner").unwrap();
        let archive = create_dir(dir.path(), "archive").unwrap();

        let moved = move_dir_to(notes.clone(), archive).unwrap();

        assert_eq!(moved.name(), "notes");
        assert_eq!(moved.path(), dir.path().join("archive/notes"));
        assert!(moved.path().join("Inner.md").is_file());
        assert!(!notes.path().exists());
    }

    #[test]
    fn move_dir_to_rejects_existing_name_and_keeps_both_dirs() {
        let dir = tempdir().unwrap();
        let notes = create_dir(dir.path(), "notes").unwrap();
        create_note(notes.path(), "Source").unwrap();
        let archive = create_dir(dir.path(), "archive").unwrap();
        let existing = create_dir(archive.path(), "notes").unwrap();
        create_note(existing.path(), "Existing").unwrap();

        assert!(is_io_error(
            move_dir_to(notes.clone(), archive),
            io::ErrorKind::AlreadyExists
        ));
        assert!(notes.path().join("Source.md").is_file());
        assert!(existing.path().join("Existing.md").is_file());
        assert!(!existing.path().join("Source.md").exists());
    }

    #[test]
    fn create_note_numbers_colliding_names_and_keeps_existing_content() {
        let dir = tempdir().unwrap();
        let first = create_note(dir.path(), "/notes/Note").unwrap();
        fs::write(first.path(), "first").unwrap();

        let second = create_note(dir.path(), "notes/Note.md").unwrap();
        let third = create_note(dir.path(), "notes/Note").unwrap();

        assert_eq!(first.path(), dir.path().join("notes/Note.md"));
        assert_eq!(second.name(), "Note 1");
        assert_eq!(second.path(), dir.path().join("notes/Note 1.md"));
        assert_eq!(third.name(), "Note 2");
        assert_eq!(fs::read_to_string(first.path()).unwrap(), "first");
        assert_eq!(fs::read_to_string(second.path()).unwrap(), "");
    }

    #[test]
    fn create_dir_numbers_colliding_names() {
        let dir = tempdir().unwrap();
        let first = create_dir(dir.path(), "/sub/Folder").unwrap();
        create_note(first.path(), "Inner").unwrap();
        fs::write(dir.path().join("sub/Folder 1"), "").unwrap();

        let second = create_dir(dir.path(), "sub/Folder").unwrap();

        assert_eq!(first.path(), dir.path().join("sub/Folder"));
        assert_eq!(second.name(), "Folder 2");
        assert!(second.path().is_dir());
        assert!(first.path().join("Inner.md").is_file());
    }

    #[test]
    fn create_untitled_note_and_dir_number_their_own_kind() {
        let dir = tempdir().unwrap();
        let names = |entries: [&str; 2]| entries.map(str::to_string);

        let notes = [(); 2].map(|_| create_untitled_note(dir.path()).unwrap());
        let dirs = [(); 2].map(|_| create_untitled_dir(dir.path()).unwrap());

        assert_eq!(
            notes.each_ref().map(|note| note.name().to_string()),
            names(["Untitled", "Untitled 1"])
        );
        assert_eq!(
            dirs.each_ref().map(|dir| dir.name().to_string()),
            names(["Untitled", "Untitled 1"])
        );
        assert!(notes.iter().all(|note| note.path().is_file()));
        assert!(dirs.iter().all(|dir| dir.path().is_dir()));
    }

    #[test]
    fn find_available_path_name_takes_the_first_free_number() {
        let dir = tempdir().unwrap();
        ["Note.md", "Note 1.md", "Note 3.md", "Note 2"]
            .iter()
            .for_each(|name| fs::write(dir.path().join(name), "").unwrap());

        assert_eq!(
            find_available_path_name(dir.path(), "/Note", Some("md")).unwrap(),
            ("Note 2".to_string(), dir.path().join("Note 2.md"))
        );
        assert_eq!(
            find_available_path_name(dir.path(), "Note", None).unwrap(),
            ("Note".to_string(), dir.path().join("Note"))
        );
    }

    #[test]
    fn find_available_path_name_gives_up_after_max_attempts() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Note.md"), "").unwrap();
        (1..=999).for_each(|n| fs::write(dir.path().join(format!("Note {n}.md")), "").unwrap());

        assert!(matches!(
            find_available_path_name(dir.path(), "Note", Some("md")),
            Err(Error::MaxAttemptsExceeded { name, max_attempts: 999 }) if name == "Note"
        ));
    }

    #[test]
    fn update_wiki_links_rewrites_plain_aliased_and_heading_links_in_subdirectories() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        fs::create_dir_all(vault.path.join("a/b")).unwrap();
        let root_note = vault.path.join("Root.md");
        let nested_note = vault.path.join("a/b/Nested.md");
        fs::write(&root_note, "[[Old]] and [[Old|alias]]").unwrap();
        fs::write(&nested_note, "See [[Old#Heading]].\n[[Old|x]] [[Old]]").unwrap();

        update_wiki_links(
            &vault,
            &vault.path.join("a/Old.md"),
            &vault.path.join("a/New.md"),
        )
        .unwrap();

        assert_eq!(
            fs::read_to_string(&root_note).unwrap(),
            "[[New]] and [[New|alias]]"
        );
        assert_eq!(
            fs::read_to_string(&nested_note).unwrap(),
            "See [[New#Heading]].\n[[New|x]] [[New]]"
        );
    }

    #[test]
    fn update_wiki_links_leaves_links_to_other_names_unchanged() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let content = "[[Old Note]] [[Older|Old]] [[My Old]] [[Old Note#Old]] Old";
        let note = vault.path.join("Note.md");
        fs::write(&note, content).unwrap();

        update_wiki_links(
            &vault,
            &vault.path.join("Old.md"),
            &vault.path.join("New.md"),
        )
        .unwrap();

        assert_eq!(fs::read_to_string(&note).unwrap(), content);
    }

    #[test]
    fn update_wiki_links_keeps_notes_when_only_the_directory_changes() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let note = vault.path.join("Note.md");
        fs::write(&note, "[[Same]]").unwrap();

        update_wiki_links(
            &vault,
            &vault.path.join("a/Same.md"),
            &vault.path.join("b/Same.md"),
        )
        .unwrap();

        assert_eq!(fs::read_to_string(&note).unwrap(), "[[Same]]");
    }

    #[test]
    fn trash_takes_the_note_out_of_the_vault_and_restore_brings_it_back() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let folder = create_dir(&vault.path, "Folder").unwrap();
        let note = write_note(&folder.path().join("Note.md"), "content");

        let trashed = vault.delete_note(note.clone()).unwrap();

        assert_eq!(fs::read_to_string(trashed.path()).unwrap(), "content");
        assert!(folder.path().is_dir());
        assert_eq!(names(&vault.entries()), ["Folder"]);
        assert!(vault.notes().is_empty());
        assert_eq!(vault.find_note("Note"), None);

        vault.restore(trashed, &folder).unwrap();

        assert_eq!(vault.find_note("Note"), Some(note));
    }

    #[test]
    fn update_wiki_links_leaves_trashed_notes_unchanged() {
        let dir = tempdir().unwrap();
        let vault = vault_at(dir.path().to_path_buf());
        let note = write_note(&vault.path.join("Note.md"), "[[Old]]");
        let trashed = vault.delete_note(note).unwrap();

        update_wiki_links(
            &vault,
            &vault.path.join("Old.md"),
            &vault.path.join("New.md"),
        )
        .unwrap();

        assert_eq!(fs::read_to_string(trashed.path()).unwrap(), "[[Old]]");
    }
}
