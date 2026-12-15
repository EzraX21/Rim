use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn byte_index(line: &str, char_col: usize) -> usize {
    line.char_indices()
        .nth(char_col)
        .map(|(i, _)| i)
        .unwrap_or(line.len())
}

pub struct Buffer {
    lines: Vec<String>,
    path: Option<PathBuf>,
    dirty: bool,
}

impl Buffer {
    pub fn open(path: Option<PathBuf>) -> io::Result<Self> {
        let (lines, path) = match path {
            Some(p) if p.exists() => {
                let text = fs::read_to_string(&p)?;
                let mut lines: Vec<String> = text.lines().map(String::from).collect();
                if lines.is_empty() {
                    lines.push(String::new());
                }
                (lines, Some(p))
            }
            Some(p) => (vec![String::new()], Some(p)),
            None => (vec![String::new()], None),
        };

        Ok(Self {
            lines,
            path,
            dirty: false,
        })
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, row: usize) -> &str {
        self.lines.get(row).map(String::as_str).unwrap_or("")
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn clone_lines(&self) -> Vec<String> {
        self.lines.clone()
    }

    pub fn restore(&mut self, lines: Vec<String>, dirty: bool) {
        self.lines = lines;
        self.dirty = dirty;
    }

    pub fn insert_char(&mut self, row: usize, char_col: usize, ch: char) {
        let Some(line) = self.lines.get_mut(row) else {
            return;
        };
        let at = byte_index(line, char_col);
        line.insert(at, ch);
        self.dirty = true;
    }

    pub fn delete_char_before(&mut self, row: usize, char_col: usize) -> Option<(usize, usize)> {
        let Some(line) = self.lines.get_mut(row) else {
            return None;
        };
        if char_col > 0 {
            let at = byte_index(line, char_col - 1);
            line.remove(at);
            self.dirty = true;
            Some((row, char_col - 1))
        } else if row > 0 {
            let removed = self.lines.remove(row);
            let prev = row - 1;
            let prev_len = self.lines[prev].chars().count();
            self.lines[prev].push_str(&removed);
            self.dirty = true;
            Some((prev, prev_len))
        } else {
            None
        }
    }

    pub fn delete_char_at(&mut self, row: usize, char_col: usize) {
        let Some(line) = self.lines.get_mut(row) else {
            return;
        };
        let char_len = line.chars().count();
        if char_col < char_len {
            let at = byte_index(line, char_col);
            line.remove(at);
            self.dirty = true;
        } else if row + 1 < self.lines.len() {
            let next = self.lines.remove(row + 1);
            self.lines[row].push_str(&next);
            self.dirty = true;
        }
    }

    pub fn split_line(&mut self, row: usize, char_col: usize) {
        let Some(line) = self.lines.get_mut(row) else {
            return;
        };
        let at = byte_index(line, char_col);
        let tail = line.split_off(at);
        self.lines.insert(row + 1, tail);
        self.dirty = true;
    }

    pub fn insert_str(&mut self, row: usize, char_col: usize, text: &str) {
        let Some(line) = self.lines.get_mut(row) else {
            return;
        };
        let at = byte_index(line, char_col);
        line.insert_str(at, text);
        self.dirty = true;
    }

    pub fn insert_lines(&mut self, row: usize, new_lines: &[String]) {
        let row = row.min(self.lines.len());
        for (i, line) in new_lines.iter().enumerate() {
            self.lines.insert(row + i, line.clone());
        }
        self.dirty = true;
    }

    pub fn set_line(&mut self, row: usize, text: String) {
        let row = row.min(self.lines.len());
        if row == self.lines.len() {
            self.lines.push(text);
        } else {
            self.lines[row] = text;
        }
        self.dirty = true;
    }

    pub fn append_line(&mut self, text: String) {
        self.lines.push(text);
        self.dirty = true;
    }

    pub fn delete_line(&mut self, row: usize) {
        if self.lines.len() <= 1 {
            if let Some(line) = self.lines.first_mut() {
                line.clear();
            }
        } else if row < self.lines.len() {
            self.lines.remove(row);
        }
        self.dirty = true;
    }

    pub fn set_path(&mut self, path: PathBuf) {
        self.path = Some(path);
    }

    pub fn save(&mut self) -> io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no file name"));
        };
        let mut text = self.lines.join("\n");
        text.push('\n');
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
        b.lines = text.lines().map(String::from).collect();
        if b.lines.is_empty() {
            b.lines.push(String::new());
        }
        b
    }

    #[test]
    fn insert_and_split() {
        let mut b = buf_with("hello");
        b.insert_char(0, 5, '!');
        assert_eq!(b.line(0), "hello!");
        b.split_line(0, 3);
        assert_eq!(b.line(0), "hel");
        assert_eq!(b.line(1), "lo!");
    }

    #[test]
    fn multibyte_columns() {
        let mut b = buf_with("你好世界");
        b.insert_char(0, 2, '!');
        assert_eq!(b.line(0), "你好!世界");
        b.delete_char_at(0, 2);
        assert_eq!(b.line(0), "你好世界");
        b.delete_char_before(0, 2);
        assert_eq!(b.line(0), "你世界");
    }

    #[test]
    fn join_lines_on_backspace_at_start() {
        let mut b = buf_with("ab\ncd");
        assert_eq!(b.delete_char_before(1, 0), Some((0, 2)));
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line(0), "abcd");
    }

    #[test]
    fn delete_at_end_joins_next() {
        let mut b = buf_with("ab\ncd");
        b.delete_char_at(0, 2);
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line(0), "abcd");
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
        assert_eq!(b.line(0), "two");
        b.delete_line(0);
        assert_eq!(b.line_count(), 1);
        assert_eq!(b.line(0), "");
    }
}
