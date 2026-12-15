use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};

use crate::editor::{Editor, Mode};

pub struct PluginHost {
    lua: Lua,
    editor: Rc<RefCell<Editor>>,
}

impl PluginHost {
    pub fn new(editor: Rc<RefCell<Editor>>) -> mlua::Result<Self> {
        let lua = Lua::new();
        let host = Self { lua, editor };
        host.install_api()?;
        Ok(host)
    }

    fn install_api(&self) -> mlua::Result<()> {
        let vim = self.lua.create_table()?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "get_line",
            self.lua.create_function(move |_, row: usize| {
                Ok(editor.borrow().buffer.line(row).to_string())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "line_count",
            self.lua.create_function(move |_, ()| {
                Ok(editor.borrow().buffer.line_count())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "get_lines",
            self.lua.create_function(move |lua, ()| {
                let e = editor.borrow();
                let t = lua.create_table()?;
                for i in 0..e.buffer.line_count() {
                    t.set(i + 1, e.buffer.line(i).to_string())?;
                }
                Ok(t)
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "get_cursor",
            self.lua.create_function(move |lua, ()| {
                let e = editor.borrow();
                let t = lua.create_table()?;
                t.set("row", e.cursor_row)?;
                t.set("col", e.cursor_col)?;
                Ok(t)
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "set_cursor",
            self.lua.create_function(move |_, (row, col): (usize, usize)| {
                let mut e = editor.borrow_mut();
                let max_row = e.buffer.line_count().saturating_sub(1);
                e.cursor_row = row.min(max_row);
                e.cursor_col = col;
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "set_status",
            self.lua.create_function(move |_, msg: String| {
                editor.borrow_mut().status = msg;
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "mode",
            self.lua.create_function(move |_, ()| {
                let mode = match editor.borrow().mode {
                    Mode::Normal => "normal",
                    Mode::Insert => "insert",
                    Mode::Command => "command",
                    Mode::Search => "search",
                    Mode::Visual => "visual",
                    Mode::VisualLine => "visual_line",
                    Mode::VisualBlock => "visual_block",
                    Mode::Prompt => "prompt",
                };
                Ok(mode.to_string())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "insert_text",
            self.lua.create_function(move |_, (row, col, text): (usize, usize, String)| {
                editor.borrow_mut().buffer.insert_str(row, col, &text);
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "set_line",
            self.lua.create_function(move |_, (row, text): (usize, String)| {
                editor.borrow_mut().buffer.set_line(row, text);
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "append_line",
            self.lua.create_function(move |_, text: String| {
                editor.borrow_mut().buffer.append_line(text);
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "delete_line",
            self.lua.create_function(move |_, row: usize| {
                editor.borrow_mut().buffer.delete_line(row);
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "set_mode",
            self.lua.create_function(move |_, mode: String| {
                let parsed = match mode.as_str() {
                    "normal" => Mode::Normal,
                    "insert" => Mode::Insert,
                    "visual" => Mode::Visual,
                    "visual_line" => Mode::VisualLine,
                    "visual_block" => Mode::VisualBlock,
                    _ => {
                        return Err(mlua::Error::external(format!("unknown mode: {mode}")));
                    }
                };
                editor.borrow_mut().mode = parsed;
                Ok(())
            })?,
        )?;

        let editor = Rc::clone(&self.editor);
        vim.set(
            "exec",
            self.lua.create_function(move |_, cmd: String| {
                editor.borrow_mut().execute_command(&cmd);
                Ok(())
            })?,
        )?;

        vim.set(
            "command",
            self.lua.create_function(|lua, (name, func): (String, Function)| {
                let registry: Table = match lua.named_registry_value("commands") {
                    Ok(t) => t,
                    Err(_) => {
                        let t = lua.create_table()?;
                        lua.set_named_registry_value("commands", t.clone())?;
                        t
                    }
                };
                registry.set(name, func)?;
                Ok(())
            })?,
        )?;

        vim.set(
            "on",
            self.lua.create_function(|lua, (event, func): (String, Function)| {
                let registry: Table = match lua.named_registry_value("events") {
                    Ok(t) => t,
                    Err(_) => {
                        let t = lua.create_table()?;
                        lua.set_named_registry_value("events", t.clone())?;
                        t
                    }
                };
                let list: Table = match registry.get(event.as_str()) {
                    Ok(t) => t,
                    Err(_) => {
                        let t = lua.create_table()?;
                        registry.set(event.as_str(), t.clone())?;
                        t
                    }
                };
                let len = list.raw_len();
                list.set(len + 1, func)?;
                Ok(())
            })?,
        )?;

        self.lua.globals().set("vim", vim)?;
        Ok(())
    }

    pub fn run_command(&self, name: &str, args: &str) -> mlua::Result<bool> {
        let registry: Table = match self.lua.named_registry_value("commands") {
            Ok(t) => t,
            Err(_) => return Ok(false),
        };
        let func: Value = registry.get(name)?;
        match func {
            Value::Function(f) => {
                f.call::<()>(args.to_string())?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub fn fire_event(&self, event: &str, data: Option<&str>) -> mlua::Result<()> {
        let registry: Table = match self.lua.named_registry_value("events") {
            Ok(t) => t,
            Err(_) => return Ok(()),
        };
        let list: Value = registry.get(event)?;
        let Value::Table(list) = list else {
            return Ok(());
        };
        for func in list.sequence_values::<Function>() {
            let func = func?;
            match data {
                Some(data) => {
                    func.call::<()>(data.to_string())?;
                }
                None => {
                    func.call::<()>(())?;
                }
            }
        }
        Ok(())
    }

    pub fn load_plugin(&self, path: &Path) -> mlua::Result<()> {
        let source = std::fs::read_to_string(path).map_err(mlua::Error::external)?;
        self.lua
            .load(&source)
            .set_name(path.to_string_lossy())
            .exec()
    }

    pub fn load_default(&self) {
        let Some(dir) = config_dir() else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "lua")
                && let Err(e) = self.load_plugin(&path)
            {
                self.editor.borrow_mut().status = format!("plugin error: {e}");
            }
        }
    }
}

pub fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("vim-rust").join("plugins"))
}
