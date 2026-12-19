use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ropey::{Rope, RopeSlice};

const MAX_LINE: usize = usize::MAX / 2;

#[derive(Clone, Copy)]
pub struct LineAdjust {
    pub line1: usize,
    pub line2: usize,
    pub amount: Option<isize>,
    pub amount_after: isize,
}

impl LineAdjust {
    pub fn adjust(&self, row: usize) -> usize {
        let lnum = row + 1;
        let new_lnum = if lnum >= self.line1 && lnum <= self.line2 {
            match self.amount {
                Some(amount) => (lnum as isize + amount).max(1) as usize,
                None => self.line1,
            }
        } else if self.amount_after != 0 && lnum > self.line2 {
            (lnum as isize + self.amount_after).max(1) as usize
        } else {
            lnum
        };
        new_lnum.saturating_sub(1)
    }
}

fn insert_adjust(line1: usize, count: usize) -> LineAdjust {
    LineAdjust {
        line1,
        line2: MAX_LINE,
        amount: Some(count as isize),
        amount_after: 0,
    }
}

fn delete_adjust(line1: usize, count: usize) -> LineAdjust {
    LineAdjust {
        line1,
        line2: line1 + count - 1,
        amount: None,
        amount_after: -(count as isize),
    }
}

fn line_bounds(rope: &Rope, row: usize) -> Option<(usize, usize)> {
    if row >= rope.len_lines() {
        return None;
    }
    let start = rope.line_to_char(row);
    let mut end = start + rope.line(row).len_chars();
    if end > start && rope.char(end - 1) == '\n' {
        end -= 1;
        if end > start && rope.char(end - 1) == '\r' {
            end -= 1;
        }
    }
    Some((start, end))
}

pub struct Buffer {
    rope: Rope,
    path: Option<PathBuf>,
    dirty: bool,
    adjustments: Vec<LineAdjust>,
}

impl Buffer {
    pub fn open(path: Option<PathBuf>) -> io::Result<Self> {
        let (rope, path) = match path {
            Some(p) if p.exists() => {
                let text = fs::read_to_string(&p)?;
                (Rope::from_str(&text), Some(p))
            }
            Some(p) => (Rope::from_str("\n"), Some(p)),
            None => (Rope::from_str("\n"), None),
        };

        Ok(Self {
            rope,
            path,
            dirty: false,
            adjustments: Vec::new(),
        })
    }

    pub fn line_count(&self) -> usize {
        let lines = self.rope.len_lines();
        if lines > 0 && self.rope.len_chars() > 0 && self.rope.char(self.rope.len_chars() - 1) == '\n' {
            lines - 1
        } else {
            lines
        }
    }

