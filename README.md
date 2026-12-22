# Rim

Rim 是一个用 Rust 重写的跨平台模态文本编辑器，目标是成为 Vim 的轻量兼容替代品：二进制小、终端兼容性好、支持嵌入式 Lua 插件。

[English](README.en.md) | 中文

## 特性

- **模态编辑** — Normal、Insert、Command、Search、Visual、Visual Line、Visual Block 模式
- **Vim 风格移动** — `h/j/k/l`、`w/b/e`、`W/B/E`、`ge/gE`、`f/F/t/T`、`;`、`,`、`0`、`$`、`gg`、`G`、`%`（括号匹配）
- **操作符与计数** — `d`、`y`、`c`、`>`、`<`、`g~`、`gu`、`gU`，支持计数、移动和文本对象
- **文本对象** — `iw`/`aw`、`iW`/`aW`（支持计数，如 `2iw`、`2aw`）、引号（`"`、`'`、`` ` ``）、括号（`()`、`[]`、`{}`、`<>`）、段落（`ip`/`ap`）
- **可视模式** — 字符、行、块选择，支持计数移动、文本对象（含行/块模式与已有选区扩展）、删除、复制、修改、粘贴、块插入、缩进（`>`/`<`）、大小写转换（`~`/`U`/`u`、`g~`/`gu`/`gU`）以及 `D`/`X`/`C`/`S`/`R`/`Y` 别名
- **寄存器** — 无名寄存器和命名寄存器（`"a`–`"z`），大写寄存器名追加内容
- **标记** — `m{a-z}` / `m{A-Z}` 设置标记，`'{mark}` 跳到标记行首个非空字符，反引号 + `{mark}` 跳到精确位置，`''` 返回上次跳转位置；支持 `'[` / `']`（上次修改范围）与 `'<` / `'>`（上次可视选区），可与操作符和可视模式组合使用
- **跳转列表** — `<C-o>` 跳到更早的位置，`<C-i>` / `<Tab>` 跳到更新的位置，支持计数（如 `2<C-o>`）
- **宏** — 用 `q{reg}` 录制，`@{reg}` / `@@` 回放
- **点重复** — `.` 重复上一次修改，包括可视模式下的修改
- **撤销/重做** — 基于快照的历史记录，支持光标恢复
- **搜索** — 正则搜索（`/`、`?`），支持 Vim 魔法语法（`\|`、`\(`、`\+`、`\?`、`\{n,m}`、`\v`/`\V`、`\c`/`\C` 等）、`\n` 跨行匹配、`n`/`N` 及计数、匹配高亮、`:noh`
- **编辑命令** — `x`、`X`、`r`、`~`、`D`、`C`、`Y`、`S`、`s`、`J`、`gJ`、`p`/`P`
- **嵌入式 Lua 插件** — 通过 `vim` API 定义自定义命令和事件钩子
- **UTF-8 与显示宽度感知** — 使用 `ropey` 存储缓冲区，使用 `unicode-width` 渲染

## 一键安装

Linux / macOS 可使用下面的命令自动下载源码、编译并把 `rim` 安装到 `~/.local/bin`（若未安装 Rust，脚本会通过 rustup 自动安装）：

```sh
curl -fsSL https://raw.githubusercontent.com/EzraX21/Rim/main/install.sh | sh
```

脚本会执行以下步骤：

1. 将源码克隆或更新到 `~/.local/share/rim`
2. 使用 `cargo build --release` 编译
3. 将可执行文件复制到 `~/.local/bin/rim`
4. 若 `~/.local/bin` 不在 `PATH` 中，则自动写入 `~/.bashrc`、`~/.zshrc` 或 `~/.profile`

重新打开终端，或执行 `export PATH="$HOME/.local/bin:$PATH"` 后即可运行 `rim`。

也可以通过环境变量自定义路径：

```sh
RIM_SRC_DIR=~/src/rim RIM_BIN_DIR=~/bin sh -c "$(curl -fsSL https://raw.githubusercontent.com/EzraX21/Rim/main/install.sh)"
```

Windows 用户可在 PowerShell 中手动编译：

```powershell
git clone https://github.com/EzraX21/Rim.git "$env:LOCALAPPDATA\Rim"
cargo build --release --manifest-path "$env:LOCALAPPDATA\Rim\Cargo.toml"
```

然后将 `target\release\rim.exe` 加入 `PATH`。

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
| `<C-o>`、`<C-i>`、`<Tab>` | 跳转到跳转列表中的更早 / 更新位置 |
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

Rim 正在积极开发中。核心编辑模型已经就绪；持久化撤销树、宏持久化以及更多 Vim 命令仍在陆续添加。
