use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver},
        Arc,
    },
    time::Duration,
};

use basalt_core::obsidian::VaultFilter;
use notify_debouncer_full::{
    new_debouncer,
    notify::{
        event::{EventKind, ModifyKind},
        RecommendedWatcher, RecursiveMode, WatcherKind,
    },
    DebounceEventResult, Debouncer, RecommendedCache,
};

const DEBOUNCE: Duration = Duration::from_millis(250);

type VaultDebouncer = Debouncer<RecommendedWatcher, RecommendedCache>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChangeKind {
    /// An entry was created, removed or renamed.
    Tree,
    /// The content of an existing entry changed.
    Content,
}

struct Change {
    path: PathBuf,
    kind: ChangeKind,
}

/// What changed in the vault since the last drain.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    /// True if a note or a directory was created, removed or renamed.
    pub tree: bool,
    /// The notes and directories that changed, below the vault path as it was opened.
    pub paths: Vec<PathBuf>,
}

pub struct VaultWatcher {
    debouncer: VaultDebouncer,
    rx: Receiver<Vec<Change>>,
    path: PathBuf,
    root: PathBuf,
    filter: Arc<VaultFilter>,
    /// Directories watched one by one, or `None` if the whole vault is watched recursively.
    watched_dirs: Option<HashSet<PathBuf>>,
}

impl VaultWatcher {
    /// Watches the vault at `path`, leaving out what `filter` ignores.
    ///
    /// With backends that put a watch on every directory, such as inotify, only the directories
    /// `filter` keeps are watched, one by one, so `.git` or excluded folders cost no watches. The
    /// watched set follows directories as they are created, renamed or removed. Backends that
    /// watch a tree natively (FSEvents, ReadDirectoryChangesW) watch the vault recursively and
    /// only filter the events.
    pub fn new(path: &Path, filter: VaultFilter) -> notify_debouncer_full::notify::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<Change>>();
        let filter = Arc::new(filter);

        // FSEvents reports canonical paths, so a vault opened through a symlink must be matched
        // against its canonical path.
        let root = path.canonicalize()?;
        let event_root = root.clone();
        let event_filter = Arc::clone(&filter);
        let mut debouncer = new_debouncer(DEBOUNCE, None, move |result: DebounceEventResult| {
            let Ok(events) = result else { return };
            let changes: Vec<Change> = events
                .iter()
                .filter_map(|event| Some((change_kind(&event.kind)?, &event.paths)))
                .flat_map(|(kind, paths)| {
                    paths.iter().map(move |path| Change {
                        path: path.clone(),
                        kind,
                    })
                })
                .filter(|change| !is_ignored(&event_root, &event_filter, &change.path))
                .collect();
            if !changes.is_empty() {
                let _ = tx.send(changes);
            }
        })?;

        let watched_dirs = match VaultDebouncer::kind() {
            WatcherKind::Fsevent | WatcherKind::ReadDirectoryChangesWatcher => {
                debouncer.watch(&root, RecursiveMode::Recursive)?;
                None
            }
            _ => {
                debouncer.watch(&root, RecursiveMode::NonRecursive)?;
                let mut watched_dirs = HashSet::from([root.clone()]);
                watch_dirs(&mut debouncer, &mut watched_dirs, &root, &filter, &root);
                Some(watched_dirs)
            }
        };

