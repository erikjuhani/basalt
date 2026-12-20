## Installation

[[Basalt]] is available to install via [Homebrew](https://brew.sh), [Cargo](https://doc.rust-lang.org/cargo/getting-started/installation.html), [aqua](https://aquaproj.github.io/docs/install) and as pre-compiled binaries from [GitHub releases](https://github.com/erikjuhani/basalt/releases).

### Homebrew

```
brew install erikjuhani/tap/basalt
```

### Cargo

```
cargo install basalt-tui
```

> [!NOTE]
>
> Building from source needs a C compiler. Basalt's syntax highlighting uses tree-sitter, which compiles a small C grammar per supported language.

### aqua

```
aqua g -i erikjuhani/basalt
```

### Pre-compiled binaries

Download the appropriate archive for your system and architecture from [GitHub releases](https://github.com/erikjuhani/basalt/releases), extract it and move the `basalt` binary to a location in your `PATH`.

## Nightly builds

Nightly builds track the latest `main` commit. They are unstable and meant for testing. The [nightly release](https://github.com/erikjuhani/basalt/releases/tag/nightly) always holds the newest build. A downloaded nightly binary reports a `-nightly` suffix in `basalt --version`. A build from source reports the commit hash instead.

### Homebrew

Build the latest `main` from source:

```
brew install --HEAD erikjuhani/tap/basalt
```

### Cargo

Build the latest `main` from source:

```
cargo install --git https://github.com/erikjuhani/basalt --branch main basalt-tui
```

### Pre-compiled nightly binaries

Download the archive for your system and architecture from the [nightly release](https://github.com/erikjuhani/basalt/releases/tag/nightly), extract it and move the `basalt` binary to a location in your `PATH`.

## Starting Basalt

Once installed, launch `basalt` from your terminal:

```
basalt
```

[[Basalt]] opens in the splash screen, showing a list of your Obsidian vaults discovered automatically from Obsidian's configuration. Use `j`/`k` or arrow keys to navigate and `Enter` to open a vault.

![[vault-selector.avif]]

[[Basalt]] can also open a single markdown file. Pass the file path to skip the vault and open the file directly:

```
basalt path/to/note.md
```

See [[Files and Folders]] for how single-file mode works.

To try [[Basalt]] without a vault, open the temporary sandbox vault:

```
basalt --sandbox
```

## Navigating a vault

Once inside a vault, the interface is divided into three panes:

- **[[Explorer]]** on the left: browse folders and notes
- **[[Note editor]]** in the center: view the selected note with rendered markdown
- **[[Outline]]** on the right: navigate headings in the current note

Use `Tab` and `Shift+Tab` to move focus between panes. The status bar at the bottom shows which pane is active.

## Opening a note

In the [[Explorer]], use `j`/`k` or arrow keys to move through the file list. Press `Enter` to open a note in the [[Note editor]].

Each open note gets its own tab in the bar along the top, keeping its cursor and scroll position. Cycle tabs with `Ctrl+n`/`Ctrl+p` and close the active one with `Ctrl+w`.

## Creating a note

1. In the [[Explorer]], select the folder for the new note.
2. Press `n`. [[Basalt]] creates a note named "Untitled" and selects it.
3. Press `r`, type a name and press `Enter`.
4. Press `Enter` to open the note.

Press `Shift+n` to create a folder. To write in the note, turn on the [[Editor (experimental)|experimental editor]] or bind an external editor. See [[Editing and Formatting|editing notes]].

## Linking notes

A wiki-link connects one note to another. Write the name of the other note in double square brackets:

```markdown
[[Installation]]
```

In the [[Note editor]], put the cursor on a link and press `Enter` to follow it. If the note does not exist, [[Basalt]] creates it. In read view, `]` and `[` move to the next and the previous link.

When you rename a note, [[Basalt]] updates every wiki-link to it in the vault. See [[Editing and Formatting|links]] for all link forms.

## Switching vaults

Press `Space` then `v` to open the vault selector and switch to a different vault.

## Getting help

Press `?` to open the help modal. It shows the available key mappings for the currently active pane.

## Quitting

Press `q` to exit.

For more on the interface, see [[User interface]]. To edit notes rather than just read them, see [[Editor]].
