<img src="assets/icon.svg" width="96" alt="DMFL icon">

# DMFL

A language for app interfaces that several PCs show at once. It looks like Svelte. The
logic runs on a server, but hovering, typing and scrolling never wait for it. Made for
[Hotdesk](https://github.com/GAMER-H2/hotdesk).

> [!WARNING]
> **This project is completely AI coded.** Every line, including the tests and this
> README, was written by an AI (Claude). It is a prototype and the language can still
> change. Look through the code before you trust it.

```svelte
<script>
  server let tasks = []
  client let draft = ""
  server fn add(text)
</script>

<window title="Tasks ({tasks.length})">
  {#each tasks as t (t.id)}
    <p>{t.text}</p>
  {/each}
  <input bind:value={draft} label="New task" onsubmit={() => { add(draft); draft = "" }}/>
</window>

<style>
  p { padding: 8px; transition: background 120ms ease-out; }
  p:hover { background: var(--raised); }
</style>
```

- **`server`** state is the same for everyone. When it changes, each PC gets a small patch.
- **`client`** state and code stay on one PC.

The server's half is written in Rust, see [tasks.rs](crates/sdk/examples/tasks.rs).

## Use

With Rust installed:

```
git clone https://github.com/GAMER-H2/dmfl.git
cd dmfl
cargo run -p dmfl-compiler -- check examples/tasks.dmfl
cargo run -p dmfl-runtime --example shot -- examples/tasks.dmfl tasks.png
```

`check` shows errors and warnings, and `shot` draws the app as a picture. The complete
language is in [docs/language.md](docs/language.md).

| Crate | What it does |
| --- | --- |
| `dmfl-compiler` | Turns `.dmfl` files into WebAssembly, and names the line and the fix if it can't |
| `dmfl-sdk` | Runs the server's half and works out patches |
| `dmfl-runtime` | Layout, text, drawing, input and animation |
| `dmfl-ui-host` | Shows one app on [Porthole](https://github.com/GAMER-H2/porthole), in a process of its own |
| `dmfl-scene` | What the server and the PCs share |

## Good to know

- It has part of HTML and CSS. The rest is an error, so nothing is ignored silently.
- Several people can type into the same text.
- An app's code can't reach files or the network of a PC, and its memory and time are limited.
- Drawing uses the processor, not the graphics card.
- Missing: rich text, tables, changes without a restart, and screen readers.

## Licence

Copyright (C) 2026 GAMER-H2. DMFL is free software under the
[GNU General Public License, version 3](LICENSE).
