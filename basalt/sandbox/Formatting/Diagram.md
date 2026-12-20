# Diagram

Obsidian draws diagrams with [Mermaid](https://mermaid.js.org). Write the diagram in a code block with the language `mermaid`.

## Flowchart

```mermaid
graph TD
    Lava[Lava flows out] --> Cool[Lava cools]
    Cool --> Fast{Fast cooling?}
    Fast -->|Yes| Basalt[Basalt]
    Fast -->|No| Gabbro[Gabbro]
    Basalt --> Columns[Columns form]
```

## Sequence diagram

```mermaid
sequenceDiagram
    participant You
    participant Basalt
    participant Vault
    You->>Basalt: basalt --sandbox
    Basalt->>Vault: Create the sample notes
    You->>Basalt: Quit
    Basalt->>Vault: Delete the vault
```

## Linked diagram

A node can link to a note with the `internal-link` class.

```mermaid
graph LR
    Start[Start here] --> Format[Format your notes]
    class Start,Format internal-link;
```
