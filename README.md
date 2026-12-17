# Rim

Rim 是一个用 Rust 重写的跨平台模态文本编辑器，目标是成为 Vim 的轻量兼容替代品：二进制小、终端兼容性好、支持嵌入式 Lua 插件。

[English](README.en.md) | 中文

## 特性

- **模态编辑** — Normal、Insert、Command、Search、Visual、Visual Line、Visual Block 模式
- **Vim 风格移动** — `h/j/k/l`、`w/b/e`、`W/B/E`、`ge/gE`、`f/F/t/T`、`;`、`,`、`0`、`$`、`gg`、`G`、`%`（括号匹配）
- **操作符与计数** — `d`、`y`、`c`、`>`、`<`、`g~`、`gu`、`gU`，支持计数、移动和文本对象
- **文本对象** — `iw`/`aw`、`iW`/`aW`、引号（`"`、`'`、`` ` ``）、括号（`()`、`[]`、`{}`、`<>`）、段落（`ip`/`ap`）
- **可视模式** — 字符、行、块选择，支持删除、复制、修改、粘贴、块插入、缩进（`>`/`<`）和大小写转换（`~`/`U`/`u`）
- **寄存器** — 无名寄存器和命名寄存器（`"a`–`"z`），大写寄存器名追加内容
- **宏** — 用 `q{reg}` 录制，`@{reg}` / `@@` 回放
- **点重复** — `.` 重复上一次修改，包括可视模式下的修改
- **撤销/重做** — 基于快照的历史记录，支持光标恢复
- **搜索** — 正则搜索（`/`、`?`）、`n`/`N`、匹配高亮、`:noh`
- **编辑命令** — `x`、`X`、`r`、`~`、`D`、`C`、`Y`、`S`、`s`、`J`、`gJ`、`p`/`P`
- **嵌入式 Lua 插件** — 通过 `vim` API 定义自定义命令和事件钩子
- **UTF-8 与显示宽度感知** — 使用 `ropey` 存储缓冲区，使用 `unicode-width` 渲染

## 构建

需要较新的 Rust 工具链（edition 2024）。

```sh
cargo build --release
```

生成的二进制位于 `target/release/rim`。

## 使用

```sh
rim [file]
```

按键绑定遵循 Vim。常用命令：

| 按键 | 作用 |
| --- | --- |
| `i`、`a`、`I`、`A`、`o`、`O` | 进入 Insert 模式 |
| `v`、`V`、`<C-v>` | 进入 Visual、Visual Line、Visual Block 模式 |
| `d`、`y`、`c` | 删除、复制、修改操作符 |
| `D`、`C`、`Y`、`S`、`s`、`X` | 删除/修改到行尾、复制到行尾、整行替换、替换字符、删除前一个字符 |
| `g~`、`gu`、`gU` | 切换、转小写、转大写操作符 |
| `>`、`<` | 增加、减少缩进（支持计数与可视模式） |
| `f`/`F`/`t`/`T` | 在当前行查找字符 |
| `%` | 跳转到匹配的括号 |
| `"` | 选择寄存器 |
| `q` / `@` | 录制 / 回放宏 |
| `.` | 重复上一次修改 |
| `u`、`<C-r>` | 撤销、重做 |
| `<C-s>` | 保存 |
| `:` | 命令行（`:q`、`:q!`、`:w`、`:wq`、`:noh`、`:set hlsearch`） |

## 插件

Lua 插件会自动从 `$XDG_CONFIG_HOME/rim/plugins`（默认 `~/.config/rim/plugins`）加载。

插件示例：

```lua
vim.command("hello", function(args)
    vim.set_status("hello " .. args)
end)

vim.on("save", function()
    vim.set_status("saved!")
end)
```

`vim` 表提供的 API：

- 缓冲区：`get_line(row)`、`get_lines()`、`line_count()`、`set_line(row, text)`、`append_line(text)`、`delete_line(row)`、`insert_text(row, col, text)`
- 光标与模式：`get_cursor()`、`set_cursor(row, col)`、`mode()`、`set_mode(name)`
- 状态与命令：`set_status(msg)`、`exec(cmd)`、`command(name, fn)`
- 事件：`on(event, fn)` — `open`、`key`、`mode_change`、`save`

## 测试

黄金测试套件会在多个编辑场景中对比 Rim 与 Neovim 的行为：

```sh
python3 tests/golden.py
```

需要安装 `nvim`。Rust 单元测试：

```sh
cargo test
```

## 项目结构

- `src/main.rs` — 程序入口与参数处理
- `src/editor.rs` — 模态编辑状态机、操作符、移动、寄存器、宏
- `src/buffer.rs` — 基于 rope 的文本缓冲区
- `src/history.rs` — 撤销/重做快照
- `src/input.rs` — 终端按键规范化
- `src/ui.rs` — 终端渲染与状态栏
- `src/plugin.rs` — 嵌入式 Lua 插件宿主
- `tests/golden.py` — 与 Neovim 的差分测试工具

## 状态

Rim 正在积极开发中。核心编辑模型已经就绪；标记（marks）、持久化撤销树、宏持久化、跨行正则搜索以及更多 Vim 命令仍在陆续添加。
