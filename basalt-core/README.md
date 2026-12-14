# basalt-core

The core library of [Basalt](https://github.com/erikjuhani/basalt), a TUI
application for Obsidian vaults. The library reads and changes Obsidian
configuration, vaults and notes. It has no dependency on a terminal.

The crate has two modules:

- [`obsidian`](#obsidian): Obsidian configuration, vaults, notes, file
  operations, wiki links and workspace state.
- [`markdown`](#markdown): a Markdown parser that gives an AST of Basalt's own
  types.

## Obsidian

The `obsidian` module has these parts:

| Module | Main items | Purpose |
| --- | --- | --- |
| `obsidian::config` | `ObsidianConfig`, `load`, `load_from` | Read the vaults from Obsidian's `obsidian.json` file. |
| `obsidian::vault` | `Vault`, `create_note`, `rename_note`, `move_note_to`, `update_wiki_links` | Read the notes of a vault and do file operations on them. |
| `obsidian::note` | `Note` | A Markdown file in a vault. |
| `obsidian::directory` | `Directory` | A folder in a vault. |
| `obsidian` | `VaultEntry`, `FindNote` | The tree of folders and notes in a vault. |
| `obsidian::vault_filter` | `VaultFilter` | Decide which entries of a vault are left out. |
| `obsidian::links` | `LinkRename`, `LinkIndex` | Find and rewrite wiki links when a note gets a new name. |
| `obsidian::workspace` | `Workspace` | Read and write the open tabs of a vault. |

All fallible operations return `obsidian::Result`, with `obsidian::Error` as
the error type.

### Configuration

`config::load` reads `obsidian.json` from the Obsidian configuration directory
of the system. Use `ObsidianConfig::from` to make a configuration in code.

```rust
use basalt_core::obsidian::{ObsidianConfig, Vault};

let config = ObsidianConfig::from([
    ("Notes", Vault::default()),
    ("Work", Vault::default()),
]);

assert_eq!(config.vaults().len(), 2);
```

### Vaults and notes

A `Vault` gives its notes as a flat list or as a tree of `VaultEntry` values.
`Vault::find_note` resolves a wiki link target to a note.

```rust
use basalt_core::obsidian::{self, Error, FindNote, Vault};

let dir = tempfile::tempdir()?;
let vault = Vault { path: dir.path().to_path_buf(), ..Default::default() };

let projects = obsidian::vault::create_dir(&vault.path, "Projects")?;
let note = obsidian::vault::create_note(projects.path(), "Roadmap")?;

assert_eq!(vault.notes(), vec![note.clone()]);
assert_eq!(vault.find_note("roadmap"), Some(note.clone()));
assert_eq!(vault.entries().find_note(note.path()), Some(&note));
Ok::<(), Error>(())
```

### File operations

The functions in `obsidian::vault` create, rename and move notes and folders.
`update_wiki_links` rewrites the links to a renamed note in all notes of the
vault.

```rust
use std::fs;
use basalt_core::obsidian::{self, Error, Vault};

let dir = tempfile::tempdir()?;
let vault = Vault { path: dir.path().to_path_buf(), ..Default::default() };

let index = obsidian::vault::create_note(&vault.path, "Index")?;
let draft = obsidian::vault::create_untitled_note(&vault.path)?;
fs::write(index.path(), "See [[Untitled]]")?;

let renamed = obsidian::vault::rename_note(draft.clone(), "Ideas")?;
obsidian::vault::update_wiki_links(&vault, draft.path(), renamed.path())?;

assert_eq!(fs::read_to_string(index.path())?, "See [[Ideas]]");
Ok::<(), Error>(())
```

### Vault filter

A `VaultFilter` ignores hidden entries and the "Excluded files" of the vault.
`Vault::filter` reads the excluded files from `.obsidian/app.json`.

```rust
use std::path::Path;
use basalt_core::obsidian::VaultFilter;

let filter = VaultFilter::from_user_ignore_filters(["Archive/"]);

assert!(filter.is_ignored(Path::new(".git"), true));
assert!(filter.is_ignored(Path::new("Archive"), true));
assert!(!filter.is_ignored(Path::new("Notes/note.md"), false));
```

### Wiki links

A `LinkRename` rewrites the wiki links of one note name to a new name. A
`LinkIndex` finds the notes that link to a name.

```rust
use std::path::Path;
use basalt_core::obsidian::{Error, LinkRename};

let rename = LinkRename::new(Path::new("Old.md"), Path::new("New.md"))?.unwrap();

assert_eq!(rename.apply("[[Old]] and [[Old|alias]]"), "[[New]] and [[New|alias]]");
Ok::<(), Error>(())
```

### Workspace

`Vault::workspace` reads the open tabs from `.obsidian/workspace.json`.
`Vault::save_workspace` writes them back and keeps the fields that Basalt does
not use.

```rust
use std::{fs, path::Path};
use basalt_core::obsidian::{Error, Vault};

let dir = tempfile::tempdir()?;
let vault = Vault { path: dir.path().to_path_buf(), ..Default::default() };
fs::create_dir(vault.path.join(".obsidian"))?;

vault.save_workspace(&[Path::new("Ideas.md")], Some(Path::new("Ideas.md")))?;

let workspace = vault.workspace().unwrap();
assert_eq!(workspace.open_files(), vec![Path::new("Ideas.md")]);
assert_eq!(workspace.active_file(), Some(Path::new("Ideas.md")));
Ok::<(), Error>(())
```

## Markdown

The `markdown` module parses Markdown with
[`pulldown_cmark`](https://docs.rs/pulldown-cmark) and gives a list of `Node`
values. Each `Node` holds a `MarkdownNode` and the range of the source text
that it covers.

The Basalt app does not use this module: the note editor of the app has its own
parser. The `basalt-widgets` crate uses this module.

```rust
use basalt_core::markdown::{from_str, HeadingLevel, MarkdownNode, Node, Text};

let nodes = from_str("# My Heading\n\nSome text.");

assert_eq!(nodes, vec![
    Node::new(
        MarkdownNode::Heading { level: HeadingLevel::H1, text: Text::from("My Heading") },
        0..13,
    ),
    Node::new(MarkdownNode::Paragraph { text: Text::from("Some text.") }, 14..24),
]);
```

## License

Licensed under the [Apache License, Version 2.0](https://github.com/erikjuhani/basalt/blob/main/LICENSE-APACHE).
Copyright (c) Erik Kinnunen.
