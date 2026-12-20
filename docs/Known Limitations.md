This page documents current limitations and features not yet implemented.

## Markdown rendering

- Horizontal rules are not rendered
- Highlights (`==text==`) and comments (`%%text%%`) are not rendered
- Mermaid diagrams render as code blocks
- Math blocks (`$...$`, `$$...$$`) are not supported
- Footnotes are not supported
- HTML content is not supported
- Callout folding (`> [!note]-`) is not interactive; folds render expanded
- Code block syntax highlighting covers Rust, TOML, JSON, Bash, JavaScript, TypeScript, Python, Go, YAML and C; a fence naming another language renders as plain code

## File operations

- Deleting notes or folders is not supported
- Moving notes or folders is not supported
- Copying notes or folders is not supported

## Editor

The [[Editor|built-in editor]] edits the whole note line by line. With [[Configuration|vim mode]] it supports undo/redo, clipboard, visual (line and block) selection, line and word deletion and jumps to the start and end of the line and document.

- Pasting images from the clipboard is not supported
- Edit view key mappings are hardcoded and cannot be configured

## Configuration

- Multiple config files are not merged (first found is used)
- Shell expansion in commands is not supported
- Piping in commands is not supported

## Obsidian compatibility

[[Basalt]] aims to be compatible with Obsidian vaults but does not support all Obsidian features.

- Obsidian plugins are not supported
- Some Obsidian-specific markdown may not render
- Graph view is not available
- Backlinks panel is not available
- Creating vaults is not available
