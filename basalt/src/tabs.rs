use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

use basalt_core::obsidian::LinkRename;

use crate::{app::SelectedNote, config::Theme, note_editor::state::NoteEditorState};

#[derive(Clone)]
pub enum TabEditor<'a> {
    Pending,
    Loaded(Box<NoteEditorState<'a>>),
}

impl<'a> TabEditor<'a> {
    fn loaded(&self) -> Option<&NoteEditorState<'a>> {
        match self {
            TabEditor::Loaded(editor) => Some(editor),
            TabEditor::Pending => None,
        }
    }

    fn loaded_mut(&mut self) -> Option<&mut NoteEditorState<'a>> {
        match self {
            TabEditor::Loaded(editor) => Some(editor),
            TabEditor::Pending => None,
        }
    }

    fn modified(&self) -> bool {
        self.loaded().is_some_and(|editor| editor.modified())
    }
}

#[derive(Clone)]
pub struct Tab<'a> {
    pub note: SelectedNote,
    pub editor: TabEditor<'a>,
}

impl Tab<'_> {
    fn autosave(&mut self) -> Option<io::Result<PathBuf>> {
        let editor = self.editor.loaded_mut()?;
        match editor.autosave() {
            Ok(false) => None,
            Ok(true) => Some(Ok(self.note.path().to_path_buf())),
            Err(error) => Some(Err(error)),
        }
    }

    fn save(&mut self) -> io::Result<()> {
        let Some(editor) = self.editor.loaded_mut() else {
            return Ok(());
        };
        editor.commit_text_buffer();
        editor.save_to_file()?;
        self.note.set_content(&editor.content);
        Ok(())
    }
}

#[derive(Default, Clone)]
pub struct Tabs<'a> {
    tabs: Vec<Tab<'a>>,
    active: usize,
}

impl<'a> Tabs<'a> {
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_note(&self) -> Option<&SelectedNote> {
        self.tabs.get(self.active).map(|tab| &tab.note)
    }

    pub fn notes(&self) -> impl Iterator<Item = &SelectedNote> {
        self.tabs.iter().map(|tab| &tab.note)
    }

    pub fn active_note_mut(&mut self) -> Option<&mut SelectedNote> {
        self.tabs.get_mut(self.active).map(|tab| &mut tab.note)
    }

