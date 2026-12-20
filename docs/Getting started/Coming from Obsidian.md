[[Basalt]] opens the same vaults as Obsidian. Your notes, folders and links stay the same, so you can use both apps on one vault.

## What stays the same

- [[Basalt]] reads the list of vaults from Obsidian's configuration file. See [[Files and Folders|vault detection]].
- Notes are the same markdown files. [[Basalt]] reads Obsidian syntax such as wiki-links, callouts and `![[embeds]]`.
- When you rename a note, [[Basalt]] updates the wiki-links to it, as Obsidian does.
- [[Basalt]] reads the open tabs from Obsidian's `workspace.json`, so the notes you had open in Obsidian open again.

## What is different

- [[Basalt]] runs in the terminal, and you control it with the keyboard.
- Obsidian plugins do not run in [[Basalt]].
- [[Basalt]] opens notes in read view. To edit notes, turn on the [[Editor (experimental)|experimental editor]] or bind an external editor. See [[Editing and Formatting|editing notes]].
- Images render only in terminals that can draw them. Other terminals get a coarse image made of half blocks.
- Some Obsidian formatting does not render yet. See [[Known Limitations]].

## Try it without your vault

Start [[Basalt]] with the `--sandbox` flag to open a temporary vault with sample notes. The sandbox works like the Obsidian sandbox. See [[Files and Folders|sandbox vault]].
