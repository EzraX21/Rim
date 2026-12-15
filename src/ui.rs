use std::io;
use std::io::Write;

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthChar;

use crate::editor::{Editor, Mode};

pub struct Terminal {
    out: io::Stdout,
}

pub fn init() -> io::Result<Terminal> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, Hide)?;
    Ok(Terminal { out })
}

pub fn restore(term: &mut Terminal) -> io::Result<()> {
    execute!(term.out, Show, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    Ok(())
}

struct View {
    rows: usize,
    cols: usize,
    top: usize,
    left: usize,
}

fn view(editor: &mut Editor, screen_rows: usize, screen_cols: usize) -> View {
    let rows = screen_rows.max(1);
    let cols = screen_cols.max(1);

    if editor.cursor_row < editor.offset_row {
        editor.offset_row = editor.cursor_row;
    }
    if editor.cursor_row >= editor.offset_row + rows {
        editor.offset_row = editor.cursor_row + 1 - rows;
    }
    if editor.cursor_col < editor.offset_col {
        editor.offset_col = editor.cursor_col;
    }
    if editor.cursor_col >= editor.offset_col + cols {
        editor.offset_col = editor.cursor_col + 1 - cols;
    }

    View {
        rows,
        cols,
        top: editor.offset_row,
        left: editor.offset_col,
    }
}

impl Terminal {
    pub fn draw(&mut self, editor: &mut Editor) -> io::Result<()> {
        let size = crossterm::terminal::size()?;
        let screen_rows = size.1.saturating_sub(1) as usize;
        let screen_cols = size.0 as usize;
        let v = view(editor, screen_rows, screen_cols);

        queue!(self.out, Clear(ClearType::All), MoveTo(0, 0))?;

        for i in 0..v.rows {
            let row = v.top + i;
            if row >= editor.buffer.line_count() {
                break;
            }
            let text = editor.buffer.line(row);
            let visible = slice_cols(text, v.left, v.cols);
            if let Some((top, bottom, left, right)) = editor.visual_block_bounds() {
                if row >= top && row <= bottom {
                    let line_chars = text.chars().count();
                    let lo = left.min(line_chars);
                    let hi = (right + 1).min(line_chars);
                    let prefix: String = text.chars().skip(v.left).take(lo.saturating_sub(v.left)).collect();
                    let selected: String = text.chars().skip(lo.max(v.left)).take(hi.saturating_sub(lo.max(v.left))).collect();
                    let suffix: String = text.chars().skip(hi).take(v.cols.saturating_sub(hi.saturating_sub(v.left))).collect();
                    queue!(self.out, MoveTo(0, i as u16), crossterm::style::Print(prefix))?;
                    queue!(
                        self.out,
                        crossterm::style::SetAttribute(crossterm::style::Attribute::Reverse),
                        crossterm::style::Print(selected),
                        crossterm::style::SetAttribute(crossterm::style::Attribute::NoReverse),
                        crossterm::style::Print(suffix)
                    )?;
                    continue;
                }
            }
            if let Some((from_row, to_row)) = editor.visual_line_bounds() {
                if row >= from_row && row <= to_row {
                    queue!(
                        self.out,
                        MoveTo(0, i as u16),
                        crossterm::style::SetAttribute(crossterm::style::Attribute::Reverse),
                        crossterm::style::Print(visible),
                        crossterm::style::SetAttribute(crossterm::style::Attribute::NoReverse)
                    )?;
                    continue;
                }
            }
            if let Some((sel_from, sel_to)) = editor.visual_bounds() {
                if row >= sel_from.row && row <= sel_to.row {
                    let line_chars = text.chars().count();
                    let lo = if row == sel_from.row {
                        sel_from.col
                    } else {
                        0
                    };
                    let hi = if row == sel_to.row {
                        (sel_to.col + 1).min(line_chars)
                    } else {
                        line_chars
                    };
                    let prefix: String = text.chars().skip(v.left).take(lo.saturating_sub(v.left)).collect();
                    let selected: String = text.chars().skip(lo.max(v.left)).take(hi.saturating_sub(lo.max(v.left))).collect();
                    let suffix: String = text.chars().skip(hi).take(v.cols.saturating_sub(hi.saturating_sub(v.left))).collect();
                    queue!(self.out, MoveTo(0, i as u16), crossterm::style::Print(prefix))?;
                    queue!(
                        self.out,
                        crossterm::style::SetAttribute(crossterm::style::Attribute::Reverse),
                        crossterm::style::Print(selected),
                        crossterm::style::SetAttribute(crossterm::style::Attribute::NoReverse),
                        crossterm::style::Print(suffix)
                    )?;
                    continue;
                }
            }
            let matches = editor.search_matches(row);
            if !matches.is_empty() {
                let chars: Vec<char> = text.chars().collect();
                let view_end = v.left + v.cols;
                let mut col = v.left;
                for (start, end) in matches {
                    if end <= col || start >= view_end {
                        continue;
                    }
                    let lo = start.max(col).min(chars.len());
                    let hi = end.min(view_end).min(chars.len());
                    let plain: String = chars[col.min(chars.len())..lo].iter().collect();
                    let hit: String = chars[lo..hi].iter().collect();
                    queue!(
                        self.out,
                        MoveTo((col - v.left) as u16, i as u16),
                        crossterm::style::Print(plain),
                        crossterm::style::SetBackgroundColor(crossterm::style::Color::DarkYellow),
                        crossterm::style::Print(hit),
                        crossterm::style::ResetColor
                    )?;
                    col = hi;
                }
                if col < view_end.min(chars.len()) {
                    let rest: String = chars[col..view_end.min(chars.len())].iter().collect();
                    queue!(self.out, MoveTo((col - v.left) as u16, i as u16), crossterm::style::Print(rest))?;
                }
                continue;
            }
            queue!(self.out, MoveTo(0, i as u16), crossterm::style::Print(visible))?;
        }

        self.draw_status(editor, size.1.saturating_sub(1), size.0)?;

        let cx = editor.cursor_col.saturating_sub(v.left) as u16;
        let cy = editor.cursor_row.saturating_sub(v.top) as u16;
        let (cx, cy) = if matches!(editor.mode, Mode::Command | Mode::Search | Mode::Prompt) {
            let prefix_len = match editor.mode {
                Mode::Prompt => 10,
                _ => 1,
            };
            let col = prefix_len + editor.command_line.chars().count();
            (col.min(size.0.saturating_sub(1) as usize) as u16, size.1.saturating_sub(1))
        } else {
            (cx, cy)
        };
        queue!(self.out, MoveTo(cx, cy), Show)?;
        self.out.flush()?;
        Ok(())
    }

    fn draw_status(&mut self, editor: &Editor, y: u16, width: u16) -> io::Result<()> {
        if matches!(editor.mode, Mode::Command | Mode::Search | Mode::Prompt) {
            let prefix = match editor.mode {
                Mode::Command => ":",
                Mode::Search => "/",
                Mode::Prompt => "save as: ",
                _ => unreachable!(),
            };
            let line = format!("{prefix}{}", editor.command_line);
            queue!(
                self.out,
                MoveTo(0, y),
                crossterm::style::SetAttribute(crossterm::style::Attribute::Reverse),
                crossterm::style::Print(line),
                crossterm::style::SetAttribute(crossterm::style::Attribute::NoReverse)
            )?;
            return Ok(());
        }

        let mode = match editor.mode {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "VISUAL LINE",
            Mode::VisualBlock => "VISUAL BLOCK",
            Mode::Command | Mode::Search | Mode::Prompt => unreachable!(),
        };
        let name = editor
            .buffer
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "[No Name]".to_string());
        let dirty = if editor.buffer.is_dirty() { " [+]" } else { "" };
        let message = if editor.status.is_empty() {
            String::new()
        } else {
            format!("  {}", editor.status)
        };
        let left = format!(" {mode}  {name}{dirty}{message} ");
        let right = format!(" {}:{} ", editor.cursor_row + 1, editor.cursor_col + 1);

        let gap = (width as usize).saturating_sub(left.chars().count() + right.chars().count());
        let line = format!("{left}{}{right}", " ".repeat(gap));

        queue!(
            self.out,
            MoveTo(0, y),
            crossterm::style::SetAttribute(crossterm::style::Attribute::Reverse),
            crossterm::style::Print(line),
            crossterm::style::SetAttribute(crossterm::style::Attribute::NoReverse)
        )?;
        Ok(())
    }
}

fn slice_cols(text: &str, left: usize, width: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    let mut taken = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if col + w <= left {
            col += w;
            continue;
        }
        if taken + w > width {
            break;
        }
        out.push(ch);
        taken += w;
        col += w;
    }
    out
}