    pub fn active_editor(&self) -> Option<&NoteEditorState<'a>> {
        self.tabs
            .get(self.active)
            .and_then(|tab| tab.editor.loaded())
    }

    pub fn active_editor_mut(&mut self) -> Option<&mut NoteEditorState<'a>> {
        self.tabs
            .get_mut(self.active)
            .and_then(|tab| tab.editor.loaded_mut())
    }

    pub fn modified_count(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.editor.modified()).count()
    }

    pub fn active_modified(&self) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|tab| tab.editor.modified())
    }

    pub fn save_modified(&mut self) -> io::Result<()> {
        self.tabs
            .iter_mut()
            .filter(|tab| tab.editor.modified())
            .try_for_each(Tab::save)
    }

    pub fn save_active(&mut self) -> io::Result<()> {
        self.tabs.get_mut(self.active).map_or(Ok(()), Tab::save)
    }

    pub fn active_is_pending(&self) -> bool {
        self.tabs
            .get(self.active)
            .is_some_and(|tab| matches!(tab.editor, TabEditor::Pending))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab<'a>> {
        self.tabs.get_mut(self.active)
    }

    pub fn pending_notes(&self) -> impl Iterator<Item = &SelectedNote> {
        self.tabs
            .iter()
            .filter(|tab| matches!(tab.editor, TabEditor::Pending))
            .map(|tab| &tab.note)
    }

    pub fn tab_mut(&mut self, path: &Path) -> Option<&mut Tab<'a>> {
        self.tabs.iter_mut().find(|tab| tab.note.path() == path)
    }

    /// Applies a theme to every loaded tab's editor so switching tabs never
    /// reveals a stale palette.
    pub fn set_theme(&mut self, theme: &Theme) {
        for tab in &mut self.tabs {
            if let Some(editor) = tab.editor.loaded_mut() {
                editor.set_theme(theme);
            }
        }
    }

    fn index_of(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.note.path() == path)
    }

    pub fn open_or_focus(&mut self, path: &Path) -> bool {
        match self.index_of(path) {
            Some(index) => {
                self.active = index;
                true
            }
            None => false,
        }
    }

    /// Appends a pending tab without changing focus.
    pub fn open_pending(&mut self, note: SelectedNote) {
        self.tabs.push(Tab {
            note,
            editor: TabEditor::Pending,
        });
    }

    pub fn open(&mut self, tab: Tab<'a>) {
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    pub fn next(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
    }

    pub fn prev(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        }
    }

    pub fn close_active(&mut self) {
        if self.active < self.tabs.len() {
            self.tabs.remove(self.active);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    /// Closes the tab at `path` and keeps the focus on the active tab when that is another one.
    pub fn close(&mut self, path: &Path) {
        match self.index_of(path) {
            Some(index) if index == self.active => self.close_active(),
            Some(index) => {
                self.tabs.remove(index);
                if index < self.active {
                    self.active -= 1;
                }
            }
            None => {}
        }
    }

    /// Saves the tab at `path` when it has unsaved changes.
    pub fn save_if_modified(&mut self, path: &Path) -> io::Result<()> {
        self.tab_mut(path)
            .filter(|tab| tab.editor.modified())
            .map_or(Ok(()), Tab::save)
    }

    pub fn autosave_active(&mut self) -> Option<io::Result<PathBuf>> {
        self.tabs.get_mut(self.active).and_then(Tab::autosave)
    }

    pub fn autosave_all(&mut self) -> Vec<io::Result<PathBuf>> {
        self.tabs.iter_mut().filter_map(Tab::autosave).collect()
    }

    pub fn rename(&mut self, old: &Path, new: &Path, name: &str) {
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.note.path() == old) {
            tab.note.set_path(new);
            tab.note.set_name(name);
            if let Some(editor) = tab.editor.loaded_mut() {
                editor.set_filepath(new);
                editor.set_filename(name);
            }
        }
    }

    /// Points the wiki links in every loaded tab at the new name of a renamed note or directory.
    pub fn rewrite_links(&mut self, rename: &LinkRename) {
        for tab in &mut self.tabs {
            tab.note.set_content(&rename.apply(tab.note.content()));
            if let Some(editor) = tab.editor.loaded_mut() {
                editor.rewrite_links(rename);
            }
        }
    }

    pub(crate) fn titles(&self) -> Vec<(String, bool, bool)> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for tab in &self.tabs {
            *counts.entry(tab.note.name()).or_default() += 1;
        }
        self.tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let name = tab.note.name();
                let label = if counts[name] > 1 {
                    tab.note
                        .path()
                        .parent()
                        .and_then(|parent| parent.file_name())
                        .and_then(|dir| dir.to_str())
                        .map(|dir| format!("{dir}/{name}"))
                        .unwrap_or_else(|| name.to_string())
                } else {
                    name.to_string()
                };
                (label, index == self.active, tab.editor.modified())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::{config::Symbols, sandbox::Sandbox};

    fn tab(name: &str) -> Tab<'static> {
        tab_in("", name)
    }

    fn tab_in(dir: &str, name: &str) -> Tab<'static> {
        let path = PathBuf::from(format!("/vault/{dir}/{name}.md"));
        let editor = NoteEditorState::new("", name, &path, &Symbols::unicode());
        Tab {
            note: SelectedNote::new(name, &path, ""),
            editor: TabEditor::Loaded(Box::new(editor)),
        }
    }

    fn pending_note(name: &str) -> SelectedNote {
        let path = PathBuf::from(format!("/vault/{name}.md"));
        SelectedNote::new(name, &path, "")
    }

    #[test]
    fn open_focuses_new_tab() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open(tab("b"));
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("b"));
    }

    #[test]
    fn pending_notes_skips_loaded_tabs() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open_pending(pending_note("b"));
        tabs.open_pending(pending_note("c"));

        let names: Vec<&str> = tabs.pending_notes().map(SelectedNote::name).collect();

        assert_eq!(names, vec!["b", "c"]);
    }

    #[test]
    fn tab_mut_hydrates_a_pending_tab_by_path() {
        let mut tabs = Tabs::default();
        tabs.open_pending(pending_note("a"));

        let tab = tabs.tab_mut(Path::new("/vault/a.md")).unwrap();
        let editor = NoteEditorState::new("", "a", tab.note.path(), &Symbols::unicode());
        tab.editor = TabEditor::Loaded(Box::new(editor));

        assert!(tabs.pending_notes().next().is_none());
        assert!(tabs.active_editor().is_some());
        assert!(tabs.tab_mut(Path::new("/vault/missing.md")).is_none());
    }

    #[test]
    fn open_or_focus_reuses_open_tab() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open(tab("b"));

        assert!(tabs.open_or_focus(Path::new("/vault/a.md")));
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("a"));
        assert!(!tabs.open_or_focus(Path::new("/vault/c.md")));
    }

    #[test]
    fn next_and_prev_wrap_around() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open(tab("b"));

        tabs.next();
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("a"));
        tabs.prev();
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("b"));
    }

    #[test]
    fn close_active_clamps_focus() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open(tab("b"));

        tabs.close_active();
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("a"));
        tabs.close_active();
        assert!(tabs.is_empty());
        assert_eq!(tabs.active_note(), None);
    }

    #[test]
    fn close_keeps_focus_on_the_active_tab() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open(tab("b"));
        tabs.open(tab("c"));
        tabs.prev();

        tabs.close(Path::new("/vault/a.md"));
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("b"));
        tabs.close(Path::new("/vault/c.md"));
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("b"));
        tabs.close(Path::new("/vault/missing.md"));
        assert_eq!(tabs.len(), 1);
        tabs.close(Path::new("/vault/b.md"));
        assert!(tabs.is_empty());
    }

    #[test]
    fn open_pending_appends_without_changing_focus() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));

        tabs.open_pending(pending_note("b"));

        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("a"));
        assert!(!tabs.active_is_pending());
    }

    #[test]
    fn next_can_land_on_a_pending_tab() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open_pending(pending_note("b"));

        tabs.next();

        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("b"));
        assert!(tabs.active_is_pending());
        assert!(tabs.active_editor().is_none());
    }

    #[test]
    fn active_tab_mut_loads_a_pending_tab() {
        let mut tabs = Tabs::default();
        tabs.open_pending(pending_note("a"));

        let tab = tabs.active_tab_mut().unwrap();
        let editor = NoteEditorState::new("", "a", tab.note.path(), &Symbols::unicode());
        tab.editor = TabEditor::Loaded(Box::new(editor));

        assert!(!tabs.active_is_pending());
        assert!(tabs.active_editor().is_some());
    }

    #[test]
    fn close_active_can_leave_a_pending_tab_focused() {
        let mut tabs = Tabs::default();
        tabs.open(tab("a"));
        tabs.open_pending(pending_note("b"));
        tabs.next();

        tabs.close_active();

        assert_eq!(tabs.active_note().map(SelectedNote::name), Some("a"));
        assert!(!tabs.active_is_pending());
    }

    #[test]
    fn titles_report_pending_tabs_as_unmodified() {
        let mut tabs = Tabs::default();
        tabs.open_pending(pending_note("a"));

        let titles = tabs.titles();

        assert_eq!(titles, [("a".to_string(), true, false)]);
    }

    fn dirty_tab_at(path: &Path) -> Tab<'static> {
        let name = path.file_stem().and_then(|stem| stem.to_str()).unwrap();
        let mut editor = NoteEditorState::new("", name, path, &Symbols::unicode());
        editor.splice(0..0, name);
        Tab {
            note: SelectedNote::new(name, path, ""),
            editor: TabEditor::Loaded(Box::new(editor)),
        }
    }

    #[test]
    fn rewrite_links_keeps_the_modified_state_of_each_tab() {
        let rename = LinkRename::new(Path::new("/vault/old.md"), Path::new("/vault/new.md"))
            .unwrap()
            .unwrap();
        let clean_path = Path::new("/vault/clean.md");
        let mut tabs = Tabs::default();
        tabs.open(Tab {
            note: SelectedNote::new("clean", clean_path, "see [[old]]"),
            editor: TabEditor::Loaded(Box::new(NoteEditorState::new(
                "see [[old]]",
                "clean",
                clean_path,
                &Symbols::unicode(),
            ))),
        });
        let mut dirty = dirty_tab_at(Path::new("/vault/dirty.md"));
        if let TabEditor::Loaded(editor) = &mut dirty.editor {
            editor.splice(0..0, "[[old|alias]] ");
        }
        tabs.open(dirty);

        tabs.rewrite_links(&rename);

        let editors: Vec<(&str, bool)> = tabs
            .tabs
            .iter()
            .filter_map(|tab| tab.editor.loaded())
            .map(|editor| (editor.content.as_str(), editor.modified()))
            .collect();
        assert_eq!(
            editors,
            [("see [[new]]", false), ("[[new|alias]] dirty", true)]
        );
        assert_eq!(tabs.tabs[0].note.content(), "see [[new]]");
    }

    #[test]
    fn modified_count_covers_every_tab() {
        let mut tabs = Tabs::default();
        tabs.open(dirty_tab_at(Path::new("/vault/a.md")));
        tabs.open(tab("b"));
        tabs.open(dirty_tab_at(Path::new("/vault/c.md")));
        tabs.open_pending(pending_note("d"));
        tabs.next();

        assert_eq!(tabs.modified_count(), 2);
        assert!(!tabs.active_modified());
        tabs.prev();
        assert!(tabs.active_modified());
    }

    #[test]
    fn save_modified_writes_every_dirty_tab() {
        let dir = Sandbox::empty().unwrap();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
        let mut tabs = Tabs::default();
        tabs.open(dirty_tab_at(&a));
        tabs.open(dirty_tab_at(&b));

        tabs.save_modified().unwrap();

        assert_eq!(tabs.modified_count(), 0);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(tabs.active_note().map(SelectedNote::content), Some("b"));
    }

    #[test]
    fn save_active_leaves_other_tabs_dirty() {
        let dir = Sandbox::empty().unwrap();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
        let mut tabs = Tabs::default();
        tabs.open(dirty_tab_at(&a));
        tabs.open(dirty_tab_at(&b));

        tabs.save_active().unwrap();

        assert_eq!(tabs.modified_count(), 1);
        assert!(!a.exists());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
    }

    #[test]
    fn save_modified_reports_write_failures() {
        let mut tabs = Tabs::default();
        tabs.open(dirty_tab_at(Path::new("/nonexistent-basalt-dir/a.md")));

        assert!(tabs.save_modified().is_err());
        assert_eq!(tabs.modified_count(), 1);
    }

    #[test]
    fn same_name_tabs_are_disambiguated_by_parent() {
        let mut tabs = Tabs::default();
        tabs.open(tab_in("alpha", "note"));
        tabs.open(tab_in("beta", "note"));
        tabs.open(tab_in("gamma", "unique"));

        let labels: Vec<String> = tabs.titles().into_iter().map(|(label, ..)| label).collect();
        assert_eq!(labels, ["alpha/note", "beta/note", "unique"]);
    }

    fn edited_tab(dir: &Path, name: &str) -> Tab<'static> {
        let path = dir.join(format!("{name}.md"));
        let mut editor = NoteEditorState::new("", name, &path, &Symbols::unicode());
        editor.splice(0..0, name);
        Tab {
            note: SelectedNote::new(name, &path, ""),
            editor: TabEditor::Loaded(Box::new(editor)),
        }
    }

    #[test]
    fn autosave_active_writes_only_the_focused_tab() {
        let dir = Sandbox::empty().unwrap();
        let mut tabs = Tabs::default();
        tabs.open(edited_tab(dir.path(), "a"));
        tabs.open(edited_tab(dir.path(), "b"));

        let written = tabs.autosave_active().unwrap().unwrap();

        assert_eq!(written, dir.path().join("b.md"));
        assert_eq!(std::fs::read_to_string(&written).unwrap(), "b");
        assert!(!dir.path().join("a.md").exists());
        assert!(tabs.autosave_active().is_none());
    }

    #[test]
    fn autosave_all_writes_every_modified_tab() {
        let dir = Sandbox::empty().unwrap();
        let mut tabs = Tabs::default();
        tabs.open(edited_tab(dir.path(), "a"));
        tabs.open(tab("clean"));
        tabs.open_pending(pending_note("pending"));
        tabs.open(edited_tab(dir.path(), "b"));

        let written: Vec<PathBuf> = tabs.autosave_all().into_iter().flatten().collect();

        assert_eq!(written, [dir.path().join("a.md"), dir.path().join("b.md")]);
        assert!(tabs.titles().iter().all(|(_, _, modified)| !modified));
    }
}