    pub fn line(&self, row: usize) -> RopeSlice<'_> {
        match line_bounds(&self.rope, row) {
            Some((start, end)) => self.rope.slice(start..end),
            None => self.rope.slice(0..0),
        }
    }

    pub fn line_string(&self, row: usize) -> String {
        self.line(row).to_string()
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn clone_rope(&self) -> Rope {
        self.rope.clone()
    }

    pub fn restore_rope(&mut self, rope: Rope, dirty: bool) {
        self.rope = rope;
        self.dirty = dirty;
        self.adjustments.clear();
    }

    pub fn take_adjustments(&mut self) -> Vec<LineAdjust> {
        std::mem::take(&mut self.adjustments)
    }

    fn char_at(&self, row: usize, char_col: usize) -> Option<usize> {
        let (start, end) = line_bounds(&self.rope, row)?;
        let len = end - start;
        Some(start + char_col.min(len))
    }

    pub fn insert_char(&mut self, row: usize, char_col: usize, ch: char) {
        let Some(at) = self.char_at(row, char_col) else {
            return;
        };
        if ch == '\n' {
            self.adjustments.push(insert_adjust(row + 2, 1));
        }
        self.rope.insert_char(at, ch);
        self.dirty = true;
    }

    pub fn delete_char_before(&mut self, row: usize, char_col: usize) -> Option<(usize, usize)> {
        let (start, end) = line_bounds(&self.rope, row)?;
        if char_col > 0 {
            let at = start + (char_col - 1).min(end - start);
            if at < end {
                self.rope.remove(at..at + 1);
                self.dirty = true;
                return Some((row, char_col - 1));
            }
        }
        if row > 0 {
            let (prev_start, prev_end) = line_bounds(&self.rope, row - 1)?;
            let prev_len = prev_end - prev_start;
            self.rope.remove(prev_end..prev_end + 1);
            self.adjustments.push(delete_adjust(row + 1, 1));
            self.dirty = true;
            return Some((row - 1, prev_len));
        }
        None
    }

    pub fn delete_char_at(&mut self, row: usize, char_col: usize) {
        let Some((start, end)) = line_bounds(&self.rope, row) else {
            return;
        };
        if char_col < end - start {
            let at = start + char_col;
            self.rope.remove(at..at + 1);
            self.dirty = true;
        } else if row + 1 < self.line_count() {
            self.rope.remove(end..end + 1);
            self.adjustments.push(delete_adjust(row + 2, 1));
            self.dirty = true;
        }
    }

    pub fn split_line(&mut self, row: usize, char_col: usize) {
        let Some((start, end)) = line_bounds(&self.rope, row) else {
            return;
        };
        let at = start + char_col.min(end - start);
        self.rope.insert_char(at, '\n');
        self.adjustments.push(insert_adjust(row + 2, 1));
        self.dirty = true;
    }

    pub fn insert_str(&mut self, row: usize, char_col: usize, text: &str) {
        let Some(at) = self.char_at(row, char_col) else {
            return;
        };
        let newlines = text.matches('\n').count();
        if newlines > 0 {
            self.adjustments.push(insert_adjust(row + 2, newlines));
        }
        self.rope.insert(at, text);
        self.dirty = true;
    }

    pub fn insert_lines(&mut self, row: usize, new_lines: &[String]) {
        let row = row.min(self.line_count());
        let at = match row {
            0 => 0,
            _ => match line_bounds(&self.rope, row) {
                Some((start, _)) => start,
                None => self.rope.len_chars(),
            },
        };
        let mut block = new_lines.join("\n");
        block.push('\n');
        if !new_lines.is_empty() {
            self.adjustments.push(insert_adjust(row + 1, new_lines.len()));
        }
        if row == self.line_count() && at > 0 && self.rope.char(at - 1) != '\n' {
            self.rope.insert_char(at, '\n');
            self.rope.insert(at + 1, &block);
        } else {
            self.rope.insert(at, &block);
        }
        self.dirty = true;
    }

    pub fn set_line(&mut self, row: usize, text: String) {
        let row = row.min(self.line_count());
        if row == self.line_count() {
            self.append_line(text);
            return;
        }
        let Some((start, end)) = line_bounds(&self.rope, row) else {
            return;
        };
        let newlines = text.matches('\n').count();
        if newlines > 0 {
            self.adjustments.push(insert_adjust(row + 2, newlines));
        }
        self.rope.remove(start..end);
        self.rope.insert(start, &text);
        self.dirty = true;
    }

    pub fn set_line_range(&mut self, row: usize, col_start: usize, col_end: usize, text: &str) {
        let Some((start, end)) = line_bounds(&self.rope, row) else {
            return;
        };
        let len = end - start;
        let lo = start + col_start.min(len);
        let hi = start + col_end.min(len).max(col_start.min(len));
        if lo > hi {
            return;
        }
        let newlines = text.matches('\n').count();
        if newlines > 0 {
            self.adjustments.push(insert_adjust(row + 2, newlines));
        }
        self.rope.remove(lo..hi);
        self.rope.insert(lo, text);
        self.dirty = true;
    }

    pub fn append_line(&mut self, text: String) {
        if self.rope.len_chars() > 0 && self.rope.char(self.rope.len_chars() - 1) != '\n' {
            self.rope.insert_char(self.rope.len_chars(), '\n');
        }
        self.rope.insert(self.rope.len_chars(), &text);
        self.rope.insert_char(self.rope.len_chars(), '\n');
        self.dirty = true;
    }

    pub fn delete_line(&mut self, row: usize) {
        if self.line_count() <= 1 {
            if let Some((start, end)) = line_bounds(&self.rope, 0) {
                self.rope.remove(start..end);
            }
            self.dirty = true;
            return;
        }
        let Some((start, end)) = line_bounds(&self.rope, row) else {
            return;
        };
        self.adjustments.push(delete_adjust(row + 1, 1));
        let remove_end = if end < self.rope.len_chars() && self.rope.char(end) == '\n' {
            end + 1
        } else if end < self.rope.len_chars() && self.rope.char(end) == '\r' {
            (end + 2).min(self.rope.len_chars())
        } else {
            end
        };
        self.rope.remove(start..remove_end);
        self.dirty = true;
    }

    pub fn set_path(&mut self, path: PathBuf) {
        self.path = Some(path);
    }

    pub fn save(&mut self) -> io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no file name"));
        };
        let mut text = self.rope.to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        fs::write(path, text)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf_with(text: &str) -> Buffer {
        let mut b = Buffer::open(None).unwrap();
        let mut joined = text.to_string();
        joined.push('\n');
        b.rope = Rope::from_str(&joined);
        b
    }

    #[test]
    fn insert_and_split() {
        let mut b = buf_with("hello");
        b.insert_char(0, 5, '!');
        assert_eq!(b.line_string(0), "hello!");
        b.split_line(0, 3);
        assert_eq!(b.line_string(0), "hel");
        assert_eq!(b.line_string(1), "lo!");
    }

    #[test]
    fn multibyte_columns() {
        let mut b = buf_with("你好世界");
        b.insert_char(0, 2, '!');
        assert_eq!(b.line_string(0), "你好!世界");
        b.delete_char_at(0, 2);
        assert_eq!(b.line_string(0), "你好世界");
        b.delete_char_before(0, 2);
        assert_eq!(b.line_string(0), "你世界");
    }

    #[test]
    fn join_lines_on_backspace_at_start() {
        let mut b = buf_with("ab\ncd");
        assert_eq!(b.delete_char_before(1, 0), Some((0, 2)));
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line_string(0), "abcd");
    }

    #[test]
    fn delete_at_end_joins_next() {
        let mut b = buf_with("ab\ncd");
        b.delete_char_at(0, 2);
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line_string(0), "abcd");
    }

    #[test]
    fn dirty_tracks_edits() {
        let mut b = buf_with("x");
        assert!(!b.is_dirty());
        b.insert_char(0, 0, 'a');
        assert!(b.is_dirty());
    }

    #[test]
    fn delete_line_keeps_buffer_nonempty() {
        let mut b = buf_with("one\ntwo");
        b.delete_line(0);
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line_string(0), "two");
        b.delete_line(0);
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line_string(0), "");
    }
}
