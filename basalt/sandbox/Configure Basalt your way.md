# Configure Basalt your way

Basalt reads its configuration from a TOML file:

- On macOS and Linux: `$HOME/.basalt.toml` or `$XDG_CONFIG_HOME/basalt/config.toml`
- On Windows: `%USERPROFILE%\.basalt.toml` or `%APPDATA%\basalt\config.toml`

With the configuration you can:

- Change the key bindings of each pane.
- Choose a theme, or make your own.
- Turn on vim mode for the editor.
- Add custom commands that run a program on the current note.

```toml
vim_mode = true

[global]
key_bindings = [
 { key = "ctrl+g", command = "exec:lazygit" },
]
```
