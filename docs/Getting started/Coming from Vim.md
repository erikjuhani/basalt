[[Basalt]] uses Vim-style keys by default: `j` and `k` move up and down in each pane. You can change every key binding. See [[Key mappings]].

## Turning on vim mode

Vim mode gives the [[Editor (experimental)|experimental editor]] modal editing. Turn on both settings in `[note_editor]`:

```toml
[note_editor]
experimental = true
vim_mode = true
```

Vim mode gives you:

- Normal, insert and visual mode. The status bar shows the current mode.
- Motions such as `w`, `b`, `}` and `gg`.
- Operators such as `d`, `c` and `y`, with registers.
- Undo and redo.

See [[Editor (experimental)|vim mode]] for the details.

## Key sequences and the leader key

Bindings can be key sequences, such as `gg` or `gd`. The leader key is `Space` by default, so `<leader>s` opens search. See [[Key mappings|leader key]].

## Using Vim as the editor

To edit notes in Vim instead, bind a key to an external command:

```toml
[global]
key_bindings = [
  { key = "<leader>e", command = "exec:vi %note_path" },
]
```

See [[Custom commands]].