        Ok(VaultWatcher {
            debouncer,
            rx,
            path: path.to_path_buf(),
            root,
            filter,
            watched_dirs,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Drains all pending events and returns the changes relevant to the explorer and the link
    /// index. Keeps the per-directory watches in step with the events.
    pub fn drain(&mut self) -> Changes {
        let changes: Vec<Change> = self.rx.try_iter().flatten().collect();
        changes
            .iter()
            .filter(|change| change.kind == ChangeKind::Tree)
            .for_each(|change| self.update_watches(&change.path));

        let relevant: Vec<Change> = changes
            .into_iter()
            .filter(|change| has_relevant_extension(&change.path))
            .collect();
        let mut paths: Vec<PathBuf> = relevant
            .iter()
            .map(|change| {
                self.path
                    .join(change.path.strip_prefix(&self.root).unwrap_or(&change.path))
            })
            .collect();
        paths.sort();
        paths.dedup();

        Changes {
            tree: relevant
                .iter()
                .any(|change| change.kind == ChangeKind::Tree),
            paths,
        }
    }

    fn update_watches(&mut self, path: &Path) {
        let Some(watched_dirs) = self.watched_dirs.as_mut() else {
            return;
        };

        if is_dir(path) {
            if !watched_dirs.contains(path)
                && self
                    .debouncer
                    .watch(path, RecursiveMode::NonRecursive)
                    .is_ok()
            {
                watched_dirs.insert(path.to_path_buf());
                // The directory may have been filled before its watch was added.
                watch_dirs(
                    &mut self.debouncer,
                    watched_dirs,
                    &self.root,
                    &self.filter,
                    path,
                );
            }
        } else if watched_dirs.contains(path) {
            // Removed or renamed away. Inotify drops the watch of a removed directory by itself,
            // but keeps watching a renamed one under its old path.
            watched_dirs.retain(|dir| {
                let gone = dir.starts_with(path);
                if gone {
                    let _ = self.debouncer.unwatch(dir);
                }
                !gone
            });
        }
    }
}

/// Watches every directory below `dir` that `filter` keeps, without following symlinks.
fn watch_dirs(
    debouncer: &mut VaultDebouncer,
    watched_dirs: &mut HashSet<PathBuf>,
    root: &Path,
    filter: &VaultFilter,
    dir: &Path,
) {
    for subdir in subdirs(root, filter, dir) {
        if !watched_dirs.contains(&subdir)
            && debouncer
                .watch(&subdir, RecursiveMode::NonRecursive)
                .is_ok()
        {
            watched_dirs.insert(subdir);
        }
    }
}

/// Returns every directory below `dir` that `filter` keeps, without following symlinks.
fn subdirs(root: &Path, filter: &VaultFilter, dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| !is_ignored(root, filter, path))
        .flat_map(|path| {
            let mut dirs = subdirs(root, filter, &path);
            dirs.push(path);
            dirs
        })
        .collect()
}

/// Returns `None` for events that change neither the vault's tree nor the content of a note:
/// reads, and writes to metadata.
fn change_kind(kind: &EventKind) -> Option<ChangeKind> {
    match kind {
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_)) => None,
        EventKind::Modify(ModifyKind::Data(_)) => Some(ChangeKind::Content),
        _ => Some(ChangeKind::Tree),
    }
}

/// Returns true for a directory that is not a symlink.
fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Returns true if `path`, or any directory it is in below `root`, is ignored by `filter`.
/// Paths outside `root` are ignored.
fn is_ignored(root: &Path, filter: &VaultFilter, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return true;
    };

    relative
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .any(|ancestor| filter.is_ignored(ancestor, ancestor != relative || is_dir(path)))
}

