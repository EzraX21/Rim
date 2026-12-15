use ropey::Rope;

use crate::buffer::Buffer;

pub struct Edit {
    rope: Rope,
    row: usize,
    col: usize,
    dirty: bool,
}

pub struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    group: Option<Edit>,
}

impl History {
    pub fn new() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            group: None,
        }
    }

    pub fn snapshot(&mut self, buffer: &Buffer, row: usize, col: usize) {
        if self.group.is_none() {
            self.group = Some(Edit {
                rope: buffer.clone_rope(),
                row,
                col,
                dirty: buffer.is_dirty(),
            });
        }
        self.redo.clear();
    }

    pub fn seal(&mut self) {
        if let Some(edit) = self.group.take() {
            self.undo.push(edit);
        }
    }

    pub fn undo(&mut self, buffer: &mut Buffer, row: &mut usize, col: &mut usize) -> bool {
        self.seal();
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        let current = Edit {
            rope: buffer.clone_rope(),
            row: *row,
            col: *col,
            dirty: buffer.is_dirty(),
        };
        self.redo.push(current);
        buffer.restore_rope(edit.rope, edit.dirty);
        *row = edit.row;
        *col = edit.col;
        true
    }

    pub fn redo(&mut self, buffer: &mut Buffer, row: &mut usize, col: &mut usize) -> bool {
        self.seal();
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        let current = Edit {
            rope: buffer.clone_rope(),
            row: *row,
            col: *col,
            dirty: buffer.is_dirty(),
        };
        self.undo.push(current);
        buffer.restore_rope(edit.rope, edit.dirty);
        *row = edit.row;
        *col = edit.col;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf() -> Buffer {
        let mut b = Buffer::open(None).unwrap();
        b.restore_rope(Rope::from_str("abc\n"), false);
        b
    }

    #[test]
    fn undo_and_redo_roundtrip() {
        let mut b = buf();
        let mut h = History::new();
        let (mut row, mut col) = (0, 0);

        h.snapshot(&b, row, col);
        b.insert_char(0, 0, 'X');
        h.seal();
        assert_eq!(b.line(0), "Xabc");

        assert!(h.undo(&mut b, &mut row, &mut col));
        assert_eq!(b.line(0), "abc");
        assert!(!b.is_dirty());

        assert!(h.redo(&mut b, &mut row, &mut col));
        assert_eq!(b.line(0), "Xabc");
        assert!(b.is_dirty());
    }

    #[test]
    fn grouped_edits_undo_as_one() {
        let mut b = buf();
        let mut h = History::new();
        let (mut row, mut col) = (0, 0);

        h.snapshot(&b, row, col);
        b.insert_char(0, 0, 'a');
        h.snapshot(&b, row, col);
        b.insert_char(0, 1, 'b');
        h.seal();
        assert_eq!(b.line(0), "ababc");

        assert!(h.undo(&mut b, &mut row, &mut col));
        assert_eq!(b.line(0), "abc");
        assert!(!h.undo(&mut b, &mut row, &mut col));
    }

    #[test]
    fn undo_restores_cursor() {
        let mut b = buf();
        let mut h = History::new();
        let (mut row, mut col) = (0, 2);

        h.snapshot(&b, 0, 1);
        b.insert_char(0, 1, 'Z');
        h.seal();

        assert!(h.undo(&mut b, &mut row, &mut col));
        assert_eq!((row, col), (0, 1));
    }
}
