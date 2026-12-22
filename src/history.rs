use std::collections::HashMap;

use ropey::Rope;

use crate::buffer::Buffer;
use crate::editor::Pos;

pub struct Edit {
    rope: Rope,
    row: usize,
    col: usize,
    dirty: bool,
    marks: HashMap<char, Pos>,
    visual: Option<VisualMarks>,
}

#[derive(Clone, Copy)]
pub struct VisualMarks {
    pub start: Pos,
    pub end: Pos,
    pub mode: char,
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

    pub fn snapshot(
        &mut self,
        buffer: &Buffer,
        row: usize,
        col: usize,
        marks: &HashMap<char, Pos>,
        visual: Option<VisualMarks>,
    ) {
        if self.group.is_none() {
            self.group = Some(Edit {
                rope: buffer.clone_rope(),
                row,
                col,
                dirty: buffer.is_dirty(),
                marks: marks.clone(),
                visual,
            });
        }
        self.redo.clear();
    }

    pub fn seal(&mut self) {
        if let Some(edit) = self.group.take() {
            self.undo.push(edit);
        }
    }

    pub fn undo_target_rope(&self) -> Option<Rope> {
        self.undo.last().map(|edit| edit.rope.clone())
    }

    pub fn redo_target_rope(&self) -> Option<Rope> {
        self.redo.last().map(|edit| edit.rope.clone())
    }

    pub fn forget_mark(&mut self, ch: char) {
        if !self.redo.is_empty() {
            if let Some(edit) = self.redo.last_mut() {
                edit.marks.remove(&ch);
            }
        } else if let Some(edit) = self.undo.last_mut() {
            edit.marks.remove(&ch);
        }
    }

    pub fn undo(
        &mut self,
        buffer: &mut Buffer,
        row: &mut usize,
        col: &mut usize,
        marks: &mut HashMap<char, Pos>,
        marks_before: HashMap<char, Pos>,
        visual: &mut Option<VisualMarks>,
        visual_before: Option<VisualMarks>,
    ) -> bool {
        self.seal();
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        let current_visual = match edit.visual {
            Some(stored) => {
                visual.replace(stored);
                visual_before
            }
            None => None,
        };
        let current = Edit {
            rope: buffer.clone_rope(),
            row: edit.row,
            col: edit.col,
            dirty: buffer.is_dirty(),
            marks: marks_before,
            visual: current_visual,
        };
        self.redo.push(current);
        buffer.restore_rope(edit.rope, edit.dirty);
        *row = edit.row;
        *col = edit.col;
        for (ch, pos) in edit.marks {
            marks.insert(ch, pos);
        }
        true
    }

    pub fn redo(
        &mut self,
        buffer: &mut Buffer,
        row: &mut usize,
        col: &mut usize,
        marks: &mut HashMap<char, Pos>,
        marks_before: HashMap<char, Pos>,
        visual: &mut Option<VisualMarks>,
        visual_before: Option<VisualMarks>,
    ) -> bool {
        self.seal();
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        let current_visual = match edit.visual {
            Some(stored) => {
                visual.replace(stored);
                visual_before
            }
            None => None,
        };
        let current = Edit {
            rope: buffer.clone_rope(),
            row: edit.row,
            col: edit.col,
            dirty: buffer.is_dirty(),
            marks: marks_before,
            visual: current_visual,
        };
        self.undo.push(current);
        buffer.restore_rope(edit.rope, edit.dirty);
        *row = edit.row;
        *col = edit.col;
        for (ch, pos) in edit.marks {
            marks.insert(ch, pos);
        }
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
        let mut marks = HashMap::new();
        let mut visual = None;

        h.snapshot(&b, row, col, &marks, None);
        b.insert_char(0, 0, 'X');
        h.seal();
        assert_eq!(b.line(0), "Xabc");

        assert!(h.undo(&mut b, &mut row, &mut col, &mut marks, HashMap::new(), &mut visual, None));
        assert_eq!(b.line(0), "abc");
        assert!(!b.is_dirty());

        assert!(h.redo(&mut b, &mut row, &mut col, &mut marks, HashMap::new(), &mut visual, None));
        assert_eq!(b.line(0), "Xabc");
        assert!(b.is_dirty());
    }

    #[test]
    fn grouped_edits_undo_as_one() {
        let mut b = buf();
        let mut h = History::new();
        let (mut row, mut col) = (0, 0);
        let mut marks = HashMap::new();
        let mut visual = None;

        h.snapshot(&b, row, col, &marks, None);
        b.insert_char(0, 0, 'a');
        h.snapshot(&b, row, col, &marks, None);
        b.insert_char(0, 1, 'b');
        h.seal();
        assert_eq!(b.line(0), "ababc");

        assert!(h.undo(&mut b, &mut row, &mut col, &mut marks, HashMap::new(), &mut visual, None));
        assert_eq!(b.line(0), "abc");
        assert!(!h.undo(&mut b, &mut row, &mut col, &mut marks, HashMap::new(), &mut visual, None));
    }

    #[test]
    fn undo_restores_cursor() {
        let mut b = buf();
        let mut h = History::new();
        let (mut row, mut col) = (0, 2);
        let mut marks = HashMap::new();
        let mut visual = None;

        h.snapshot(&b, 0, 1, &marks, None);
        b.insert_char(0, 1, 'Z');
        h.seal();

        assert!(h.undo(&mut b, &mut row, &mut col, &mut marks, HashMap::new(), &mut visual, None));
        assert_eq!((row, col), (0, 1));
    }
}
