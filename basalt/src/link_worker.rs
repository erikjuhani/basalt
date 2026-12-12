use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Sender},
    thread,
};

use basalt_core::obsidian::{LinkIndex, LinkRename, Vault};
use tracing::{debug, warn};

enum Job {
    /// The notes and directories at these paths changed on disk.
    Refresh(Vec<PathBuf>),
    /// A note or a directory moved from `old` to `new` on disk.
    Rename { old: PathBuf, new: PathBuf },
}

/// Keeps the [`LinkIndex`] of one vault on a background thread, and runs the jobs that use it in
/// the order they were sent. A job sent while the index builds waits for it.
#[derive(Clone, Debug)]
pub struct LinkWorker {
    vault: PathBuf,
    jobs: Sender<Job>,
}

impl LinkWorker {
    pub fn spawn(vault: &Vault) -> Self {
        let (jobs, received) = mpsc::channel();
        let indexed = vault.clone();
        thread::spawn(move || {
            let mut index = LinkIndex::build(&indexed);
            debug!(vault = %indexed.path.display(), "built link index");
            received.into_iter().for_each(|job| run(&mut index, job));
        });
        Self {
            vault: vault.path.clone(),
            jobs,
        }
    }

    pub fn vault(&self) -> &Path {
        &self.vault
    }

    /// Reads the notes at or below `paths` again.
    pub fn refresh(&self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            let _ = self.jobs.send(Job::Refresh(paths));
        }
    }

    /// Rewrites the links to the old name of a note or a directory that moved from `old` to
    /// `new` on disk.
    pub fn rename(&self, old: &Path, new: &Path) {
        let _ = self.jobs.send(Job::Rename {
            old: old.to_path_buf(),
            new: new.to_path_buf(),
        });
    }
}

fn run(index: &mut LinkIndex, job: Job) {
    match job {
        Job::Refresh(paths) => paths.iter().for_each(|path| index.refresh(path)),
        Job::Rename { old, new } => {
            index.refresh(&old);
            index.refresh(&new);
            let rename = match LinkRename::new(&old, &new) {
                Ok(Some(rename)) => rename,
                Ok(None) => return,
                Err(error) => {
                    warn!(?error, "failed to update wiki links");
                    return;
                }
            };
            let linking: Vec<PathBuf> = index
                .linking_to(rename.old_name())
                .map(Path::to_path_buf)
                .collect();
            for note in linking {
                if let Err(error) = rename.rewrite(&note) {
                    warn!(?error, note = %note.display(), "failed to update wiki links");
                }
                index.refresh(&note);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn rename_rewrites_links_and_keeps_the_index_in_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::write(path("a.md"), "[[b]] and [[b|alias]]").unwrap();
        fs::write(path("b.md"), "self [[b#Heading]]").unwrap();
        fs::write(path("c.md"), "[[a]]").unwrap();
        let vault = Vault {
            path: dir.path().to_path_buf(),
            ..Default::default()
        };
        let mut index = LinkIndex::build(&vault);

        fs::rename(path("b.md"), path("renamed.md")).unwrap();
        run(
            &mut index,
            Job::Rename {
                old: path("b.md"),
                new: path("renamed.md"),
            },
        );
        fs::rename(path("renamed.md"), path("final.md")).unwrap();
        run(
            &mut index,
            Job::Rename {
                old: path("renamed.md"),
                new: path("final.md"),
            },
        );

        assert_eq!(
            fs::read_to_string(path("a.md")).unwrap(),
            "[[final]] and [[final|alias]]"
        );
        assert_eq!(
            fs::read_to_string(path("final.md")).unwrap(),
            "self [[final#Heading]]"
        );
        assert_eq!(fs::read_to_string(path("c.md")).unwrap(), "[[a]]");
    }
}