fn has_relevant_extension(path: &Path) -> bool {
    // Accept Markdown files and paths with no extension (directories or
    // unknown — the explorer rescan will sort them out).
    match path.extension() {
        Some(ext) => ext == "md",
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::Sandbox;

    fn is_relevant_path(path: &str) -> bool {
        let path = Path::new(path);
        !is_ignored(Path::new("/vault"), &VaultFilter::default(), path)
            && has_relevant_extension(path)
    }

    #[test]
    fn markdown_files_are_relevant() {
        assert!(is_relevant_path("/vault/note.md"));
        assert!(is_relevant_path("/vault/sub/note.md"));
    }

    #[test]
    fn directories_are_relevant() {
        assert!(is_relevant_path("/vault/new-folder"));
    }

    #[test]
    fn hidden_paths_are_ignored() {
        assert!(!is_relevant_path("/vault/.obsidian/workspace.json"));
        assert!(!is_relevant_path("/vault/.git/HEAD"));
        assert!(!is_relevant_path("/vault/.DS_Store"));
        assert!(!is_relevant_path("/vault/sub/.trash/note.md"));
    }

    #[test]
    fn non_markdown_files_are_ignored() {
        assert!(!is_relevant_path("/vault/image.png"));
        assert!(!is_relevant_path("/vault/note.md.swp"));
    }

    #[test]
    fn hidden_directories_above_the_vault_are_not_ignored() {
        let root = Path::new("/home/user/.vaults/notes");
        let path = Path::new("/home/user/.vaults/notes/note.md");
        assert!(!is_ignored(root, &VaultFilter::default(), path));
    }

    #[test]
    fn paths_outside_the_vault_are_ignored() {
        let path = Path::new("/elsewhere/note.md");
        assert!(is_ignored(
            Path::new("/vault"),
            &VaultFilter::default(),
            path
        ));
    }

    #[test]
    fn paths_inside_ignored_directories_are_ignored() {
        let root = Path::new("/vault");
        let filter = VaultFilter::from_user_ignore_filters(["Archive/"]);
        assert!(is_ignored(
            root,
            &filter,
            Path::new("/vault/Archive/old.md")
        ));
        assert!(is_ignored(
            root,
            &filter,
            Path::new("/vault/notes/.git/HEAD")
        ));
        assert!(!is_ignored(
            root,
            &filter,
            Path::new("/vault/Notes/note.md")
        ));
    }

    fn vault_with_ignored_dirs() -> Sandbox {
        let dir = Sandbox::empty().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::create_dir_all(root.join("Archive/2020")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root, root.join("a/loop")).unwrap();
        dir
    }

    #[test]
    fn subdirs_skips_ignored_and_symlinked_directories() {
        let dir = vault_with_ignored_dirs();
        let root = dir.path();
        let filter = VaultFilter::from_user_ignore_filters(["Archive/"]);

        let subdirs: HashSet<PathBuf> = subdirs(root, &filter, root).into_iter().collect();

        assert_eq!(subdirs, HashSet::from([root.join("a"), root.join("a/b")]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn watches_follow_created_and_removed_directories() {
        let dir = vault_with_ignored_dirs();
        let root = dir.path();
        let filter = VaultFilter::from_user_ignore_filters(["Archive/"]);

        let mut watcher = VaultWatcher::new(root, filter).unwrap();
        let watched = |watcher: &VaultWatcher| watcher.watched_dirs.clone().unwrap();
        assert_eq!(
            watched(&watcher),
            HashSet::from([root.to_path_buf(), root.join("a"), root.join("a/b")])
        );

        fs::create_dir_all(root.join("c/d")).unwrap();
        watcher.update_watches(&root.join("c"));
        assert!(watched(&watcher).contains(&root.join("c/d")));

        fs::remove_dir_all(root.join("a")).unwrap();
        watcher.update_watches(&root.join("a"));
        assert_eq!(
            watched(&watcher),
            HashSet::from([root.to_path_buf(), root.join("c"), root.join("c/d")])
        );
    }

    /// FSEvents can deliver stale events from before the watch started, such as the creation of
    /// the vault directory, so polling stops only at the changes that name `path`.
    fn changes_to(watcher: &mut VaultWatcher, path: &Path) -> Changes {
        (0..20)
            .map(|_| {
                std::thread::sleep(DEBOUNCE);
                watcher.drain()
            })
            .find(|changes| changes.paths.iter().any(|changed| changed == path))
            .unwrap_or_default()
    }

    #[test]
    fn events_are_tree_changes_content_changes_or_neither() {
        use notify_debouncer_full::notify::event::{
            AccessKind, CreateKind, DataChange, MetadataKind, RemoveKind, RenameMode,
        };

        let kind = |kind| change_kind(&kind);
        assert_eq!(kind(EventKind::Access(AccessKind::Any)), None);
        assert_eq!(
            kind(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any))),
            None
        );
        assert_eq!(
            kind(EventKind::Modify(ModifyKind::Data(DataChange::Any))),
            Some(ChangeKind::Content)
        );
        for tree in [
            EventKind::Create(CreateKind::File),
            EventKind::Remove(RemoveKind::Any),
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            EventKind::Modify(ModifyKind::Any),
            EventKind::Any,
        ] {
            assert_eq!(kind(tree), Some(ChangeKind::Tree));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn watcher_reports_edits_apart_from_new_notes() {
        let dir = Sandbox::empty().unwrap();
        let note = dir.path().join("note.md");
        fs::write(&note, "").unwrap();

        let mut watcher = VaultWatcher::new(dir.path(), VaultFilter::default()).unwrap();
        std::thread::sleep(DEBOUNCE);
        fs::read_to_string(&note).unwrap();
        fs::write(&note, "edited").unwrap();
        let edited = changes_to(&mut watcher, &note);
        assert!(!edited.tree);
        assert_eq!(edited.paths, [note]);

        let other = dir.path().join("other.md");
        fs::write(&other, "").unwrap();
        let created = changes_to(&mut watcher, &other);
        assert!(created.tree);
        assert!(created.paths.contains(&other));
    }

    #[cfg(unix)]
    #[test]
    fn watcher_reports_changes_in_a_vault_opened_through_a_symlink() {
        let dir = Sandbox::empty().unwrap();
        fs::create_dir(dir.path().join("vault")).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("vault"), &link).unwrap();

        let mut watcher = VaultWatcher::new(&link, VaultFilter::default()).unwrap();
        std::thread::sleep(DEBOUNCE);
        fs::write(link.join("note.md"), "").unwrap();

        let note = link.join("note.md");
        let changes = changes_to(&mut watcher, &note);
        assert!(changes.tree);
        assert!(changes.paths.contains(&note));
    }
}
