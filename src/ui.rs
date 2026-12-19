use std::io;
use std::io::Write;

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthChar;

use crate::editor::{Editor, Mode, Pos};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Highlight {
    Normal,
    Selection,
    Search,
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
    let cursor_col = display_width_before(&editor.buffer.line_string(editor.cursor_row), editor.cursor_col);
    if cursor_col < editor.offset_col {
        editor.offset_col = cursor_col;
    }
    if cursor_col >= editor.offset_col + cols {
        editor.offset_col = cursor_col + 1 - cols;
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

        let block_bounds = editor.visual_block_bounds();
        let line_bounds = editor.visual_line_bounds();
        let char_bounds = editor.visual_bounds();
        let search_highlights = editor.search_highlights();

        for i in 0..v.rows {
            let row = v.top + i;
            if row >= editor.buffer.line_count() {
                break;
            }
            let text = editor.buffer.line_string(row);
            let matches = search_highlights
                .get(row)
                .map(|m| m.as_slice())
                .unwrap_or(&[]);
            let line_highlight = line_bounds.is_some_and(|(from, to)| row >= from && row <= to);
            let block_highlight = block_bounds.filter(|(top, bottom, _, _)| row >= *top && row <= *bottom);
            let char_highlight = char_bounds.filter(|(from, to)| row >= from.row && row <= to.row);
            render_line(
                &mut self.out,
                i as u16,
                &text,
                v.left,
                v.cols,
                line_highlight,
                block_highlight,
                char_highlight,
                &matches,
            )?;
        }

        self.draw_status(editor, size.1.saturating_sub(1), size.0)?;

        let (cx, cy) = if matches!(editor.mode, Mode::Command | Mode::Search | Mode::Prompt) {
            let prefix_len = match editor.mode {
                Mode::Prompt => 10,
                _ => 1,
            };
            let col = prefix_len + editor.command_line.chars().count();
            (col.min(size.0.saturating_sub(1) as usize) as u16, size.1.saturating_sub(1))
        } else {
            let cx = display_width_before(&editor.buffer.line_string(editor.cursor_row), editor.cursor_col);
            (
                cx.saturating_sub(v.left) as u16,
                editor.cursor_row.saturating_sub(v.top) as u16,
            )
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
                SetAttribute(Attribute::Reverse),
                Print(line),
                SetAttribute(Attribute::NoReverse)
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
            SetAttribute(Attribute::Reverse),
            Print(line),
            SetAttribute(Attribute::NoReverse)
        )?;
        Ok(())
    }
}

fn display_width_before(text: &str, char_col: usize) -> usize {
    text.chars()
        .take(char_col)
        .map(|ch| ch.width().unwrap_or(0))
        .sum()
}

fn char_in_char_selection(row: usize, col: usize, from: Pos, to: Pos) -> bool {
    if from.row == to.row {
        return row == from.row && col >= from.col && col <= to.col;
    }
    if row < from.row || row > to.row {
        return false;
    }
    if row == from.row {
        return col >= from.col;
    }
    if row == to.row {
        return col <= to.col;
    }
    true
}

fn highlight_for(
    row: usize,
    col: usize,
    line_highlight: bool,
    block_highlight: Option<(usize, usize, usize, usize)>,
    char_highlight: Option<(Pos, Pos)>,
    matches: &[(usize, usize)],
) -> Highlight {
    if line_highlight {
        return Highlight::Selection;
    }
    if block_highlight.is_some_and(|(_, _, left, right)| col >= left && col <= right) {
        return Highlight::Selection;
    }
    if char_highlight.is_some_and(|(from, to)| char_in_char_selection(row, col, from, to)) {
        return Highlight::Selection;
    }
    if matches.iter().any(|(start, end)| col >= *start && col < *end) {
        return Highlight::Search;
    }
    Highlight::Normal
}

#[allow(clippy::too_many_arguments)]
fn render_line(
    out: &mut io::Stdout,
    screen_row: u16,
    text: &str,
    left: usize,
    width: usize,
    line_highlight: bool,
    block_highlight: Option<(usize, usize, usize, usize)>,
    char_highlight: Option<(Pos, Pos)>,
    matches: &[(usize, usize)],
) -> io::Result<()> {
    let row = screen_row as usize;
    let view_end = left + width;
    let mut cell = 0usize;
    let mut cursor = 0usize;
    let mut current: Option<Highlight> = None;
    let mut buf = String::new();

    queue!(out, MoveTo(0, screen_row))?;

    let flush = |out: &mut io::Stdout, current: &mut Option<Highlight>, buf: &mut String| -> io::Result<()> {
        if let Some(highlight) = current.take() {
            match highlight {
                Highlight::Normal => {}
                Highlight::Selection => queue!(out, SetAttribute(Attribute::Reverse))?,
                Highlight::Search => queue!(out, SetBackgroundColor(Color::DarkYellow))?,
            }
            queue!(out, Print(std::mem::take(buf)))?;
            match highlight {
                Highlight::Normal => {}
                Highlight::Selection => queue!(out, SetAttribute(Attribute::NoReverse))?,
                Highlight::Search => queue!(out, ResetColor)?,
            }
        }
        Ok(())
    };

    for (index, ch) in text.chars().enumerate() {
        let w = ch.width().unwrap_or(0);
        if cell >= view_end {
            break;
        }
        if cell + w <= left {
            cell += w;
            continue;
        }
        let highlight = highlight_for(
            row,
            index,
            line_highlight,
            block_highlight,
            char_highlight,
            matches,
        );
        if current != Some(highlight) {
            flush(out, &mut current, &mut buf)?;
            current = Some(highlight);
        }
        buf.push(ch);
        cursor = cell + w;
        cell += w;
    }
    flush(out, &mut current, &mut buf)?;
    let _ = cursor;
    Ok(())
}
