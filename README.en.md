# Rim

Rim is a cross-platform modal text editor that reimplements Vim in Rust. It aims to be a lightweight Vim-compatible alternative with a small binary, broad terminal support, and an embedded Lua plugin system.

English | [中文](README.md)

## Features

- **Modal editing** — Normal, Insert, Command, Search, Visual, Visual Line, and Visual Block modes
- **Vim-style motions** — `h/j/k/l`, `w/b/e`, `W/B/E`, `ge/gE`, `f/F/t/T`, `;`, `,`, `0`, `$`, `gg`, `G`, `%` (bracket matching)
- **Operators and counts** — `d`, `y`, `c`, `>`, `<`, `g~`, `gu`, `gU`, with counts, motions, and text objects
- **Text objects** — `iw`/`aw`, `iW`/`aW` (with counts such as `2iw`, `2aw`), quotes (`"`, `'`, `` ` ``), brackets (`()`, `[]`, `{}`, `<>`), paragraphs (`ip`/`ap`)
- **Visual mode** — characterwise, linewise, and blockwise selection with counted motions, text objects (including line/block modes and extending an existing selection), delete, yank, change, put, block insert, indent (`>`/`<`), case conversion (`~`/`U`/`u`, `g~`/`gu`/`gU`), and `D`/`X`/`C`/`S`/`R`/`Y` aliases
- **Registers** — unnamed and named registers (`"a`–`"z`), with uppercase append
- **Marks** — `m{a-z}` / `m{A-Z}` set marks, `'{mark}` jumps to the first non-blank of the mark line, backtick + `{mark}` jumps to the exact position, and `''` returns to the previous jump position; also supports `'[` / `']` (last change) and `'<` / `'>` (last visual selection), with operators and Visual modes
- **Jumplist** — `<C-o>` jumps to older positions, `<C-i>` / `<Tab>` jumps to newer positions, with counts (e.g. `2<C-o>`)
- **Macros** — record and replay with `q{reg}`, `@{reg}`, `@@`
- **Dot-repeat** — repeat the last change with `.`, including visual-mode changes
- **Undo/redo** — snapshot-based history with cursor restoration
- **Search** — regex search (`/`, `?`) with Vim magic pattern syntax (`\|`, `\(`, `\+`, `\?`, `\{n,m}`, `\v`/`\V`, `\c`/`\C`, etc.), multi-line matches via `\n`, `n`/`N` with counts, match highlighting, `:noh`
- **Editing commands** — `x`, `X`, `r`, `~`, `D`, `C`, `Y`, `S`, `s`, `J`, `gJ`, `p`/`P`
- **Embedded Lua plugins** — define custom commands and hook editor events via a `vim` Lua API
- **UTF-8 and display-width aware** — uses `ropey` for the buffer and `unicode-width` for rendering

## One-line install

On Linux / macOS, this command downloads the source, builds it, and installs `rim` into `~/.local/bin` (if Rust is missing, the script installs it via rustup):

```sh
curl -fsSL https://raw.githubusercontent.com/EzraX21/Rim/main/install.sh | sh
```

The script:

1. clones or updates the source in `~/.local/share/rim`
2. builds with `cargo build --release`
3. installs the binary to `~/.local/bin/rim`
4. adds `~/.local/bin` to `PATH` in `~/.bashrc`, `~/.zshrc`, or `~/.profile` when needed

Restart your shell or run `export PATH="$HOME/.local/bin:$PATH"`, then run `rim`.

Custom paths can be set with environment variables:

```sh
RIM_SRC_DIR=~/src/rim RIM_BIN_DIR=~/bin sh -c "$(curl -fsSL https://raw.githubusercontent.com/EzraX21/Rim/main/install.sh)"
```

On Windows, clone and build manually in PowerShell:

```powershell
git clone https://github.com/EzraX21/Rim.git "$env:LOCALAPPDATA\Rim"
cargo build --release --manifest-path "$env:LOCALAPPDATA\Rim\Cargo.toml"
```

Then add `target\release\rim.exe` to your `PATH`.

## Build

Requires a recent Rust toolchain (edition 2024).

```sh
cargo build --release
```

The binary is produced at `target/release/rim`.

## Usage

```sh
rim [file]
```

Key bindings follow Vim. Some notable commands:

| Key | Action |
| --- | --- |
| `i`, `a`, `I`, `A`, `o`, `O` | Enter Insert mode |
| `v`, `V`, `<C-v>` | Visual, Visual Line, Visual Block mode |
| `d`, `y`, `c` | Delete, yank, change operators |
| `D`, `C`, `Y`, `S`, `s`, `X` | Delete/change/yank to end of line, substitute line, substitute char, delete before cursor |
| `g~`, `gu`, `gU` | Toggle, lower, upper case operators |
| `>`, `<` | Indent, dedent (with counts and in visual mode) |
| `f`/`F`/`t`/`T` | Find character in line |
| `%` | Jump to matching bracket |
| `"` | Select register |
| `q` / `@` | Record / replay macro |
| `.` | Repeat last change |
| `<C-o>`, `<C-i>`, `<Tab>` | Jump to older / newer positions in the jump list |
| `u`, `<C-r>` | Undo, redo |
| `<C-s>` | Save |
| `:` | Command line (`:q`, `:q!`, `:w`, `:wq`, `:noh`, `:set hlsearch`) |

## Plugins

Lua plugins are loaded automatically from `$XDG_CONFIG_HOME/rim/plugins` (default `~/.config/rim/plugins`).

Example plugin:

```lua
vim.command("hello", function(args)
    vim.set_status("hello " .. args)
end)

vim.on("save", function()
    vim.set_status("saved!")
end)
```

Available API on the `vim` table:

- Buffer: `get_line(row)`, `get_lines()`, `line_count()`, `set_line(row, text)`, `append_line(text)`, `delete_line(row)`, `insert_text(row, col, text)`
- Cursor and mode: `get_cursor()`, `set_cursor(row, col)`, `mode()`, `set_mode(name)`
- Status and commands: `set_status(msg)`, `exec(cmd)`, `command(name, fn)`
- Events: `on(event, fn)` — `open`, `key`, `mode_change`, `save`

## Testing

The golden test suite compares Rim against Neovim on a set of editing scenarios:

```sh
python3 tests/golden.py
```

It requires `nvim` to be installed. Rust unit tests:

```sh
cargo test
```

## Project layout

- `src/main.rs` — entry point and argument handling
- `src/editor.rs` — modal editing state machine, operators, motions, registers, macros
- `src/buffer.rs` — rope-backed text buffer
- `src/history.rs` — undo/redo snapshots
- `src/input.rs` — terminal key normalization
- `src/ui.rs` — terminal rendering and status line
- `src/plugin.rs` — embedded Lua plugin host
- `tests/golden.py` — differential test harness against Neovim

## Status

Rim is under active development. The core editing model is in place; features such as a persistent undo tree, macro persistence, and additional Vim commands are still being added.
