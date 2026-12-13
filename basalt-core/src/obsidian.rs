//! Obsidian configuration, vaults, notes and the files in them.
//!
//! - [`config`]: read the vaults from Obsidian's `obsidian.json` file into an
//!   [`ObsidianConfig`].
//! - [`vault`]: list the notes of a [`Vault`] as a flat list or as a tree of [`VaultEntry`]
//!   values, and create, rename, move, trash, restore and delete notes and folders.
//! - [`note`] and [`directory`]: a [`Note`] and a [`Directory`](directory::Directory) in a vault.
//! - [`vault_filter`]: the [`VaultFilter`] that leaves out hidden entries and the vault's
//!   "Excluded files".
//! - [`links`]: find wiki links with a [`LinkIndex`] and rewrite them with a [`LinkRename`].
//! - [`workspace`]: read and write the open tabs of a vault as a [`Workspace`].
//!
//! All fallible operations return [`Result`], with [`Error`] as the error type.
//!
//! # Example
//!
//! ```
//! use basalt_core::obsidian::{self, Error, Vault};
//!
//! let dir = tempfile::tempdir()?;
//! let vault = Vault { path: dir.path().to_path_buf(), ..Default::default() };
//!
//! let note = obsidian::vault::create_note(&vault.path, "Ideas")?;
//!
//! assert_eq!(vault.find_note("Ideas"), Some(note));
//! # Ok::<(), Error>(())
//! ```
use std::{io, path::PathBuf, result};

pub mod config;
pub mod directory;
pub mod links;
pub mod note;
pub mod vault;
mod vault_entry;
pub mod vault_filter;
pub mod workspace;

pub use config::ObsidianConfig;
pub use links::{LinkIndex, LinkRename};
pub use note::Note;
pub use vault::*;
pub use vault_entry::FindNote;
pub use vault_entry::VaultEntry;
pub use vault_filter::VaultFilter;
pub use workspace::Workspace;

/// A [`std::result::Result`] type for fallible operations in [`crate::obsidian`].
///
/// For convenience of use and to avoid writing [`Error`] directly.
/// All fallible operations return [`Error`] as the error variant.
///
/// # Examples
///
/// ```
/// use std::path::Path;
/// use basalt_core::obsidian;
///
/// let config_result = obsidian::config::load_from(Path::new("./nonexistent"));
/// assert_eq!(config_result.is_err(), true);
/// ```
pub type Result<T> = result::Result<T, Error>;

/// Error type for fallible operations in this [`crate`].
///
/// Implements [`std::error::Error`] via [thiserror](https://docs.rs/thiserror).
#[derive(thiserror::Error, Debug)]
pub enum Error {
    /// Expected resource behind a path was not found.
    #[error("Path not found: {0}")]
    PathNotFound(String),

    /// Failed to extract a valid name from the path.
    #[error("Invalid path name: {0}")]
    InvalidPathName(PathBuf),

    /// Filename was empty
    #[error("Empty filename for path: {0}")]
    EmptyFileName(PathBuf),

    /// JSON (de)serialization error, from [`serde_json::Error`].
    #[error("JSON (de)serialization error: {0}")]
    Json(#[from] serde_json::Error),

    /// I/O error, from [`std::io::Error`].
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    /// Exceeded maximum attempts while searching for an available note name.
    ///
    /// This occurs when creating a note with a name that already exists, and all
    /// numbered variants (e.g., "Name 1", "Name 2", ..., "Name 999") also exist.
    #[error("Failed to find available name for '{name}' after {max_attempts} attempts")]
    MaxAttemptsExceeded {
        /// The base name that was attempted
        name: String,
        /// The maximum number of attempts made
        max_attempts: usize,
    },
}
