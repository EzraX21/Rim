use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use ropey::Rope;

use crate::buffer::{Buffer, LineAdjust};
use crate::history::{History, VisualMarks};
use crate::input::{self, Key};
use crate::plugin::PluginHost;
use crate::ui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Command,
    Search,
    Visual,
    VisualLine,
    VisualBlock,
    Prompt,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Delete,
    Yank,
    Change,
    ToggleCase,
    Upper,
    Lower,
    Indent,
    Dedent,
}

impl Operator {
    fn repeat_key(self) -> char {
        match self {
            Operator::Delete => 'd',
            Operator::Yank => 'y',
            Operator::Change => 'c',
            Operator::ToggleCase => '~',
            Operator::Upper => 'U',
            Operator::Lower => 'u',
            Operator::Indent => '>',
            Operator::Dedent => '<',
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Register {
    Charwise(String),
    Linewise(Vec<String>),
    Block(Vec<String>),
}

#[derive(Clone)]
enum Recorded {
    OpMotion {
        op: Operator,
        key: Key,
        count: usize,
    },
    VisualKeys {
        keys: Vec<Key>,
    },
    Change {
        key: Key,
        count: usize,
        keys: Vec<Key>,
    },
    Insert {
        entry: Key,
        count: usize,
        keys: Vec<Key>,
    },
    OpFind {
        op: Operator,
        kind: char,
        target: char,
        count: usize,
    },
    ChangeFind {
        kind: char,
        target: char,
        count: usize,
        keys: Vec<Key>,
    },
    TextObj {
        op: Operator,
        obj: char,
        around: bool,
        count: usize,
    },
    ChangeTextObj {
        obj: char,
        around: bool,
        count: usize,
        keys: Vec<Key>,
    },
    OpMark,
    Action {
        key: Key,
        count: usize,
        arg: Option<char>,
    },
}

struct FindReq {
    kind: char,
    count: usize,
    op: Option<Operator>,
    start: Pos,
}

struct MarkOpReq {
    op: Operator,
    linewise: bool,
    count: usize,
    start: Pos,
    old_col: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}

#[derive(Clone, Copy)]
struct BlockInsertState {
    top: usize,
    bottom: usize,
    col: usize,
    cursor_col: usize,
    vcol: usize,
    pad: bool,
    skip_short: bool,
}

struct TextObjOutcome {
    range: Option<(Pos, Pos, bool, bool)>,
    anchor: Option<Pos>,
    cursor: Pos,
}

pub struct Editor {
    pub buffer: Buffer,
    startup_dir: PathBuf,
    pub mode: Mode,
    pub cursor_row: usize,
    pub cursor_col: usize,
    curswant: usize,
    set_curswant: bool,
    beep: bool,
    autoindent: bool,
    visual_capture: Option<Vec<Key>>,
    pending_visual_keys: Option<Vec<Key>>,
    pub offset_row: usize,
    pub offset_col: usize,
    pub status: String,
    pub command_line: String,
    pub should_quit: bool,
    history: History,
    pending: Pending,
    register: Option<Register>,
    named_registers: std::collections::HashMap<char, Register>,
    active_register: Option<char>,
    last_change: Option<Recorded>,
    insert_keys: Option<Vec<Key>>,
    insert_entry: Option<Key>,
    pending_change_key: Option<(Key, usize)>,
    pending_change_find: Option<(char, char, usize)>,
    pending_change_mark: bool,
    pending_text_obj: Option<(char, bool, usize)>,
    block_insert_rows: Option<BlockInsertState>,
    last_search: String,
    search_backwards: bool,
    search_re: Option<regex::Regex>,
    pub search_highlight: bool,
    visual_anchor: Option<Pos>,
    pending_plugin_command: Option<(String, String)>,
    pending_events: Vec<(String, Option<String>)>,
    recording: Option<char>,
    macro_buffer: Vec<Key>,
    macros: std::collections::HashMap<char, Vec<Key>>,
    last_macro: Option<char>,
    replaying: bool,
    insert_repeat: usize,
    find_req: Option<FindReq>,
    last_find: Option<(char, char)>,
    text_obj_req: Option<TextObjReq>,
    visual_text_obj_req: Option<(bool, usize, usize, usize)>,
    op_g_pending: Option<(Operator, usize, usize, usize)>,
    mark_op_req: Option<MarkOpReq>,
    marks: std::collections::HashMap<char, Pos>,
    op_start: Option<Pos>,
    op_end: Option<Pos>,
    visual_start: Option<Pos>,
    visual_end: Option<Pos>,
    visual_mode: Option<char>,
    insert_start: Option<Pos>,
    insert_block_end: Option<Pos>,
    block_insert_extend: bool,
    last_jump: Option<Pos>,
    pcmark_prev: Option<Pos>,
    jumplist: Vec<Pos>,
    jumplist_idx: usize,
}

struct TextObjReq {
    op: Operator,
    count: usize,
    around: bool,
    start_row: usize,
    start_col: usize,
}

#[derive(Default)]
struct Pending {
    count: Option<usize>,
    g: bool,
    op: Option<Operator>,
    op_count: Option<usize>,
    op_suffix: Option<usize>,
    op_count_digits: bool,
    mark_set: bool,
    mark_jump: Option<bool>,
    r: bool,
    r_count: Option<usize>,
    reg: bool,
    q: bool,
    at: bool,
    at_count: Option<usize>,
    match_pending: bool,
}

impl Editor {
    pub fn new(file: Option<PathBuf>) -> io::Result<Self> {
        let buffer = Buffer::open(file)?;
        let startup_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut editor = Self {
            buffer,
            startup_dir,
            mode: Mode::Normal,
            cursor_row: 0,
            cursor_col: 0,
            curswant: 0,
            set_curswant: false,
            beep: false,
            visual_capture: None,
            pending_visual_keys: None,
            offset_row: 0,
            offset_col: 0,
            status: String::new(),
            command_line: String::new(),
            should_quit: false,
            history: History::new(),
            pending: Pending::default(),
            register: None,
            named_registers: std::collections::HashMap::new(),
            active_register: None,
            last_change: None,
            insert_keys: None,
            insert_entry: None,
            pending_change_key: None,
            pending_change_find: None,
            pending_change_mark: false,
            pending_text_obj: None,
            block_insert_rows: None,
            autoindent: false,
            last_search: String::new(),
            search_backwards: false,
            search_re: None,
            search_highlight: false,
            visual_anchor: None,
            pending_plugin_command: None,
            pending_events: Vec::new(),
            recording: None,
            macro_buffer: Vec::new(),
            macros: std::collections::HashMap::new(),
            last_macro: None,
            replaying: false,
            insert_repeat: 1,
            find_req: None,
            last_find: None,
            text_obj_req: None,
            visual_text_obj_req: None,
            op_g_pending: None,
            mark_op_req: None,
            marks: std::collections::HashMap::new(),
            op_start: None,
            op_end: None,
            visual_start: None,
            visual_end: None,
            visual_mode: None,
            insert_start: None,
            insert_block_end: None,
            block_insert_extend: false,
            last_jump: None,
            pcmark_prev: None,
            jumplist: Vec::new(),
            jumplist_idx: 0,
        };
        editor.cursor_col = editor.first_non_blank();
        editor.curswant = editor.cursor_vcol();
        let last = editor.buffer.line_count().saturating_sub(1);
        if last > 0 || editor.line_len_at(0) > 0 {
            editor.op_start = Some(Pos { row: 0, col: 0 });
            editor.op_end = Some(Pos { row: last, col: 0 });
        }
        Ok(editor)
    }

    pub fn handle_key(&mut self, key: Key) {
        self.queue_event_with("key", &key_label(key));
        let stop_key = self.mode == Mode::Normal
            && key == Key::Char('q')
            && self.recording.is_some()
            && self.pending.count.is_none()
            && !self.pending.g
            && !self.pending.r
            && !self.pending.reg
            && !self.pending.q
            && !self.pending.at
            && self.pending.op.is_none();
        if self.recording.is_some() && !self.replaying && !stop_key {
            self.macro_buffer.push(key);
        }
        self.process_key(key);
    }

    fn process_key(&mut self, key: Key) {
        let before = self.mode;
        self.beep = false;
        if self.visual_capture.is_some() && is_visual_mode(before) {
            if let Some(capture) = self.visual_capture.as_mut() {
                capture.push(key);
            }
        }
        if let Some((op, count, srow, scol)) = self.op_g_pending.take() {
            if let Key::Char(c) = key {
                let start = Pos { row: srow, col: scol };
                match c {
                    'e' | 'E' => {
                        let end = self.word_back_end_pos(start, count, c == 'E');
                        self.apply_operator_range(op, Key::Char(c), count, start, end, true);
                    }
                    'g' => {
                        let landed = Pos {
                            row: 0,
                            col: self.coladvance_on_row(0, self.curswant, false),
                        };
                        let oap_start = if landed <= start { landed } else { start };
                        self.cursor_row = oap_start.row;
                        self.cursor_col = oap_start.col;
                        self.apply_linewise(op, 0, start.row + 1, self.curswant, oap_start);
                    }
                    _ => {}
                }
            }
            self.finish_key(before, key);
            return;
        }
        if self.find_req.is_some() {
            if let Some(req) = self.find_req.take() {
                if let Key::Char(target) = key {
                    self.execute_find(req, target);
                }
            }
            self.finish_key(before, key);
            return;
        }
        if self.text_obj_req.is_some() {
            if let Some(req) = self.text_obj_req.take() {
                if let Key::Char(obj) = key {
                    self.execute_text_obj(req, obj);
                }
            }
            self.finish_key(before, key);
            return;
        }
        if let Some(req) = self.mark_op_req.take() {
            if let Key::Char(ch) = key {
                self.execute_mark_op(req, ch);
            }
            self.finish_key(before, key);
            return;
        }
        if let Some(linewise) = self.pending.mark_jump.take() {
            if let Key::Char(ch) = key {
                self.jump_to_mark(ch, linewise);
            }
            self.finish_key(before, key);
            return;
        }
        if std::mem::take(&mut self.pending.mark_set) {
            if let Key::Char(ch) = key
                && ch.is_ascii_alphabetic()
            {
                self.history.forget_mark(ch);
                self.marks.insert(
                    ch,
                    Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    },
                );
            }
            self.finish_key(before, key);
            return;
        }
        if let Some((around, srow, scol, count)) = self.visual_text_obj_req.take() {
            if let Key::Char(obj) = key {
                let outcome = self.text_obj_range(
                    Pos { row: srow, col: scol },
                    self.visual_anchor,
                    obj,
                    around,
                    count,
                );
                if let Some(anchor) = outcome.anchor {
                    self.visual_anchor = Some(anchor);
                }
                self.cursor_row = outcome.cursor.row;
                self.cursor_col = outcome.cursor.col;
                self.set_curswant = true;
                if outcome.range.is_some() {
                    let word = matches!(obj, 'w' | 'W');
                    match self.mode {
                        Mode::VisualLine => self.mode = Mode::Visual,
                        Mode::VisualBlock if !word => self.mode = Mode::Visual,
                        _ => {}
                    }
                }
            }
            self.finish_key(before, key);
            return;
        }
        match self.mode {
            Mode::Normal => self.handle_normal(key),
            Mode::Insert => self.handle_insert(key),
            Mode::Command => self.handle_command(key),
            Mode::Search => self.handle_search(key),
            Mode::Visual => self.handle_visual(key),
            Mode::VisualLine => self.handle_visual_line(key),
            Mode::VisualBlock => self.handle_visual_block(key),
            Mode::Prompt => self.handle_prompt(key),
        }
        self.finish_key(before, key);
    }

    fn finish_key(&mut self, before: Mode, key: Key) {
        self.sync_adjustments();
        self.check_pcmark();
        if self.visual_capture.is_none() && !is_visual_mode(before) && is_visual_mode(self.mode) {
            self.visual_capture = Some(vec![key]);
        }
        if self.visual_capture.is_some()
            && !is_visual_mode(self.mode)
            && self.pending_visual_keys.is_none()
        {
            self.visual_capture = None;
        }
        if self.mode != before {
            self.queue_event_with("mode_change", mode_name(self.mode));
        }
        self.update_curswant();
    }

    fn update_curswant(&mut self) {
        if self.set_curswant {
            self.curswant = self.cursor_vcol();
            self.set_curswant = false;
        }
    }

    fn handle_prompt(&mut self, key: Key) {
        match key {
            Key::Esc => {
                self.mode = Mode::Normal;
                self.command_line.clear();
            }
            Key::Enter => {
                let path = self.command_line.trim().to_string();
                self.command_line.clear();
                self.mode = Mode::Normal;
                if !path.is_empty() {
                    let path = self.resolve_save_path(&path);
                    self.buffer.set_path(path);
                    self.save();
                }
            }
            Key::Backspace => {
                self.command_line.pop();
                if self.command_line.is_empty() {
                    self.mode = Mode::Normal;
                }
            }
            Key::Char(ch) => self.command_line.push(ch),
            _ => {}
        }
    }

    fn handle_visual_block(&mut self, key: Key) {
        if self.visual_count_digit(key) {
            return;
        }
        let raw_count = self.pending.count.take();
        let count = raw_count.unwrap_or(1);
        let pending_g = std::mem::take(&mut self.pending.g);
        if self.visual_motion_key(key, count, raw_count, pending_g) {
            return;
        }
        match key {
            Key::Esc | Key::Ctrl('v') => {
                self.save_visual_marks();
                self.mode = Mode::Normal;
                self.visual_anchor = None;
            }
            Key::Ctrl('q') => self.should_quit = true,
            Key::Char('d') | Key::Char('x') | Key::Char('X') => {
                self.visual_block_operator(Operator::Delete)
            }
            Key::Char('y') | Key::Char('Y') => self.visual_block_operator(Operator::Yank),
            Key::Char('c') => self.visual_block_operator(Operator::Change),
            Key::Char('D') => self.visual_block_tail_operator(false),
            Key::Char('C') => self.visual_block_tail_operator(true),
            Key::Char('S') | Key::Char('R') => self.visual_line_operator(Operator::Change),
            Key::Char('>') => self.visual_block_operator(Operator::Indent),
            Key::Char('<') => self.visual_block_operator(Operator::Dedent),
            Key::Char('~') => self.visual_block_operator(Operator::ToggleCase),
            Key::Char('U') => self.visual_block_operator(Operator::Upper),
            Key::Char('u') => self.visual_block_operator(Operator::Lower),
            Key::Char('\'') | Key::Char('`') => {
                self.pending.mark_jump = Some(key == Key::Char('\''));
            }
            Key::Char('p') | Key::Char('P') => self.visual_block_put(),
            Key::Char('I') => self.visual_block_insert(true),
            Key::Char('A') => self.visual_block_insert(false),
            Key::Char('i') | Key::Char('a') => {
                let around = key == Key::Char('a');
                self.visual_text_obj_req = Some((around, self.cursor_row, self.cursor_col, count));
            }
            Key::Char('o') => {
                if let Some(anchor) = self.visual_anchor {
                    self.visual_anchor = Some(Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    });
                    self.cursor_row = anchor.row;
                    self.cursor_col = anchor.col;
                }
            }
            _ => {}
        }
    }

    fn visual_block_put(&mut self) {
        self.save_visual_marks();
        let Some((top, _bottom, left, _right)) = self.visual_block_bounds() else {
            self.mode = Mode::Normal;
            return;
        };
        let Some(Register::Block(lines)) = self.read_register() else {
            self.visual_anchor = None;
            self.mode = Mode::Normal;
            self.status = "nothing in register".to_string();
            return;
        };
        self.visual_anchor = None;
        self.mode = Mode::Normal;
        self.snapshot();
        for (i, text) in lines.iter().enumerate() {
            let row = top + i;
            if row >= self.buffer.line_count() {
                self.buffer.append_line(String::new());
            }
            self.buffer.insert_str(row, left, text);
        }
        let last_row = (top + lines.len().saturating_sub(1)).min(self.buffer.line_count().saturating_sub(1));
        let last_len = lines.last().map(|t| t.chars().count()).unwrap_or(0);
        self.set_op_marks(
            Pos { row: top, col: left },
            Pos {
                row: last_row,
                col: left + last_len.saturating_sub(1),
            },
        );
        self.history.seal();
    }

    fn visual_block_insert(&mut self, before: bool) {
        self.save_visual_marks();
        let Some((top, bottom, left, right)) = self.visual_block_bounds() else {
            self.mode = Mode::Normal;
            return;
        };
        let Some((_, _, start_vcol, end_vcol)) = self.visual_block_vcols() else {
            self.mode = Mode::Normal;
            return;
        };
        let col = if before { left } else { right + 1 };
        let vcol = if before { start_vcol } else { end_vcol + 1 };
        self.visual_anchor = None;
        self.mode = Mode::Insert;
        self.snapshot();
        self.cursor_row = top;
        self.cursor_col = col.min(self.line_len());
        self.insert_start = Some(Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        });
        self.insert_block_end = None;
        self.block_insert_extend = true;
        self.block_insert_rows = Some(BlockInsertState {
            top,
            bottom,
            col,
            cursor_col: left,
            vcol,
            pad: !before,
            skip_short: before,
        });
        self.autoindent = false;
        self.insert_keys = Some(Vec::new());
    }

    pub fn visual_block_bounds(&self) -> Option<(usize, usize, usize, usize)> {
        let (top, bottom, start_vcol, end_vcol) = self.visual_block_vcols()?;
        let top_line: Vec<char> = self.buffer.line(top).chars().collect();
        let bottom_line: Vec<char> = self.buffer.line(bottom).chars().collect();
        let left = coladvance_chars(&top_line, start_vcol, true);
        let right = coladvance_chars(&bottom_line, end_vcol, true);
        Some((top, bottom, left, right))
    }

    fn visual_block_vcols(&self) -> Option<(usize, usize, usize, usize)> {
        let anchor = self.visual_anchor?;
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let (from, to) = order(anchor, cursor);
        let (sc1, ec1) = self.vvcol_at(anchor);
        let (sc2, ec2) = self.vvcol_at(cursor);
        let start_vcol = sc1.min(sc2);
        let mut end_vcol = ec1.max(ec2);
        if self.curswant == MAXCOL {
            end_vcol = 0;
            for row in from.row..=to.row {
                let chars: Vec<char> = self.buffer.line(row).chars().collect();
                let end = if chars.is_empty() {
                    0
                } else {
                    line_width(&chars).saturating_sub(1)
                };
                end_vcol = end_vcol.max(end);
            }
        }
        Some((from.row, to.row, start_vcol, end_vcol))
    }

    fn vvcol_at(&self, pos: Pos) -> (usize, usize) {
        let chars: Vec<char> = self.buffer.line(pos.row).chars().collect();
        let col = pos.col.min(chars.len());
        let mut vcol = 0usize;
        for (i, &ch) in chars.iter().enumerate() {
            if i == col {
                let width = char_cell_width(ch, vcol);
                return (vcol, vcol + width - 1);
            }
            vcol += char_cell_width(ch, vcol);
        }
        (vcol, vcol)
    }

    fn visual_block_operator(&mut self, op: Operator) {
        self.save_visual_marks();
        let Some((top, bottom, start_vcol, end_vcol)) = self.visual_block_vcols() else {
            self.mode = Mode::Normal;
            return;
        };
        let (lo, hi) = self
            .visual_anchor
            .map(|a| {
                order(
                    a,
                    Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    },
                )
            })
            .unwrap_or((Pos { row: top, col: 0 }, Pos { row: bottom, col: 0 }));
        self.visual_anchor = None;
        self.mode = Mode::Normal;
        self.record_visual_capture(op);
        let top_line: Vec<char> = self.buffer.line(top).chars().collect();
        let block_col = coladvance_chars(&top_line, start_vcol, true);
        match op {
            Operator::Yank => {
                let mut lines = Vec::new();
                for row in top..=bottom {
                    let chars: Vec<char> = self.buffer.line(row).chars().collect();
                    let bd = block_prep(&chars, start_vcol, end_vcol, false, false);
                    let lo = bd.textcol.min(chars.len());
                    let hi = (bd.textcol + bd.textlen).min(chars.len());
                    lines.push(chars[lo..hi].iter().collect());
                }
                self.store_register(Register::Block(lines));
                self.cursor_row = top;
                self.cursor_col = block_col;
                self.clamp_cursor_col();
                self.status = "yanked".to_string();
                self.set_curswant = true;
                self.set_op_marks(lo, hi);
            }
            Operator::Delete | Operator::Change => {
                self.snapshot();
                self.set_op_marks(lo, Pos { row: hi.row, col: lo.col });
                let mut removed = Vec::new();
                let mut cursor_col = block_col;
                for row in top..=bottom {
                    let chars: Vec<char> = self.buffer.line(row).chars().collect();
                    let ybd = block_prep(&chars, start_vcol, end_vcol, false, false);
                    let lo = ybd.textcol.min(chars.len());
                    let hi = (ybd.textcol + ybd.textlen).min(chars.len());
                    removed.push(chars[lo..hi].iter().collect::<String>());
                    let bd = block_prep(&chars, start_vcol, end_vcol, true, false);
                    if bd.textlen == 0 {
                        continue;
                    }
                    if row == top {
                        cursor_col = bd.textcol + bd.startspaces;
                    }
                    let mut new_line: Vec<char> = Vec::new();
                    new_line.extend_from_slice(&chars[..bd.textcol.min(chars.len())]);
                    new_line.extend(std::iter::repeat(' ').take(bd.startspaces + bd.endspaces));
                    let tail = bd.textcol + bd.textlen;
                    if tail < chars.len() {
                        new_line.extend_from_slice(&chars[tail..]);
                    }
                    self.buffer.set_line(row, new_line.into_iter().collect());
                }
                self.store_register(Register::Block(removed));
                self.cursor_row = top;
                self.cursor_col = cursor_col;
                self.set_curswant = true;
                if op == Operator::Change {
                    self.mode = Mode::Insert;
                    self.autoindent = false;
                    self.insert_keys = Some(Vec::new());
                    self.insert_start = Some(Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    });
                    self.insert_block_end = None;
                    self.block_insert_extend = false;
                    self.block_insert_rows = Some(BlockInsertState {
                        top,
                        bottom,
                        col: cursor_col,
                        cursor_col,
                        vcol: start_vcol,
                        pad: false,
                        skip_short: true,
                    });
                } else {
                    self.clamp_cursor_col();
                    self.history.seal();
                }
            }
            Operator::ToggleCase | Operator::Upper | Operator::Lower => {
                self.snapshot();
                for row in top..=bottom {
                    let chars: Vec<char> = self.buffer.line(row).chars().collect();
                    let bd = block_prep(&chars, start_vcol, end_vcol, false, false);
                    if bd.textlen == 0 {
                        continue;
                    }
                    let lo = bd.textcol.min(chars.len());
                    let hi = (bd.textcol + bd.textlen).min(chars.len());
                    if hi > lo {
                        self.case_change_range(op, Pos { row, col: lo }, Pos { row, col: hi - 1 }, true);
                    }
                }
                self.cursor_row = top;
                self.cursor_col = block_col;
                self.clamp_cursor_col();
                self.set_curswant = true;
                self.set_op_marks(lo, hi);
                self.history.seal();
            }
            Operator::Indent | Operator::Dedent => {
                let left = op == Operator::Dedent;
                self.snapshot();
                for row in top..=bottom {
                    let chars: Vec<char> = self.buffer.line(row).chars().collect();
                    if chars.is_empty() {
                        continue;
                    }
                    let bd = block_prep(&chars, start_vcol, end_vcol, true, left);
                    if bd.is_short {
                        continue;
                    }
                    let new_line = shift_block_line(&chars, &bd, left, 8, start_vcol);
                    let new_text: String = new_line.into_iter().collect();
                    if new_text != chars.iter().collect::<String>() {
                        self.buffer.set_line(row, new_text);
                    }
                }
                self.cursor_row = top;
                self.cursor_col = block_col;
                self.clamp_cursor_col();
                self.set_curswant = true;
                let end_col = self.line_len_at(bottom).saturating_sub(1);
                self.set_op_marks(lo, Pos { row: bottom, col: end_col });
                self.history.seal();
            }
        }
    }

    fn visual_block_tail_operator(&mut self, change: bool) {
        self.save_visual_marks();
        let Some((top, bottom, start_vcol, _end_vcol)) = self.visual_block_vcols() else {
            self.mode = Mode::Normal;
            return;
        };
        let (lo, hi) = self
            .visual_anchor
            .map(|a| {
                order(
                    a,
                    Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    },
                )
            })
            .unwrap_or((Pos { row: top, col: 0 }, Pos { row: bottom, col: 0 }));
        self.visual_anchor = None;
        self.mode = Mode::Normal;
        let op = if change { Operator::Change } else { Operator::Delete };
        self.record_visual_capture(op);
        let top_line: Vec<char> = self.buffer.line(top).chars().collect();
        let left_col = coladvance_chars(&top_line, start_vcol, true);
        self.snapshot();
        self.set_op_marks(lo, Pos { row: hi.row, col: lo.col });
        let mut removed = Vec::new();
        for row in top..=bottom {
            let chars: Vec<char> = self.buffer.line(row).chars().collect();
            let width = line_width(&chars);
            if width < start_vcol {
                continue;
            }
            let at = coladvance_chars(&chars, start_vcol, true).min(chars.len());
            removed.push(chars[at..].iter().collect::<String>());
            if at < chars.len() {
                self.buffer.set_line(row, chars[..at].iter().collect());
            }
        }
        self.store_register(Register::Block(removed));
        self.cursor_row = top;
        self.cursor_col = left_col;
        self.set_curswant = true;
        if change {
            self.mode = Mode::Insert;
            self.autoindent = false;
            self.insert_keys = Some(Vec::new());
            self.insert_start = Some(Pos {
                row: self.cursor_row,
                col: self.cursor_col,
            });
            self.insert_block_end = None;
            self.block_insert_extend = false;
            self.block_insert_rows = Some(BlockInsertState {
                top,
                bottom,
                col: left_col,
                cursor_col: left_col,
                vcol: start_vcol,
                pad: false,
                skip_short: true,
            });
        } else {
            self.clamp_cursor_col();
            self.history.seal();
        }
    }

    pub fn take_plugin_command(&mut self) -> Option<(String, String)> {
        self.pending_plugin_command.take()
    }

    pub fn take_events(&mut self) -> Vec<(String, Option<String>)> {
        std::mem::take(&mut self.pending_events)
    }

    pub fn queue_event(&mut self, name: &str) {
        self.pending_events.push((name.to_string(), None));
    }

    pub fn queue_event_with(&mut self, name: &str, data: &str) {
        self.pending_events
            .push((name.to_string(), Some(data.to_string())));
    }

    pub fn is_done(&self) -> bool {
        self.should_quit
    }

    fn handle_visual_line(&mut self, key: Key) {
        if self.visual_count_digit(key) {
            return;
        }
        let raw_count = self.pending.count.take();
        let count = raw_count.unwrap_or(1);
        let pending_g = std::mem::take(&mut self.pending.g);
        if self.visual_motion_key(key, count, raw_count, pending_g) {
            return;
        }
        match key {
            Key::Esc | Key::Char('V') => {
                self.save_visual_marks();
                self.mode = Mode::Normal;
                self.visual_anchor = None;
            }
            Key::Ctrl('q') => self.should_quit = true,
            Key::Char('d') | Key::Char('x') | Key::Char('X') | Key::Char('D') => {
                self.visual_line_operator(Operator::Delete)
            }
            Key::Char('y') | Key::Char('Y') => self.visual_line_operator(Operator::Yank),
            Key::Char('c') | Key::Char('C') | Key::Char('S') | Key::Char('R') => {
                self.visual_line_operator(Operator::Change)
            }
            Key::Char('>') => self.visual_line_operator(Operator::Indent),
            Key::Char('<') => self.visual_line_operator(Operator::Dedent),
            Key::Char('~') => self.visual_line_operator(Operator::ToggleCase),
            Key::Char('U') => self.visual_line_operator(Operator::Upper),
            Key::Char('u') => self.visual_line_operator(Operator::Lower),
            Key::Char('\'') | Key::Char('`') => {
                self.pending.mark_jump = Some(key == Key::Char('\''));
            }
            Key::Char('i') | Key::Char('a') => {
                let around = key == Key::Char('a');
                self.visual_text_obj_req = Some((around, self.cursor_row, self.cursor_col, count));
            }
            Key::Char('o') => {
                if let Some(anchor) = self.visual_anchor {
                    self.visual_anchor = Some(Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    });
                    self.cursor_row = anchor.row;
                    self.cursor_col = anchor.col;
                }
            }
            _ => {}
        }
    }

    fn visual_line_operator(&mut self, op: Operator) {
        self.save_visual_marks();
        let Some(anchor) = self.visual_anchor.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let (from, to) = order(anchor, cursor);
        self.mode = Mode::Normal;
        let target = self.curswant;
        self.record_visual_capture(op);
        self.cursor_row = from.row;
        self.cursor_col = 0;
        self.apply_linewise(
            op,
            from.row,
            to.row - from.row + 1,
            target,
            Pos { row: from.row, col: 0 },
        );
    }

    pub fn visual_line_bounds(&self) -> Option<(usize, usize)> {
        let anchor = self.visual_anchor?;
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let (from, to) = order(anchor, cursor);
        Some((from.row, to.row))
    }

    fn handle_visual(&mut self, key: Key) {
        if self.visual_count_digit(key) {
            return;
        }
        let raw_count = self.pending.count.take();
        let count = raw_count.unwrap_or(1);
        let pending_g = std::mem::take(&mut self.pending.g);
        if self.visual_motion_key(key, count, raw_count, pending_g) {
            return;
        }
        match key {
            Key::Esc | Key::Char('v') => {
                self.save_visual_marks();
                self.mode = Mode::Normal;
                self.visual_anchor = None;
            }
            Key::Ctrl('q') => self.should_quit = true,
            Key::Char('d') | Key::Char('x') => self.visual_operator(Operator::Delete),
            Key::Char('D') | Key::Char('X') => self.visual_char_line_delete(),
            Key::Char('y') => self.visual_operator(Operator::Yank),
            Key::Char('Y') => self.visual_line_operator(Operator::Yank),
            Key::Char('c') => self.visual_operator(Operator::Change),
            Key::Char('C') | Key::Char('S') | Key::Char('R') => {
                self.visual_line_operator(Operator::Change)
            }
            Key::Char('>') => self.visual_operator(Operator::Indent),
            Key::Char('<') => self.visual_operator(Operator::Dedent),
            Key::Char('~') => self.visual_operator(Operator::ToggleCase),
            Key::Char('U') => self.visual_operator(Operator::Upper),
            Key::Char('u') => self.visual_operator(Operator::Lower),
            Key::Char('\'') | Key::Char('`') => {
                self.pending.mark_jump = Some(key == Key::Char('\''));
            }
            Key::Char('i') | Key::Char('a') => {
                let around = key == Key::Char('a');
                self.visual_text_obj_req = Some((around, self.cursor_row, self.cursor_col, count));
            }
            Key::Char('o') => {
                if let Some(anchor) = self.visual_anchor {
                    self.visual_anchor = Some(Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    });
                    self.cursor_row = anchor.row;
                    self.cursor_col = anchor.col;
                }
            }
            _ => {}
        }
    }

    fn visual_count_digit(&mut self, key: Key) -> bool {
        if let Key::Char(ch) = key
            && ch.is_ascii_digit()
            && (self.pending.count.is_some() || (ch != '0' && !self.pending.g))
        {
            let digit = ch.to_digit(10).unwrap() as usize;
            let current = self.pending.count.unwrap_or(0);
            self.pending.count = Some(current * 10 + digit);
            return true;
        }
        false
    }

    fn visual_motion_key(
        &mut self,
        key: Key,
        count: usize,
        raw_count: Option<usize>,
        pending_g: bool,
    ) -> bool {
        match key {
            Key::Char('h') | Key::Left => {
                for _ in 0..count {
                    self.move_left_visual();
                }
            }
            Key::Char('j') | Key::Down => {
                for _ in 0..count {
                    self.move_down();
                }
            }
            Key::Char('k') | Key::Up => {
                for _ in 0..count {
                    self.move_up();
                }
            }
            Key::Char('l') | Key::Right | Key::Char(' ') => {
                for _ in 0..count {
                    self.move_right_visual();
                }
            }
            Key::Char('w') => self.move_word_forward_n(count, false),
            Key::Char('W') => self.move_word_forward_n(count, true),
            Key::Char('b') => self.move_word_backward_n(count, false),
            Key::Char('B') => self.move_word_backward_n(count, true),
            Key::Char('e') => self.move_word_end_n(count, false),
            Key::Char('E') => self.move_word_end_n(count, true),
            Key::Char('f') | Key::Char('F') | Key::Char('t') | Key::Char('T') => {
                let Key::Char(kind) = key else {
                    return true;
                };
                self.find_req = Some(FindReq {
                    kind,
                    count,
                    op: None,
                    start: Pos { row: self.cursor_row, col: self.cursor_col },
                });
            }
            Key::Char('0') | Key::Home => {
                self.cursor_col = 0;
                self.set_curswant = true;
            }
            Key::Char('^') => {
                self.cursor_col = self.first_non_blank();
                self.set_curswant = true;
            }
            Key::Char('$') | Key::End => self.dollar_motion(count),
            Key::Char('G') => {
                let row = match raw_count {
                    Some(n) => n.saturating_sub(1),
                    None => usize::MAX,
                };
                self.goto_line(row);
            }
            Key::Char('g') => {
                if pending_g {
                    let row = raw_count.map(|n| n.saturating_sub(1)).unwrap_or(0);
                    self.goto_line(row);
                } else {
                    self.pending.g = true;
                    self.pending.count = raw_count;
                }
            }
            _ => return false,
        }
        true
    }

    fn visual_operator(&mut self, op: Operator) {
        self.save_visual_marks();
        let Some(anchor) = self.visual_anchor.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        self.mode = Mode::Normal;
        let target = self.curswant;
        self.record_visual_capture(op);
        let (from, to) = order(anchor, cursor);
        let to_len = self.line_len_at(to.row);
        let (eff_to, inclusive) = if to.col >= to_len {
            if to.row + 1 < self.buffer.line_count() {
                (Pos { row: to.row + 1, col: 0 }, false)
            } else {
                (Pos { row: to.row, col: to_len }, false)
            }
        } else {
            (to, true)
        };
        if op == Operator::Yank {
            self.cursor_row = from.row;
            self.cursor_col = from.col;
        }
        self.apply_charwise(op, from, eff_to, target, inclusive);
    }

    fn visual_char_line_delete(&mut self) {
        self.save_visual_marks();
        let Some(anchor) = self.visual_anchor.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let (from, to) = order(anchor, cursor);
        self.mode = Mode::Normal;
        let target = self.curswant;
        self.record_visual_capture(Operator::Delete);
        self.cursor_row = from.row;
        self.cursor_col = cursor.col;
        self.apply_linewise(
            Operator::Delete,
            from.row,
            to.row - from.row + 1,
            target,
            from,
        );
    }

    fn record_visual_capture(&mut self, op: Operator) {
        let mut capture = self.visual_capture.take();
        if let Some(keys) = capture.as_mut()
            && let Some(last) = keys.last_mut()
        {
            let mapped = match last {
                Key::Char('D') | Key::Char('X') => Some(Key::Char('d')),
                Key::Char('C') | Key::Char('S') | Key::Char('R') => Some(Key::Char('c')),
                _ => None,
            };
            if let Some(key) = mapped {
                *last = key;
            }
        }
        match op {
            Operator::Yank => {}
            Operator::Change => {
                self.pending_visual_keys = capture;
            }
            _ => {
                if let Some(keys) = capture {
                    self.last_change = Some(Recorded::VisualKeys { keys });
                }
            }
        }
    }

    pub fn visual_bounds(&self) -> Option<(Pos, Pos)> {
        let anchor = self.visual_anchor?;
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        Some(order(anchor, cursor))
    }

    fn handle_normal(&mut self, key: Key) {
        if let Key::Char(ch) = key
            && ch.is_ascii_digit()
            && (self.pending.count.is_some()
                || (ch != '0' && !self.pending.g && self.pending.op.is_none()))
        {
            let digit = ch.to_digit(10).unwrap() as usize;
            let current = self.pending.count.unwrap_or(0);
            self.pending.count = Some(current * 10 + digit);
            return;
        }

        if let Key::Char(ch) = key
            && ch.is_ascii_digit()
            && self.pending.op.is_some()
            && (self.pending.op_count_digits || ch != '0')
        {
            let digit = ch.to_digit(10).unwrap() as usize;
            let current = self.pending.op_suffix.unwrap_or(0);
            if !self.pending.op_count_digits {
                self.pending.op_suffix = Some(digit);
                self.pending.op_count_digits = true;
            } else {
                self.pending.op_suffix = Some(current * 10 + digit);
            }
            return;
        }

        let count = self.pending.count.take();
        let pending_g = std::mem::take(&mut self.pending.g);

        if std::mem::take(&mut self.pending.match_pending) {
            if let Key::Char(m) = key {
                if let Some(op) = self.pending.op.take() {
                    let n = self.pending.op_count.take().unwrap_or(1)
                        * self.pending.op_suffix.take().unwrap_or(1);
                    self.operator_match(op, n);
                } else {
                    self.match_pairs(m, count.unwrap_or(1));
                }
            }
            return;
        }

        if pending_g {
            match key {
                Key::Char('~') => {
                    self.begin_operator(Operator::ToggleCase, count);
                    return;
                }
                Key::Char('u') => {
                    self.begin_operator(Operator::Lower, count);
                    return;
                }
                Key::Char('U') => {
                    self.begin_operator(Operator::Upper, count);
                    return;
                }
                _ => {}
            }
        }

        if std::mem::take(&mut self.pending.r) {
            let r_count = self.pending.r_count.take();
            if let Key::Char(ch) = key {
                let n = r_count.or(count).unwrap_or(1);
                self.replace_char(ch, n);
                self.last_change = Some(Recorded::Action {
                    key: Key::Char('r'),
                    count: n,
                    arg: Some(ch),
                });
            }
            return;
        }

        if std::mem::take(&mut self.pending.reg) {
            if let Key::Char(ch) = key {
                self.active_register = Some(ch);
            }
            return;
        }

        if std::mem::take(&mut self.pending.q) {
            if let Key::Char(ch) = key {
                self.start_recording(ch);
            }
            return;
        }

        if std::mem::take(&mut self.pending.at) {
            let n = self.pending.at_count.take().or(count).unwrap_or(1);
            match key {
                Key::Char('@') => {
                    if let Some(reg) = self.last_macro {
                        self.replay_macro(reg, n);
                    } else {
                        self.status = "no previous macro".to_string();
                    }
                }
                Key::Char(ch) => self.replay_macro(ch, n),
                _ => {}
            }
            return;
        }

        if let Some(op) = self.pending.op {
            self.handle_operator_key(op, key, count);
            return;
        }

        if matches!(key, Key::Char('\'') | Key::Char('`')) {
            self.pending.mark_jump = Some(key == Key::Char('\''));
            return;
        }

        if key == Key::Char('m') {
            self.pending.mark_set = true;
            return;
        }

        if let Key::Char('%') = key {
            self.match_pairs('%', count.unwrap_or(1));
            return;
        }

        if key == Key::Char('.') {
            self.repeat_last_change();
            return;
        }

        if key == Key::Char('"') {
            self.pending.reg = true;
            return;
        }

        if key == Key::Char('q') {
            if let Some(reg) = self.recording.take() {
                self.finish_recording(reg);
            } else {
                self.pending.q = true;
            }
            return;
        }

        if key == Key::Char('@') {
            self.pending.at = true;
            self.pending.at_count = count;
            return;
        }

        match key {
            Key::Ctrl('q') => self.should_quit = true,
            Key::Ctrl('s') => self.save(),
            Key::Ctrl('r') => self.redo(),
            Key::Ctrl('u') => self.undo(),
            Key::Char('h') | Key::Left => self.move_left_normal_n(count.unwrap_or(1)),
            Key::Char('j') | Key::Down => self.move_down_n(count.unwrap_or(1)),
            Key::Char('k') | Key::Up => self.move_up_n(count.unwrap_or(1)),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right_normal_n(count.unwrap_or(1)),
            Key::Char('0') | Key::Home => {
                self.cursor_col = 0;
                self.set_curswant = true;
            }
            Key::Char('^') => {
                self.cursor_col = self.first_non_blank();
                self.set_curswant = true;
            }
            Key::Char('$') | Key::End => self.dollar_motion(count.unwrap_or(1)),
            Key::Char('G') => {
                let row = match count {
                    Some(n) => n.saturating_sub(1),
                    None => usize::MAX,
                };
                self.goto_line(row);
            }
            Key::Char('g') if pending_g => {
                let row = count.map(|n| n.saturating_sub(1)).unwrap_or(0);
                self.goto_line(row);
            }
            Key::Char('e') if pending_g => {
                let start = Pos { row: self.cursor_row, col: self.cursor_col };
                let pos = self.word_back_end_pos(start, count.unwrap_or(1), false);
                if pos == start {
                    self.beep = true;
                }
                self.cursor_row = pos.row;
                self.cursor_col = pos.col;
                self.set_curswant = true;
            }
            Key::Char('E') if pending_g => {
                let start = Pos { row: self.cursor_row, col: self.cursor_col };
                let pos = self.word_back_end_pos(start, count.unwrap_or(1), true);
                if pos == start {
                    self.beep = true;
                }
                self.cursor_row = pos.row;
                self.cursor_col = pos.col;
                self.set_curswant = true;
            }
            Key::Char('J') if pending_g => {
                self.join_lines_no_space(count.unwrap_or(1));
                self.last_change = Some(Recorded::Action {
                    key: Key::Char('g'),
                    count: count.unwrap_or(1),
                    arg: Some('J'),
                });
            }
            Key::Char('g') => {
                self.pending.g = true;
                self.pending.count = count;
            }
            Key::Char('i') => {
                self.insert_entry = Some(Key::Char('i'));
                self.insert_repeat = count.unwrap_or(1);
                self.enter_insert();
            }
            Key::Char('a') => {
                self.insert_entry = Some(Key::Char('a'));
                self.insert_repeat = count.unwrap_or(1);
                if self.line_len() > 0 {
                    self.cursor_col += 1;
                }
                self.enter_insert();
            }
            Key::Char('A') => {
                self.insert_entry = Some(Key::Char('A'));
                self.insert_repeat = count.unwrap_or(1);
                self.cursor_col = self.line_len();
                self.enter_insert();
            }
            Key::Char('I') => {
                self.insert_entry = Some(Key::Char('I'));
                self.insert_repeat = count.unwrap_or(1);
                self.cursor_col = self.first_non_blank();
                self.enter_insert();
            }
            Key::Char('o') => {
                self.insert_entry = Some(Key::Char('o'));
                self.insert_repeat = count.unwrap_or(1);
                self.snapshot();
                self.buffer.split_line(self.cursor_row, self.line_len());
                self.cursor_row += 1;
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('O') => {
                self.insert_entry = Some(Key::Char('O'));
                self.insert_repeat = count.unwrap_or(1);
                self.snapshot();
                self.buffer.insert_lines(self.cursor_row, &[String::new()]);
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('r') => {
                self.pending.r = true;
                self.pending.r_count = count;
            }
            Key::Char('f') | Key::Char('F') | Key::Char('t') | Key::Char('T') => {
                if let Key::Char(kind) = key {
                    self.find_req = Some(FindReq {
                        kind,
                        count: count.unwrap_or(1),
                        op: None,
                        start: Pos { row: self.cursor_row, col: self.cursor_col },
                    });
                }
            }
            Key::Char(';') => self.repeat_find(false, count.unwrap_or(1)),
            Key::Char(',') => self.repeat_find(true, count.unwrap_or(1)),
            Key::Char('J') => {
                self.join_lines(count.unwrap_or(1));
                self.last_change = Some(Recorded::Action {
                    key: Key::Char('J'),
                    count: count.unwrap_or(1),
                    arg: None,
                });
            }
            Key::Char('~') => {
                self.toggle_case(count.unwrap_or(1));
                self.last_change = Some(Recorded::Action {
                    key: Key::Char('~'),
                    count: count.unwrap_or(1),
                    arg: None,
                });
            }
            Key::Char('v') => {
                self.mode = Mode::Visual;
                self.visual_anchor = Some(Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                });
            }
            Key::Char('V') => {
                self.mode = Mode::VisualLine;
                self.visual_anchor = Some(Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                });
            }
            Key::Ctrl('v') => {
                self.mode = Mode::VisualBlock;
                self.visual_anchor = Some(Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                });
            }
            Key::Char('x') | Key::Delete => {
                self.delete_forward_n(count.unwrap_or(1));
                self.last_change = Some(Recorded::Action {
                    key: Key::Char('x'),
                    count: count.unwrap_or(1),
                    arg: None,
                });
            }
            Key::Char('d') => self.begin_operator(Operator::Delete, count),
            Key::Char('y') => self.begin_operator(Operator::Yank, count),
            Key::Char('c') => self.begin_operator(Operator::Change, count),
            Key::Char('D') => self.handle_operator_key(Operator::Delete, Key::Char('D'), count),
            Key::Char('C') => self.handle_operator_key(Operator::Change, Key::Char('C'), count),
            Key::Char('Y') => self.handle_operator_key(Operator::Yank, Key::Char('Y'), count),
            Key::Char('S') => self.handle_operator_key(Operator::Change, Key::Char('S'), count),
            Key::Char('s') => self.handle_operator_key(Operator::Change, Key::Char('s'), count),
            Key::Char('X') => self.handle_operator_key(Operator::Delete, Key::Char('X'), count),
            Key::Char('>') => self.begin_operator(Operator::Indent, count),
            Key::Char('<') => self.begin_operator(Operator::Dedent, count),
            Key::Char('p') => self.put(count.unwrap_or(1), true),
            Key::Char('P') => self.put(count.unwrap_or(1), false),
            Key::Char('w') => self.move_word_forward_n(count.unwrap_or(1), false),
            Key::Char('W') => self.move_word_forward_n(count.unwrap_or(1), true),
            Key::Char('b') => self.move_word_backward_n(count.unwrap_or(1), false),
            Key::Char('B') => self.move_word_backward_n(count.unwrap_or(1), true),
            Key::Char('e') => self.move_word_end_n(count.unwrap_or(1), false),
            Key::Char('E') => self.move_word_end_n(count.unwrap_or(1), true),
            Key::Char('u') => self.undo(),
            Key::Char(':') => {
                self.mode = Mode::Command;
                self.command_line.clear();
            }
            Key::Char('/') => {
                self.mode = Mode::Search;
                self.search_backwards = false;
                self.command_line.clear();
            }
            Key::Char('?') => {
                self.mode = Mode::Search;
                self.search_backwards = true;
                self.command_line.clear();
            }
            Key::Char('n') => self.search_next(self.search_backwards, count.unwrap_or(1)),
            Key::Char('N') => self.search_next(!self.search_backwards, count.unwrap_or(1)),
            Key::Ctrl('o') => self.jump_list(-(count.unwrap_or(1) as isize)),
            Key::Tab | Key::Ctrl('i') => self.jump_list(count.unwrap_or(1) as isize),
            Key::PageUp => self.page_move(-1),
            Key::PageDown => self.page_move(1),
            _ => {}
        }
    }

    fn start_recording(&mut self, reg: char) {
        if reg.is_ascii_uppercase() {
            let lower = reg.to_ascii_lowercase();
            let existing = self.macros.get(&lower).cloned().unwrap_or_default();
            self.macro_buffer = existing;
            self.recording = Some(lower);
        } else {
            self.macro_buffer.clear();
            self.recording = Some(reg);
        }
        self.status = format!("recording @{reg}");
    }

    fn finish_recording(&mut self, reg: char) {
        let keys = std::mem::take(&mut self.macro_buffer);
        self.macros.insert(reg, keys);
        self.last_macro = Some(reg);
        self.status = String::new();
    }

    fn replay_macro(&mut self, reg: char, count: usize) {
        let Some(keys) = self.macros.get(&reg).cloned() else {
            self.status = format!("macro @{reg} is not defined");
            return;
        };
        if keys.is_empty() {
            return;
        }
        self.last_macro = Some(reg);
        self.replaying = true;
        for _ in 0..count {
            for key in &keys {
                self.handle_key(*key);
            }
        }
        self.replaying = false;
    }

    fn begin_operator(&mut self, op: Operator, count: Option<usize>) {
        self.pending.op = Some(op);
        self.pending.op_count = count;
        self.pending.op_suffix = None;
        self.pending.op_count_digits = false;
    }

    fn clear_pending(&mut self) {
        self.pending.op = None;
        self.pending.op_count = None;
        self.pending.op_suffix = None;
        self.pending.op_count_digits = false;
        self.pending.count = None;
    }

    fn handle_operator_key(&mut self, op: Operator, key: Key, count: Option<usize>) {
        let effective = self.pending.op_count.unwrap_or(1)
            * self.pending.op_suffix.unwrap_or(1)
            * count.unwrap_or(1);
        let old_col = self.curswant;

        if key == Key::Esc {
            self.clear_pending();
            return;
        }

        if let Key::Char(ch) = key
            && ch == op.repeat_key()
        {
            self.clear_pending();
            let last = self.buffer.line_count().saturating_sub(1);
            if effective > 1 && self.cursor_row >= last {
                return;
            }
            let target_row = (self.cursor_row + effective - 1).min(last);
            let line_count = target_row - self.cursor_row + 1;
            if matches!(
                op,
                Operator::ToggleCase | Operator::Upper | Operator::Lower
            ) && effective <= 1
            {
                self.cursor_col = self.first_non_blank();
            }
            self.apply_linewise(
                op,
                self.cursor_row,
                line_count,
                old_col,
                Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                },
            );
            self.record_op(op, key, effective);
            return;
        }

        self.clear_pending();

        let start = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };

        if matches!(key, Key::Char('\'') | Key::Char('`')) {
            self.mark_op_req = Some(MarkOpReq {
                op,
                linewise: key == Key::Char('\''),
                count: effective,
                start,
                old_col,
            });
            return;
        }

        if let Key::Char('S') = key {
            let last = self.buffer.line_count().saturating_sub(1);
            if effective > 1 && start.row >= last {
                return;
            }
            let target_row = (start.row + effective - 1).min(last);
            let line_count = target_row - start.row + 1;
            self.apply_linewise(op, start.row, line_count, old_col, start);
            self.record_op(op, key, effective);
            return;
        }

        if matches!(key, Key::Char('D') | Key::Char('C') | Key::Char('Y')) {
            let last = self.buffer.line_count().saturating_sub(1);
            self.curswant = MAXCOL;
            self.set_curswant = false;
            if effective > 1 && start.row >= last {
                self.beep = true;
                return;
            }
            let row = (start.row + effective - 1).min(last);
            let len = self.line_len_at(row);
            let end = Pos { row, col: len.saturating_sub(1) };
            self.apply_operator_range(op, key, effective, start, end, true);
            return;
        }

        if let Key::Char('X') = key {
            let removed = effective.min(start.col);
            if removed == 0 {
                return;
            }
            let from = Pos { row: start.row, col: start.col - removed };
            let to = Pos { row: start.row, col: start.col - 1 };
            self.apply_charwise(op, from, to, old_col, true);
            self.record_op(op, key, effective);
            return;
        }

        if matches!(
            key,
            Key::Char('j') | Key::Down | Key::Char('k') | Key::Up | Key::Char('G')
        ) {
            let last = self.buffer.line_count().saturating_sub(1);
            let target = match key {
                Key::Char('k') | Key::Up => start.row.saturating_sub(effective),
                Key::Char('G') => last,
                _ => (start.row + effective).min(last),
            };
            if target == start.row && key != Key::Char('G') {
                return;
            }
            let landed = Pos {
                row: target,
                col: self.coladvance_on_row(target, old_col, false),
            };
            let oap_start = if start <= landed { start } else { landed };
            let (from, to) = if target < start.row {
                (target, start.row)
            } else {
                (start.row, target)
            };
            self.cursor_row = oap_start.row;
            self.cursor_col = oap_start.col;
            self.apply_linewise(op, from, to - from + 1, old_col, oap_start);
            self.record_op(op, key, effective);
            return;
        }

        if matches!(key, Key::Char('i') | Key::Char('a')) {
            let around = key == Key::Char('a');
            self.text_obj_req = Some(TextObjReq {
                op,
                count: effective,
                around,
                start_row: start.row,
                start_col: start.col,
            });
            return;
        }

        if matches!(key, Key::Char('f') | Key::Char('F') | Key::Char('t') | Key::Char('T')) {
            let Key::Char(kind) = key else { unreachable!() };
            self.clear_pending();
            self.find_req = Some(FindReq {
                kind,
                count: effective,
                op: Some(op),
                start,
            });
            return;
        }

        if let Key::Char('%') = key {
            self.operator_match(op, effective);
            return;
        }

        if let Key::Char('g') = key {
            self.op_g_pending = Some((op, effective, start.row, start.col));
            return;
        }

        let Some((end, inclusive)) = self.operator_motion(key, effective, start, op) else {
            return;
        };
        self.apply_operator_range(op, key, effective, start, end, inclusive);
    }

    fn operator_match(&mut self, op: Operator, count: usize) {
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let mut cur = start;
        for _ in 0..count {
            let Some(t) = self.match_pair_pos(cur) else {
                return;
            };
            cur = t;
        }
        let _ = start;
        self.set_pcmark();
        self.apply_operator_range(op, Key::Char('%'), count, start, cur, true);
    }

    fn execute_find(&mut self, req: FindReq, target: char) {
        self.last_find = Some((req.kind, target));
        let forward = matches!(req.kind, 'f' | 't');
        let Some(landed) = self.find_target(req.start, req.kind, target, req.count) else {
            self.beep = true;
            if req.op.is_none() {
                self.status = format!("pattern not found: {target}");
            }
            return;
        };
        match req.op {
            None => {
                self.cursor_row = landed.row;
                self.cursor_col = landed.col;
                self.set_curswant = true;
            }
            Some(op) => {
                let (end, inclusive) = if forward {
                    (landed, true)
                } else {
                    (landed, false)
                };
                self.set_curswant = true;
                self.apply_operator_range(op, Key::Char(req.kind), req.count, req.start, end, inclusive);
                match op {
                    Operator::Delete => {
                        self.last_change = Some(Recorded::OpFind {
                            op,
                            kind: req.kind,
                            target,
                            count: req.count,
                        });
                    }
                    Operator::Change => {
                        self.pending_change_find = Some((req.kind, target, req.count));
                    }
                    Operator::ToggleCase
                    | Operator::Upper
                    | Operator::Lower
                    | Operator::Indent
                    | Operator::Dedent => {
                        self.last_change = Some(Recorded::OpFind {
                            op,
                            kind: req.kind,
                            target,
                            count: req.count,
                        });
                    }
                    Operator::Yank => {}
                }
            }
        }
    }

    fn apply_line_adjustments(&mut self, adjustments: &[LineAdjust]) {
        for adj in adjustments {
            for pos in self.marks.values_mut() {
                pos.row = adj.adjust(pos.row);
            }
            if let Some(pos) = &mut self.last_jump {
                pos.row = adj.adjust(pos.row);
            }
            if let Some(pos) = &mut self.pcmark_prev {
                pos.row = adj.adjust(pos.row);
            }
            for pos in &mut self.jumplist {
                pos.row = adj.adjust(pos.row);
            }
            if let Some(pos) = &mut self.visual_start {
                pos.row = adj.adjust(pos.row);
            }
            if let Some(pos) = &mut self.visual_end {
                pos.row = adj.adjust(pos.row);
            }
        }
    }

    fn sync_adjustments(&mut self) {
        let adjustments = self.buffer.take_adjustments();
        if !adjustments.is_empty() {
            self.apply_line_adjustments(&adjustments);
        }
    }

    fn set_pcmark(&mut self) {
        self.sync_adjustments();
        let cur = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        self.pcmark_prev = self.last_jump;
        self.last_jump = Some(cur);
        if self.jumplist.len() >= 100 {
            self.jumplist.remove(0);
        }
        self.jumplist.push(cur);
        self.jumplist_idx = self.jumplist.len();
    }

    fn check_pcmark(&mut self) {
        if let Some(prev) = self.pcmark_prev.take()
            && let Some(pc) = self.last_jump
            && pc
                == (Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                })
        {
            self.last_jump = Some(prev);
        }
    }

    fn cleanup_jumplist(&mut self) {
        let mut to = 0usize;
        let len = self.jumplist.len();
        for from in 0..len {
            if self.jumplist_idx == from {
                self.jumplist_idx = to;
            }
            let dup = (from + 1..len).any(|i| self.jumplist[i].row == self.jumplist[from].row);
            if dup {
                continue;
            }
            if to != from {
                self.jumplist[to] = self.jumplist[from];
            }
            to += 1;
        }
        if self.jumplist_idx == len {
            self.jumplist_idx = to;
        }
        self.jumplist.truncate(to);
        if self.jumplist_idx == self.jumplist.len()
            && !self.jumplist.is_empty()
            && self.jumplist[self.jumplist.len() - 1].row == self.cursor_row
        {
            self.jumplist.pop();
            self.jumplist_idx -= 1;
        }
    }

    fn get_jumplist(&mut self, count: isize) -> Option<Pos> {
        self.cleanup_jumplist();
        if self.jumplist.is_empty() {
            return None;
        }
        let target = self.jumplist_idx as isize + count;
        if target < 0 || target >= self.jumplist.len() as isize {
            return None;
        }
        if self.jumplist_idx == self.jumplist.len() {
            self.set_pcmark();
            self.jumplist_idx -= 1;
            let target = self.jumplist_idx as isize + count;
            if target < 0 {
                return None;
            }
        }
        self.jumplist_idx = (self.jumplist_idx as isize + count) as usize;
        Some(self.jumplist[self.jumplist_idx])
    }

    fn jump_list(&mut self, count: isize) {
        self.sync_adjustments();
        let Some(target) = self.get_jumplist(count) else {
            self.beep = true;
            return;
        };
        let last = self.buffer.line_count().saturating_sub(1);
        let row = target.row.min(last);
        let len = self.line_len_at(row);
        let col = if len == 0 {
            0
        } else {
            target.col.min(len - 1)
        };
        self.cursor_row = row;
        self.cursor_col = col;
        self.clamp_cursor_col();
        self.set_curswant = true;
    }

    fn resolve_mark(&mut self, ch: char) -> Option<Pos> {
        self.sync_adjustments();
        if ch.is_ascii_alphabetic() {
            self.marks.get(&ch).copied()
        } else if matches!(ch, '\'' | '`') {
            self.last_jump
        } else if ch == '[' {
            self.op_start
        } else if ch == ']' {
            self.op_end
        } else if matches!(ch, '<' | '>') {
            self.resolve_visual_mark(ch)
        } else {
            None
        }
    }

    fn resolve_visual_mark(&self, ch: char) -> Option<Pos> {
        let start = self.visual_start?;
        let end = self.visual_end?;
        let (lo, hi) = order(start, end);
        if self.visual_mode == Some('V') {
            if ch == '<' {
                Some(Pos { row: lo.row, col: 0 })
            } else {
                Some(Pos {
                    row: hi.row,
                    col: MAXCOL,
                })
            }
        } else if ch == '<' {
            Some(lo)
        } else {
            Some(hi)
        }
    }

    fn set_op_marks(&mut self, start: Pos, end: Pos) {
        self.op_start = Some(start);
        self.op_end = Some(end);
    }

    fn dec_mark_pos(&self, pos: Pos) -> Pos {
        if pos.col == MAXCOL {
            return Pos {
                row: pos.row,
                col: self.line_len_at(pos.row).saturating_sub(1),
            };
        }
        if pos.col > 0 {
            Pos {
                row: pos.row,
                col: pos.col - 1,
            }
        } else if pos.row > 0 {
            let row = pos.row - 1;
            Pos {
                row,
                col: self.line_len_at(row),
            }
        } else {
            pos
        }
    }

    fn decl_mark_pos(&self, pos: Pos) -> Pos {
        let moved = pos.col == 0 && pos.row > 0;
        let p = self.dec_mark_pos(pos);
        if moved && p.col > 0 {
            self.dec_mark_pos(p)
        } else {
            p
        }
    }

    fn op_marks_after_change(&mut self, old: &[String], new: &[String]) {
        let mut prefix = 0;
        while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix < old.len() - prefix
            && suffix < new.len() - prefix
            && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let oldsize = old.len() - prefix - suffix;
        let newsize = new.len() - prefix - suffix;
        let top = prefix;
        let mut start = old.len() as isize;
        let mut end = 0isize;
        if oldsize != newsize {
            let boundary = (top + oldsize) as isize;
            let delta = newsize as isize - oldsize as isize;
            if start > boundary {
                start += delta;
            }
            if end > boundary {
                end += delta;
            }
        }
        start = start.min((top + 1) as isize);
        if newsize == 0 && (top + 1) as isize > end {
            end = (top + 1) as isize;
        } else if (top + newsize) as isize > end {
            end = (top + newsize) as isize;
        }
        let target_len = new.len() as isize;
        start = start.min(target_len).max(1);
        end = end.min(target_len).max(1);
        self.op_start = Some(Pos {
            row: (start - 1) as usize,
            col: 0,
        });
        self.op_end = Some(Pos {
            row: (end - 1) as usize,
            col: 0,
        });
    }

    fn set_visual_marks(&mut self, start: Pos, end: Pos, mode: char) {
        self.visual_start = Some(start);
        self.visual_end = Some(end);
        self.visual_mode = Some(mode);
    }

    fn apply_visual_marks_opt(&mut self, visual: Option<VisualMarks>) {
        match visual {
            Some(v) => self.set_visual_marks(v.start, v.end, v.mode),
            None => {
                self.visual_start = None;
                self.visual_end = None;
                self.visual_mode = None;
            }
        }
    }

    fn visual_marks(&self) -> Option<VisualMarks> {
        Some(VisualMarks {
            start: self.visual_start?,
            end: self.visual_end?,
            mode: self.visual_mode?,
        })
    }

    fn snapshot(&mut self) {
        let visual = self.visual_marks();
        self.history.snapshot(
            &self.buffer,
            self.cursor_row,
            self.cursor_col,
            &self.marks,
            visual,
        );
    }

    fn save_visual_marks(&mut self) {
        let Some(anchor) = self.visual_anchor else {
            return;
        };
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let mode = match self.mode {
            Mode::Visual => 'v',
            Mode::VisualLine => 'V',
            Mode::VisualBlock => '\x16',
            _ => return,
        };
        self.set_visual_marks(anchor, cursor, mode);
    }

    fn adjust_join_cols(&mut self, joined_row: usize, target_row: usize, col_amount: isize, spaces_removed: isize) {
        let adjust = |pos: &mut Pos| {
            if pos.row == joined_row {
                pos.row = target_row;
                let col = pos.col as isize;
                if col_amount < 0 && col <= -col_amount {
                    pos.col = 0;
                } else if col < spaces_removed {
                    pos.col = (col_amount + spaces_removed).max(0) as usize;
                } else {
                    pos.col = (col + col_amount).max(0) as usize;
                }
            }
        };
        for pos in self.marks.values_mut() {
            adjust(pos);
        }
        if let Some(pos) = &mut self.last_jump {
            adjust(pos);
        }
        if let Some(pos) = &mut self.pcmark_prev {
            adjust(pos);
        }
        for pos in &mut self.jumplist {
            adjust(pos);
        }
        if let Some(pos) = &mut self.visual_start {
            adjust(pos);
        }
        if let Some(pos) = &mut self.visual_end {
            adjust(pos);
        }
    }

    fn adjust_join_rows_cols(&mut self, first_row: usize, last_row: usize, target_row: usize, col_amount: isize) {
        let adjust = |pos: &mut Pos| {
            if pos.row >= first_row && pos.row <= last_row {
                pos.row = target_row;
                pos.col = (pos.col as isize + col_amount).max(0) as usize;
            }
        };
        for pos in self.marks.values_mut() {
            adjust(pos);
        }
        if let Some(pos) = &mut self.last_jump {
            adjust(pos);
        }
        if let Some(pos) = &mut self.pcmark_prev {
            adjust(pos);
        }
        for pos in &mut self.jumplist {
            adjust(pos);
        }
        if let Some(pos) = &mut self.visual_start {
            adjust(pos);
        }
        if let Some(pos) = &mut self.visual_end {
            adjust(pos);
        }
    }

    fn jump_to_mark(&mut self, ch: char, linewise: bool) {
        let Some(target) = self.resolve_mark(ch) else {
            self.beep = true;
            return;
        };
        self.set_pcmark();
        let last = self.buffer.line_count().saturating_sub(1);
        let row = target.row.min(last);
        let col = if linewise {
            self.first_non_blank_at(row)
        } else {
            target.col.min(self.line_len_at(row).saturating_sub(1))
        };
        self.cursor_row = row;
        self.cursor_col = col;
        self.clamp_cursor_col();
        self.set_curswant = true;
    }

    fn execute_mark_op(&mut self, req: MarkOpReq, ch: char) {
        let Some(target) = self.resolve_mark(ch) else {
            self.beep = true;
            return;
        };
        self.set_pcmark();
        let last = self.buffer.line_count().saturating_sub(1);
        let row = target.row.min(last);
        if req.linewise {
            let dest = Pos {
                row,
                col: self.first_non_blank_at(row),
            };
            let from = req.start.row.min(row);
            let to = req.start.row.max(row);
            let lines = to - from + 1;
            if req.op == Operator::Yank {
                let start = req.start.min(dest);
                self.cursor_row = start.row;
                self.cursor_col = start.col;
                self.clamp_cursor_col();
            }
            self.apply_linewise(req.op, from, lines, req.old_col, req.start.min(dest));
        } else {
            let col = target.col.min(self.line_len_at(row).saturating_sub(1));
            let end = Pos { row, col };
            self.apply_operator_range(
                req.op,
                Key::Char('`'),
                req.count,
                req.start,
                end,
                false,
            );
        }
        match req.op {
            Operator::Yank => {}
            Operator::Change => {
                self.pending_change_key = None;
                self.pending_change_mark = true;
            }
            _ => {
                self.last_change = Some(Recorded::OpMark);
            }
        }
    }

    fn repeat_find(&mut self, reverse: bool, count: usize) {
        let Some((kind, target)) = self.last_find else {
            self.status = "no previous search".to_string();
            return;
        };
        let flipped = match (kind, reverse) {
            ('f', false) | ('F', true) => 'f',
            ('f', true) | ('F', false) => 'F',
            ('t', false) | ('T', true) => 't',
            ('t', true) | ('T', false) => 'T',
            _ => kind,
        };
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        if let Some(landed) = self.find_target(start, flipped, target, count) {
            self.cursor_row = landed.row;
            self.cursor_col = landed.col;
            self.set_curswant = true;
        } else {
            self.beep = true;
            self.status = format!("pattern not found: {target}");
        }
    }

    fn find_target(&self, start: Pos, kind: char, target: char, count: usize) -> Option<Pos> {
        let line: Vec<char> = self.buffer.line(start.row).chars().collect();
        let len = line.len();
        match kind {
            'f' => {
                let mut col = start.col;
                for _ in 0..count {
                    let mut found = None;
                    let mut c = col + 1;
                    while c < len {
                        if line[c] == target {
                            found = Some(c);
                            break;
                        }
                        c += 1;
                    }
                    col = found?;
                }
                Some(Pos { row: start.row, col })
            }
            't' => {
                let mut col = start.col;
                for _ in 0..count {
                    let mut found = None;
                    let mut c = col + 1;
                    while c < len {
                        if line[c] == target {
                            found = Some(c);
                            break;
                        }
                        c += 1;
                    }
                    col = found?;
                }
                Some(Pos { row: start.row, col: col.saturating_sub(1).max(start.col.min(col)) })
            }
            'F' => {
                let mut col = start.col;
                for _ in 0..count {
                    let mut found = None;
                    let mut c = col;
                    while c > 0 {
                        c -= 1;
                        if line[c] == target {
                            found = Some(c);
                            break;
                        }
                    }
                    col = found?;
                }
                Some(Pos { row: start.row, col })
            }
            'T' => {
                let mut col = start.col;
                for _ in 0..count {
                    let mut found = None;
                    let mut c = col;
                    while c > 0 {
                        c -= 1;
                        if line[c] == target {
                            found = Some(c);
                            break;
                        }
                    }
                    col = found?;
                }
                Some(Pos { row: start.row, col: (col + 1).min(len) })
            }
            _ => None,
        }
    }

    fn apply_operator_range(
        &mut self,
        op: Operator,
        key: Key,
        count: usize,
        start: Pos,
        mut end: Pos,
        mut inclusive: bool,
    ) {
        let old_col = self.curswant;
        let is_shift = matches!(op, Operator::Indent | Operator::Dedent);
        if !inclusive
            && start == end
            && matches!(op, Operator::Delete | Operator::Yank | Operator::Change)
        {
            match op {
                Operator::Change => {
                    self.snapshot();
                    self.cursor_row = start.row;
                    self.cursor_col = start.col;
                    self.insert_start = Some(Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    });
                    self.insert_block_end = None;
                    self.block_insert_extend = false;
                    self.mode = Mode::Insert;
                    self.autoindent = false;
                    self.insert_keys = Some(Vec::new());
                    self.record_op(op, key, count);
                }
                Operator::Yank => {
                    self.store_register(Register::Charwise(String::new()));
                    self.status = "yanked".to_string();
                }
                _ => {}
            }
            return;
        }
        let end_len = self.line_len_at(end.row);
        if end > start && end.col == end_len && end.col > 0 {
            end.col -= 1;
            inclusive = true;
        }
        let forward = end >= start;
        let (lo, hi) = if forward { (start, end) } else { (end, start) };
        let mut hi = hi;
        if !inclusive && hi != lo {
            if hi.col == 0 && hi.row > lo.row {
                hi.row -= 1;
                if self.in_indent(lo) {
                    self.apply_linewise(op, lo.row, hi.row - lo.row + 1, old_col, lo);
                    self.record_op(op, key, count);
                    return;
                }
                hi.col = self.line_len_at(hi.row).saturating_sub(1);
                inclusive = true;
            } else if hi.col > 0 {
                hi.col -= 1;
            } else if forward {
                return;
            }
        }
        if hi < lo {
            return;
        }
        if is_shift {
            let target = if matches!(key, Key::Char('$') | Key::End) {
                MAXCOL
            } else {
                old_col
            };
            self.apply_linewise(op, lo.row, hi.row - lo.row + 1, target, lo);
            self.record_op(op, key, count);
            return;
        }
        if op == Operator::Delete && lo.row != hi.row {
            let chars: Vec<char> = self.buffer.line(hi.row).chars().collect();
            let mut col = hi.col + usize::from(inclusive);
            while col < chars.len() && chars[col].is_whitespace() {
                col += 1;
            }
            if col >= chars.len() && self.in_indent(lo) {
                self.apply_linewise(op, lo.row, hi.row - lo.row + 1, old_col, lo);
                self.record_op(op, key, count);
                return;
            }
        }
        self.apply_charwise(op, lo, hi, old_col, true);
        self.record_op(op, key, count);
    }

    fn record_op(&mut self, op: Operator, key: Key, count: usize) {
        match op {
            Operator::Yank => {}
            Operator::Change => self.pending_change_key = Some((key, count)),
            Operator::Delete
            | Operator::ToggleCase
            | Operator::Upper
            | Operator::Lower
            | Operator::Indent
            | Operator::Dedent => {
                self.last_change = Some(Recorded::OpMotion { op, key, count });
            }
        }
    }

    fn execute_text_obj(&mut self, req: TextObjReq, obj: char) {
        let cur = Pos { row: req.start_row, col: req.start_col };
        let Some((lo, hi, linewise, inclusive_end)) =
            self.text_obj_range(cur, None, obj, req.around, req.count).range
        else {
            return;
        };
        let target = self.curswant;
        if linewise {
            if matches!(req.op, Operator::ToggleCase | Operator::Upper | Operator::Lower) {
                self.cursor_row = lo.row;
                self.cursor_col = 0;
            }
            self.apply_linewise(req.op, lo.row, hi.row - lo.row + 1, target, lo);
            self.record_text_obj(req, obj);
            return;
        }
        self.apply_charwise(req.op, lo, hi, target, inclusive_end);
        self.record_text_obj(req, obj);
    }

    fn record_text_obj(&mut self, req: TextObjReq, obj: char) {
        match req.op {
            Operator::Delete
            | Operator::ToggleCase
            | Operator::Upper
            | Operator::Lower
            | Operator::Indent
            | Operator::Dedent => {
                self.last_change = Some(Recorded::TextObj {
                    op: req.op,
                    obj,
                    around: req.around,
                    count: req.count,
                });
            }
            Operator::Change => {
                self.pending_text_obj = Some((obj, req.around, req.count));
            }
            Operator::Yank => {}
        }
    }

    fn text_obj_range(
        &self,
        cur: Pos,
        anchor: Option<Pos>,
        obj: char,
        around: bool,
        count: usize,
    ) -> TextObjOutcome {
        let wrapped = |r: Option<(Pos, Pos, bool)>| match r {
            Some((lo, hi, linewise)) => TextObjOutcome {
                range: Some((lo, hi, linewise, true)),
                anchor: Some(lo),
                cursor: hi,
            },
            None => TextObjOutcome { range: None, anchor: None, cursor: cur },
        };
        match obj {
            'w' => self.word_text_obj(cur, anchor, around, false, count),
            'W' => self.word_text_obj(cur, anchor, around, true, count),
            '"' => wrapped(self.quote_text_obj(cur, '"', around)),
            '\'' => wrapped(self.quote_text_obj(cur, '\'', around)),
            '`' => wrapped(self.quote_text_obj(cur, '`', around)),
            '(' | ')' | 'b' => wrapped(self.bracket_text_obj(cur, '(', ')', around)),
            '[' | ']' => wrapped(self.bracket_text_obj(cur, '[', ']', around)),
            '{' | '}' | 'B' => wrapped(self.bracket_text_obj(cur, '{', '}', around)),
            '<' | '>' => wrapped(self.bracket_text_obj(cur, '<', '>', around)),
            'p' => wrapped(self.paragraph_text_obj(cur, around, count)),
            _ => TextObjOutcome { range: None, anchor: None, cursor: cur },
        }
    }

    fn word_text_obj(
        &self,
        cur: Pos,
        anchor: Option<Pos>,
        around: bool,
        big: bool,
        count: usize,
    ) -> TextObjOutcome {
        let mut pos = cur;
        let mut inclusive = true;
        let mut include_white = false;
        let cls_at = |p: Pos| self.char_class(p, big);
        let mut start_pos: Option<Pos> = None;
        let mut remaining = count;
        let initial = match anchor {
            None => true,
            Some(a) => a == cur,
        };
        if initial {
            let sclass = cls_at(pos);
            loop {
                if pos.col == 0 {
                    break;
                }
                self.dec_raw(&mut pos);
                if cls_at(pos) != sclass {
                    self.inc_raw(&mut pos);
                    break;
                }
            }
            let sp = pos;
            if (cls_at(pos) == 0) == around {
                if !self.end_word_raw(&mut pos, 1, big, true, true) {
                    return TextObjOutcome { range: None, anchor: None, cursor: pos };
                }
            } else {
                self.fwd_word_raw(&mut pos, 1, big, true);
                if pos.col == 0 {
                    self.decl_raw(&mut pos);
                } else {
                    self.oneleft_raw(&mut pos);
                }
                if around {
                    include_white = true;
                }
            }
            start_pos = Some(sp);
            remaining = remaining.saturating_sub(1);
        }
        let visual_start = start_pos.or(anchor);
        while remaining > 0 {
            inclusive = true;
            if let Some(vs) = visual_start
                && pos < vs
            {
                if self.decl_raw(&mut pos) == -1 {
                    return TextObjOutcome { range: None, anchor: start_pos, cursor: pos };
                }
                if around != (cls_at(pos) != 0) {
                    if !self.bck_word_raw(&mut pos, 1, big, true) {
                        return TextObjOutcome { range: None, anchor: start_pos, cursor: pos };
                    }
                } else {
                    if !self.bckend_word_raw(&mut pos, 1, big, true) {
                        return TextObjOutcome { range: None, anchor: start_pos, cursor: pos };
                    }
                    self.incl_raw(&mut pos);
                }
            } else {
                if self.incl_raw(&mut pos) == -1 {
                    return TextObjOutcome { range: None, anchor: start_pos, cursor: pos };
                }
                if around != (cls_at(pos) == 0) {
                    if !self.fwd_word_raw(&mut pos, 1, big, true) && remaining > 1 {
                        return TextObjOutcome { range: None, anchor: start_pos, cursor: pos };
                    }
                    if !self.oneleft_raw(&mut pos) {
                        inclusive = false;
                    }
                } else if !self.end_word_raw(&mut pos, 1, big, true, true) {
                    return TextObjOutcome { range: None, anchor: start_pos, cursor: pos };
                }
            }
            remaining -= 1;
        }
        if include_white && (cls_at(pos) != 0 || (pos.col == 0 && !inclusive)) {
            let saved = pos;
            let mut sp = start_pos.unwrap_or(saved);
            pos = sp;
            if self.oneleft_raw(&mut pos) {
                let sc = cls_at(pos);
                loop {
                    if pos.col == 0 {
                        break;
                    }
                    self.dec_raw(&mut pos);
                    if cls_at(pos) != sc {
                        self.inc_raw(&mut pos);
                        break;
                    }
                }
                if cls_at(pos) == 0 && pos.col > 0 {
                    sp = pos;
                }
            }
            start_pos = Some(sp);
            pos = saved;
        }
        let lo = start_pos.or(anchor).unwrap_or(pos);
        TextObjOutcome {
            range: Some((lo, pos, false, inclusive)),
            anchor: Some(lo),
            cursor: pos,
        }
    }

    fn quote_text_obj(&self, cur: Pos, quote: char, around: bool) -> Option<(Pos, Pos, bool)> {
        let line: Vec<char> = self.buffer.line(cur.row).chars().collect();
        let positions: Vec<usize> = line
            .iter()
            .enumerate()
            .filter(|&(_, &c)| c == quote)
            .map(|(i, _)| i)
            .collect();
        if positions.is_empty() {
            return None;
        }
        let open = positions.iter().rev().copied().find(|&p| p <= cur.col);
        let close = positions.iter().copied().find(|&p| p >= cur.col);
        let (open, close, needs_newline) = match (open, close) {
            (Some(o), Some(c)) if o == c => {
                let next = positions.iter().copied().find(|&p| p > c)?;
                (c, next, !around)
            }
            (Some(o), Some(c)) if o < c => (o, c, false),
            (_, Some(c)) => {
                let o = c;
                let nx = positions.iter().copied().find(|&p| p > o)?;
                (o, nx, !around)
            }
            (Some(o), None) => {
                let prev = positions.iter().rev().copied().find(|&p| p < o)?;
                (prev, o, !around)
            }
            _ => return None,
        };
        let _ = needs_newline;
        if around {
            let mut e = close;
            while e + 1 < line.len() && line[e + 1].is_whitespace() {
                e += 1;
            }
            let mut s = open;
            if e == close {
                while s > 0 && line[s - 1].is_whitespace() {
                    s -= 1;
                }
            }
            return Some((Pos { row: cur.row, col: s }, Pos { row: cur.row, col: e }, false));
        }
        let (lo, hi) = (open + 1, close.saturating_sub(1));
        if hi < lo {
            return Some((Pos { row: cur.row, col: open }, Pos { row: cur.row, col: open }, false));
        }
        Some((Pos { row: cur.row, col: lo }, Pos { row: cur.row, col: hi }, false))
    }

    fn bracket_text_obj(
        &self,
        cur: Pos,
        open: char,
        close: char,
        around: bool,
    ) -> Option<(Pos, Pos, bool)> {
        let mut stack: Vec<Pos> = Vec::new();
        let mut best: Option<(Pos, Pos)> = None;
        for row in 0..self.buffer.line_count() {
            let chars: Vec<char> = self.buffer.line(row).chars().collect();
            for (i, &ch) in chars.iter().enumerate() {
                let pos = Pos { row, col: i };
                if ch == open {
                    stack.push(pos);
                } else if ch == close
                    && let Some(o) = stack.pop()
                {
                    if o <= cur && cur <= pos {
                        let better = match best {
                            None => true,
                            Some((bo, _)) => o >= bo,
                        };
                        if better {
                            best = Some((o, pos));
                        }
                    }
                }
            }
        }
        let (o, c) = best?;
        if around {
            Some((o, c, false))
        } else if c > o {
            let lo = match self.inc_cross(o) {
                Some(p) => p,
                None => return None,
            };
            let hi = match self.dec_cross(c) {
                Some(p) => p,
                None => return None,
            };
            if hi < lo {
                return Some((lo, lo, false));
            }
            Some((lo, hi, false))
        } else {
            None
        }
    }

    fn inc_cross(&self, pos: Pos) -> Option<Pos> {
        if pos.col + 1 < self.line_len_at(pos.row) {
            Some(Pos { row: pos.row, col: pos.col + 1 })
        } else if pos.row + 1 < self.buffer.line_count() {
            Some(Pos { row: pos.row + 1, col: 0 })
        } else {
            None
        }
    }

    fn dec_cross(&self, pos: Pos) -> Option<Pos> {
        if pos.col > 0 {
            Some(Pos { row: pos.row, col: pos.col - 1 })
        } else if pos.row > 0 {
            Some(Pos { row: pos.row - 1, col: self.line_len_at(pos.row - 1).saturating_sub(1) })
        } else {
            None
        }
    }

    fn paragraph_text_obj(&self, cur: Pos, around: bool, count: usize) -> Option<(Pos, Pos, bool)> {
        let is_blank = |row: usize| self.line_len_at(row) == 0;
        if is_blank(cur.row) && !around {
            return None;
        }
        let mut start = cur.row;
        while start > 0 && !is_blank(start - 1) && !is_blank(start) {
            start -= 1;
        }
        let mut end = cur.row;
        while end + 1 < self.buffer.line_count() && !is_blank(end + 1) && !is_blank(end) {
            end += 1;
        }
        for _ in 1..count {
            if end + 1 < self.buffer.line_count() {
                let mut n = end + 1;
                while n < self.buffer.line_count() && is_blank(n) {
                    n += 1;
                }
                while n < self.buffer.line_count() && !is_blank(n) {
                    end = n;
                    n += 1;
                }
            }
        }
        if around {
            let mut e = end;
            while e + 1 < self.buffer.line_count() && is_blank(e + 1) {
                e += 1;
            }
            end = e;
        }
        Some((Pos { row: start, col: 0 }, Pos { row: end, col: 0 }, true))
    }

    fn match_pair_pos(&self, cur: Pos) -> Option<Pos> {
        let chars: Vec<char> = self.buffer.line(cur.row).chars().collect();
        if chars.is_empty() {
            return None;
        }
        let here = chars.get(cur.col).copied().unwrap_or('\0');
        let (open, close, forward) = match here {
            '(' => ('(', ')', true),
            '[' => ('[', ']', true),
            '{' => ('{', '}', true),
            '<' => ('<', '>', true),
            ')' => ('(', ')', false),
            ']' => ('[', ']', false),
            '}' => ('{', '}', false),
            '>' => ('<', '>', false),
            _ => {
                let mut found = None;
                let mut c = cur.col;
                while c < chars.len() {
                    if "()[]{}<>".contains(chars[c]) {
                        found = Some(c);
                        break;
                    }
                    c += 1;
                }
                let c = found?;
                let ch = chars[c];
                let pair = match ch {
                    '(' => ('(', ')', true),
                    '[' => ('[', ']', true),
                    '{' => ('{', '}', true),
                    '<' => ('<', '>', true),
                    _ => return None,
                };
                return self.scan_pair(Pos { row: cur.row, col: c }, pair.0, pair.1, pair.2);
            }
        };
        self.scan_pair(cur, open, close, forward)
    }

    fn scan_pair(&self, from: Pos, open: char, close: char, forward: bool) -> Option<Pos> {
        let mut stack = 0i32;
        let mut pos = from;
        loop {
            if pos != from {
                let ch = self.char_at(pos);
                if forward {
                    if ch == open {
                        stack += 1;
                    } else if ch == close {
                        if stack == 0 {
                            return Some(pos);
                        }
                        stack -= 1;
                    }
                } else if ch == close {
                    stack += 1;
                } else if ch == open {
                    if stack == 0 {
                        return Some(pos);
                    }
                    stack -= 1;
                }
            }
            pos = if forward { self.inc_pos(pos)? } else { self.dec_pos(pos)? };
        }
    }

    fn match_pairs(&mut self, target: char, count: usize) {
        let mut cur = Pos { row: self.cursor_row, col: self.cursor_col };
        let mut found = false;
        for _ in 0..count {
            let Some(t) = self.match_pair_pos(cur) else {
                self.beep = true;
                return;
            };
            found = true;
            cur = t;
            if self.char_at(cur) == target {
                break;
            }
        }
        if found {
            self.set_pcmark();
            self.cursor_row = cur.row;
            self.cursor_col = cur.col;
            self.set_curswant = true;
        }
    }

    fn operator_motion(
        &mut self,
        key: Key,
        count: usize,
        start: Pos,
        op: Operator,
    ) -> Option<(Pos, bool)> {
        match key {
            Key::Char('h') | Key::Left => {
                let max = start.col;
                let steps = count.min(max);
                Some((Pos { row: start.row, col: start.col - steps }, false))
            }
            Key::Char('l') | Key::Right | Key::Char(' ') | Key::Char('s') => {
                let len = self.line_len_at(start.row);
                let target = (start.col + count).min(len);
                Some((Pos { row: start.row, col: target }, false))
            }
            Key::Char('0') | Key::Home => Some((Pos { row: start.row, col: 0 }, false)),
            Key::Char('$') | Key::End => {
                self.curswant = MAXCOL;
                self.set_curswant = false;
                let last = self.buffer.line_count().saturating_sub(1);
                if count > 1 && start.row >= last {
                    self.beep = true;
                    return None;
                }
                let row = (start.row + count - 1).min(last);
                let len = self.line_len_at(row);
                Some((Pos { row, col: len.saturating_sub(1) }, true))
            }
            Key::Char('w') | Key::Char('W') => {
                let big = key == Key::Char('W');
                if op == Operator::Change && !self.is_blank_at(start) {
                    let end = self.word_end_pos(start, count, true, big);
                    let (pos, _) = self.adjust_cursor(start, end);
                    Some((pos, true))
                } else {
                    let end = self.word_forward_pos(start, count, big, true);
                    Some(self.adjust_cursor(start, end))
                }
            }
            Key::Char('b') | Key::Char('B') => {
                let end = self.word_backward_pos(start, count, key == Key::Char('B'));
                Some((end, false))
            }
            Key::Char('e') | Key::Char('E') => {
                let end = self.word_end_pos(start, count, false, key == Key::Char('E'));
                let (pos, _) = self.adjust_cursor(start, end);
                Some((pos, true))
            }
            _ => None,
        }
    }

    fn line_len_at(&self, row: usize) -> usize {
        self.buffer.line(row).chars().count()
    }

    fn adjust_cursor(&self, start: Pos, end: Pos) -> (Pos, bool) {
        if end > start && end.col >= self.line_len_at(end.row) && end.col > 0 {
            (Pos { row: end.row, col: end.col - 1 }, true)
        } else {
            (end, false)
        }
    }

    fn in_indent(&self, pos: Pos) -> bool {
        let line = self.buffer.line(pos.row);
        line.chars()
            .position(|ch| !ch.is_whitespace())
            .map(|first| pos.col <= first)
            .unwrap_or(true)
    }

    fn is_blank_at(&self, pos: Pos) -> bool {
        self.buffer
            .line(pos.row)
            .chars()
            .nth(pos.col)
            .map(|ch| ch.is_whitespace())
            .unwrap_or(true)
    }

    fn char_class(&self, pos: Pos, big: bool) -> u8 {
        match self.buffer.line(pos.row).chars().nth(pos.col) {
            None => 0,
            Some(ch) if ch.is_whitespace() => 0,
            Some(_) if big => 1,
            Some(ch) if ch.is_alphanumeric() || ch == '_' => 2,
            Some(_) => 1,
        }
    }

    fn inc_pos(&self, pos: Pos) -> Option<Pos> {
        if pos.col < self.line_len_at(pos.row) {
            Some(Pos { row: pos.row, col: pos.col + 1 })
        } else if pos.row + 1 < self.buffer.line_count() {
            Some(Pos { row: pos.row + 1, col: 0 })
        } else {
            None
        }
    }

    fn dec_pos(&self, pos: Pos) -> Option<Pos> {
        if pos.col > 0 {
            Some(Pos { row: pos.row, col: pos.col - 1 })
        } else if pos.row > 0 {
            let row = pos.row - 1;
            Some(Pos { row, col: self.line_len_at(row).saturating_sub(1).max(0) })
        } else {
            None
        }
    }

    fn inc_cursor_pos(&self, pos: Pos) -> Option<(Pos, bool)> {
        let len = self.line_len_at(pos.row);
        if pos.col < len {
            let col = pos.col + 1;
            return Some((Pos { row: pos.row, col }, col >= len));
        }
        if pos.row + 1 < self.buffer.line_count() {
            Some((Pos { row: pos.row + 1, col: 0 }, true))
        } else {
            None
        }
    }

    fn dec_cursor_pos(&self, pos: Pos) -> Option<(Pos, bool)> {
        if pos.col > 0 {
            return Some((Pos { row: pos.row, col: pos.col - 1 }, false));
        }
        if pos.row > 0 {
            let row = pos.row - 1;
            Some((Pos { row, col: self.line_len_at(row) }, true))
        } else {
            None
        }
    }

    fn inc_raw(&self, pos: &mut Pos) -> i32 {
        let len = self.line_len_at(pos.row);
        if pos.col < len {
            pos.col += 1;
            if pos.col == len { 2 } else { 0 }
        } else if pos.row + 1 < self.buffer.line_count() {
            pos.row += 1;
            pos.col = 0;
            1
        } else {
            -1
        }
    }

    fn dec_raw(&self, pos: &mut Pos) -> i32 {
        if pos.col > 0 {
            pos.col -= 1;
            0
        } else if pos.row > 0 {
            pos.row -= 1;
            pos.col = self.line_len_at(pos.row);
            1
        } else {
            -1
        }
    }

    fn incl_raw(&self, pos: &mut Pos) -> i32 {
        let mut r = self.inc_raw(pos);
        if r >= 1 && pos.col != 0 {
            r = self.inc_raw(pos);
        }
        r
    }

    fn decl_raw(&self, pos: &mut Pos) -> i32 {
        let mut r = self.dec_raw(pos);
        if r == 1 && pos.col != 0 {
            r = self.dec_raw(pos);
        }
        r
    }

    fn oneleft_raw(&self, pos: &mut Pos) -> bool {
        if pos.col == 0 {
            return false;
        }
        pos.col -= 1;
        true
    }

    fn fwd_word_raw(&self, pos: &mut Pos, count: usize, big: bool, eol: bool) -> bool {
        for k in 0..count {
            let remaining = count - k - 1;
            let sclass = self.char_class(*pos, big);
            let last_line = pos.row + 1 >= self.buffer.line_count();
            let i = self.inc_raw(pos);
            if i == -1 || (i >= 1 && last_line) {
                return false;
            }
            if i >= 1 && eol && remaining == 0 {
                return true;
            }
            if sclass != 0 {
                while self.char_class(*pos, big) == sclass {
                    let i = self.inc_raw(pos);
                    if i == -1 || (i >= 1 && eol && remaining == 0) {
                        return true;
                    }
                }
            }
            while self.char_class(*pos, big) == 0 {
                if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                    break;
                }
                let i = self.inc_raw(pos);
                if i == -1 || (i >= 1 && eol && remaining == 0) {
                    return true;
                }
            }
        }
        true
    }

    fn end_word_raw(&self, pos: &mut Pos, count: usize, big: bool, stop: bool, empty: bool) -> bool {
        let mut stop = stop;
        for _ in 0..count {
            let sclass = self.char_class(*pos, big);
            if self.inc_raw(pos) == -1 {
                return false;
            }
            if self.char_class(*pos, big) == sclass && sclass != 0 {
                while self.char_class(*pos, big) == sclass {
                    if self.inc_raw(pos) == -1 {
                        return false;
                    }
                }
            } else if !stop || sclass == 0 {
                let mut finished = false;
                while self.char_class(*pos, big) == 0 {
                    if empty && pos.col == 0 && self.line_len_at(pos.row) == 0 {
                        finished = true;
                        break;
                    }
                    if self.inc_raw(pos) == -1 {
                        return false;
                    }
                }
                if finished {
                    stop = false;
                    continue;
                }
                let cls = self.char_class(*pos, big);
                while self.char_class(*pos, big) == cls {
                    if self.inc_raw(pos) == -1 {
                        return false;
                    }
                }
            }
            self.dec_raw(pos);
            stop = false;
        }
        true
    }

    fn bck_word_raw(&self, pos: &mut Pos, count: usize, big: bool, stop: bool) -> bool {
        let mut stop = stop;
        for _ in 0..count {
            let sclass = self.char_class(*pos, big);
            if self.dec_raw(pos) == -1 {
                return false;
            }
            let mut finished = false;
            if !stop || sclass == self.char_class(*pos, big) || sclass == 0 {
                while self.char_class(*pos, big) == 0 {
                    if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                        finished = true;
                        break;
                    }
                    if self.dec_raw(pos) == -1 {
                        return true;
                    }
                }
                if !finished {
                    let cls = self.char_class(*pos, big);
                    while self.char_class(*pos, big) == cls {
                        if self.dec_raw(pos) == -1 {
                            return true;
                        }
                    }
                }
            }
            if finished {
                stop = false;
                continue;
            }
            self.inc_raw(pos);
            stop = false;
        }
        true
    }

    fn bckend_word_raw(&self, pos: &mut Pos, count: usize, big: bool, eol: bool) -> bool {
        for _ in 0..count {
            let sclass = self.char_class(*pos, big);
            let i = self.dec_raw(pos);
            if i == -1 {
                return false;
            }
            if eol && i == 1 {
                return true;
            }
            if sclass != 0 {
                while self.char_class(*pos, big) == sclass {
                    let i = self.dec_raw(pos);
                    if i == -1 || (eol && i == 1) {
                        return true;
                    }
                }
            }
            while self.char_class(*pos, big) == 0 {
                if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                    break;
                }
                let i = self.dec_raw(pos);
                if i == -1 || (eol && i == 1) {
                    return true;
                }
            }
        }
        true
    }

    fn word_forward_pos(&self, start: Pos, count: usize, big: bool, eol: bool) -> Pos {        let mut pos = start;
        for k in 0..count {
            let remaining = count - k - 1;
            let sclass = self.char_class(pos, big);
            let last_line = pos.row + 1 >= self.buffer.line_count();
            let Some((next, crossed)) = self.inc_cursor_pos(pos) else {
                return pos;
            };
            if crossed && last_line {
                return pos;
            }
            if crossed && eol && remaining == 0 {
                return next;
            }
            pos = next;
            if sclass != 0 {
                while self.char_class(pos, big) == sclass {
                    let Some((n, cr)) = self.inc_cursor_pos(pos) else {
                        return pos;
                    };
                    if cr && eol && remaining == 0 {
                        return n;
                    }
                    pos = n;
                }
            }
            while self.char_class(pos, big) == 0 {
                if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                    break;
                }
                let Some((n, cr)) = self.inc_cursor_pos(pos) else {
                    return pos;
                };
                if cr && eol && remaining == 0 {
                    return n;
                }
                pos = n;
            }
        }
        pos
    }

    fn word_backward_pos(&self, start: Pos, count: usize, big: bool) -> Pos {
        let mut pos = start;
        for _ in 0..count {
            let Some((prev, _)) = self.dec_cursor_pos(pos) else {
                return pos;
            };
            pos = prev;
            let mut skip_inc = true;
            while self.char_class(pos, big) == 0 {
                if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                    skip_inc = false;
                    break;
                }
                match self.dec_cursor_pos(pos) {
                    Some((n, _)) => pos = n,
                    None => return pos,
                }
            }
            if skip_inc {
                let cls = self.char_class(pos, big);
                loop {
                    if self.char_class(pos, big) != cls {
                        break;
                    }
                    match self.dec_cursor_pos(pos) {
                        Some((n, _)) => pos = n,
                        None => return pos,
                    }
                }
                if let Some((n, _)) = self.inc_cursor_pos(pos) {
                    pos = n;
                }
            }
        }
        pos
    }

    fn word_end_pos(&self, start: Pos, count: usize, stop: bool, big: bool) -> Pos {
        let mut pos = start;
        let mut stop = stop;
        for _ in 0..count {
            let sclass = self.char_class(pos, big);
            let Some((next, _)) = self.inc_cursor_pos(pos) else {
                return pos;
            };
            pos = next;
            if self.char_class(pos, big) == sclass && sclass != 0 {
                while self.char_class(pos, big) == sclass {
                    match self.inc_cursor_pos(pos) {
                        Some((n, _)) => pos = n,
                        None => return pos,
                    }
                }
            } else if !stop || sclass == 0 {
                while self.char_class(pos, big) == 0 {
                    match self.inc_cursor_pos(pos) {
                        Some((n, _)) => pos = n,
                        None => return pos,
                    }
                }
                let cls = self.char_class(pos, big);
                while self.char_class(pos, big) == cls {
                    match self.inc_cursor_pos(pos) {
                        Some((n, _)) => pos = n,
                        None => return pos,
                    }
                }
            }
            if let Some((p, _)) = self.dec_cursor_pos(pos) {
                pos = p;
            }
            stop = false;
        }
        pos
    }

    fn word_back_end_pos(&self, start: Pos, count: usize, big: bool) -> Pos {
        let class = |ch: char| -> u8 {
            if ch.is_whitespace() || ch == '\0' {
                0
            } else if big {
                1
            } else if ch.is_alphanumeric() || ch == '_' {
                2
            } else {
                1
            }
        };
        let cls = |p: Pos| class(self.char_at(p));
        let mut pos = start;
        for _ in 0..count {
            let sclass = cls(pos);
            let Some(mut prev) = self.dec_pos(pos) else {
                return pos;
            };
            if sclass != 0 {
                while cls(prev) == sclass {
                    match self.dec_pos(prev) {
                        Some(n) => prev = n,
                        None => {
                            pos = prev;
                            return pos;
                        }
                    }
                }
            }
            while cls(prev) == 0 {
                if prev.col == 0 && self.line_len_at(prev.row) == 0 {
                    break;
                }
                match self.dec_pos(prev) {
                    Some(n) => prev = n,
                    None => {
                        pos = prev;
                        return pos;
                    }
                }
            }
            pos = prev;
        }
        pos
    }

    fn char_at(&self, pos: Pos) -> char {
        self.buffer
            .line(pos.row)
            .chars()
            .nth(pos.col)
            .unwrap_or('\0')
    }

    fn join_lines_no_space(&mut self, count: usize) {
        if self.cursor_row + 1 >= self.buffer.line_count() {
            return;
        }
        self.snapshot();
        let row = self.cursor_row;
        let first_len = self.line_len_at(row);
        let col = self.cursor_col;
        let mut joined = count.saturating_sub(1).max(1);
        while joined > 0 && self.cursor_row + 1 < self.buffer.line_count() {
            let next = self.buffer.line(self.cursor_row + 1).to_string();
            let next = next.trim_start().to_string();
            let cur_len = self.line_len();
            self.buffer.insert_str(self.cursor_row, cur_len, &next);
            self.buffer.delete_line(self.cursor_row + 1);
            self.adjust_join_cols(
                self.cursor_row + 1,
                self.cursor_row,
                cur_len as isize,
                0,
            );
            joined -= 1;
        }
        self.cursor_col = col;
        self.clamp_cursor_col();
        self.set_op_marks(
            Pos { row, col: first_len },
            Pos {
                row,
                col: self.line_len_at(row),
            },
        );
        self.set_curswant = true;
        self.history.seal();
    }

    fn shift_lines(&mut self, indent: bool, start_row: usize, count: usize, target_vcol: usize) {
        const SHIFT: usize = 8;
        self.set_curswant = true;
        self.snapshot();
        let last = (start_row + count).min(self.buffer.line_count());
        let mut row = start_row;
        while row < last {
            self.shift_line(indent, row, SHIFT);
            row += 1;
        }
        let row = start_row.min(self.buffer.line_count().saturating_sub(1));
        self.cursor_row = row;
        self.cursor_col = self.coladvance_on_row(row, target_vcol, false);
        self.history.seal();
    }

    fn shift_line(&mut self, right: bool, row: usize, shift: usize) {
        let line = self.buffer.line_string(row);
        if line.is_empty() {
            return;
        }
        let width = indent_width(&line);
        let new_indent = if right {
            width + shift
        } else {
            width.saturating_sub(shift)
        };
        let rest: String = line
            .chars()
            .skip_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        let prefix = indent_string(new_indent);
        let new_line = format!("{prefix}{rest}");
        if new_line != line {
            self.buffer.set_line(row, new_line);
        }
    }

    fn apply_linewise(
        &mut self,
        op: Operator,
        start_row: usize,
        count: usize,
        target_vcol: usize,
        oap_start: Pos,
    ) {
        self.set_curswant = true;
        if matches!(op, Operator::Indent | Operator::Dedent) {
            self.shift_lines(op == Operator::Indent, start_row, count, target_vcol);
            let end_row = (start_row + count)
                .saturating_sub(1)
                .min(self.buffer.line_count().saturating_sub(1));
            let end_col = self.line_len_at(end_row).saturating_sub(1);
            self.set_op_marks(oap_start, Pos { row: end_row, col: end_col });
            return;
        }
        if matches!(op, Operator::ToggleCase | Operator::Upper | Operator::Lower) {
            self.snapshot();
            let last = (start_row + count).min(self.buffer.line_count());
            let mut row = start_row;
            while row < last {
                let len = self.line_len_at(row);
                if len > 0 {
                    self.case_change_range(op, Pos { row, col: 0 }, Pos { row, col: len - 1 }, true);
                }
                row += 1;
            }
            self.cursor_row = start_row.min(self.buffer.line_count().saturating_sub(1));
            let end_row = last.saturating_sub(1).max(start_row);
            let end_col = self.line_len_at(end_row).saturating_sub(1);
            self.set_op_marks(
                Pos { row: start_row, col: 0 },
                Pos { row: end_row, col: end_col },
            );
            self.history.seal();
            return;
        }
        match op {
            Operator::Yank => {
                let mut lines = Vec::with_capacity(count);
                for i in 0..count {
                    let row = start_row + i;
                    if row >= self.buffer.line_count() {
                        break;
                    }
                    lines.push(self.buffer.line(row).to_string());
                }
                self.store_register(Register::Linewise(lines));
                self.status = "yanked".to_string();
                let end_row = (start_row + count)
                    .saturating_sub(1)
                    .min(self.buffer.line_count().saturating_sub(1));
                self.set_op_marks(
                    Pos { row: start_row, col: 0 },
                    Pos { row: end_row, col: MAXCOL },
                );
            }
            Operator::Delete => {
                self.snapshot();
                self.set_op_marks(oap_start, oap_start);
                let mut removed = Vec::with_capacity(count);
                for _ in 0..count {
                    if self.buffer.line_count() <= 1 {
                        removed.push(String::new());
                        self.buffer.delete_line(start_row);
                        break;
                    }
                    removed.push(self.buffer.line(start_row).to_string());
                    self.buffer.delete_line(start_row);
                }
                self.store_register(Register::Linewise(removed));
                self.cursor_row = start_row.min(self.buffer.line_count().saturating_sub(1));
                self.clamp_cursor_col();
                self.history.seal();
            }
            Operator::Change => {
                self.snapshot();
                let prefix: String = self
                    .buffer
                    .line(start_row)
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let mut removed = Vec::with_capacity(count);
                let mut single_cleared = false;
                for _ in 0..count {
                    if self.buffer.line_count() <= 1 {
                        removed.push(self.buffer.line(start_row).to_string());
                        self.buffer.delete_line(start_row);
                        single_cleared = true;
                        break;
                    }
                    removed.push(self.buffer.line(start_row).to_string());
                    self.buffer.delete_line(start_row);
                }
                self.store_register(Register::Linewise(removed));
                if single_cleared {
                    self.buffer.set_line(start_row, prefix.clone());
                } else {
                    self.buffer.insert_lines(start_row, &[prefix.clone()]);
                }
                self.cursor_row = start_row;
                self.cursor_col = prefix.chars().count();
                self.insert_start = Some(Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                });
                self.insert_block_end = None;
                self.block_insert_extend = false;
                self.mode = Mode::Insert;
                self.autoindent = true;
                self.insert_keys = Some(Vec::new());
            }
            Operator::ToggleCase | Operator::Upper | Operator::Lower => {}
            Operator::Indent | Operator::Dedent => {}
        }
    }

    fn apply_charwise(
        &mut self,
        op: Operator,
        start: Pos,
        end: Pos,
        target_vcol: usize,
        inclusive_end: bool,
    ) {
        self.set_curswant = true;
        let (from, to) = order(start, end);
        if matches!(op, Operator::Indent | Operator::Dedent) {
            let line_count = if !inclusive_end && to.col == 0 && to.row > from.row {
                to.row - from.row
            } else {
                to.row - from.row + 1
            };
            let line_end_row = (from.row + line_count)
                .saturating_sub(1)
                .min(self.buffer.line_count().saturating_sub(1));
            self.apply_linewise(op, from.row, line_count, target_vcol, from);
            let end_col = self.line_len_at(line_end_row).saturating_sub(1);
            if let Some(end_pos) = &mut self.op_end {
                end_pos.row = line_end_row;
                end_pos.col = end_col;
            }
            return;
        }
        if matches!(op, Operator::ToggleCase | Operator::Upper | Operator::Lower) {
            self.snapshot();
            let case_end = if inclusive_end {
                to
            } else {
                self.dec_mark_pos(to)
            };
            self.case_change_range(op, from, to, inclusive_end);
            self.cursor_row = from.row;
            self.cursor_col = from.col;
            self.clamp_cursor_col();
            self.set_op_marks(from, case_end);
            self.history.seal();
            return;
        }
        let text = self.range_text(from, to, inclusive_end);
        if text.is_empty() {
            match op {
                Operator::Yank => {
                    self.store_register(Register::Charwise(String::new()));
                    self.status = "yanked".to_string();
                }
                Operator::Change => {
                    self.snapshot();
                    self.cursor_row = from.row;
                    self.cursor_col = from.col;
                    self.insert_start = Some(Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    });
                    self.insert_block_end = None;
                    self.block_insert_extend = false;
                    self.mode = Mode::Insert;
                    self.autoindent = false;
                    self.insert_keys = Some(Vec::new());
                }
                _ => {}
            }
            return;
        }

        match op {
            Operator::Yank => {
                self.store_register(Register::Charwise(text));
                self.status = "yanked".to_string();
                let end_pos = if inclusive_end {
                    to
                } else {
                    self.decl_mark_pos(to)
                };
                self.set_op_marks(from, end_pos);
            }
            Operator::Delete => {
                self.snapshot();
                self.store_register(Register::Charwise(text));
                self.set_op_marks(from, from);
                self.delete_range(from, to, inclusive_end);
                self.cursor_row = from.row;
                self.cursor_col = from.col;
                self.clamp_cursor_col();
                self.history.seal();
            }
            Operator::Change => {
                self.snapshot();
                self.store_register(Register::Charwise(text));
                self.delete_range(from, to, inclusive_end);
                self.cursor_row = from.row;
                self.cursor_col = from.col;
                self.insert_start = Some(Pos {
                    row: self.cursor_row,
                    col: self.cursor_col,
                });
                self.insert_block_end = None;
                self.block_insert_extend = false;
                self.mode = Mode::Insert;
                self.autoindent = false;
                self.insert_keys = Some(Vec::new());
            }
            Operator::ToggleCase | Operator::Upper | Operator::Lower => {}
            Operator::Indent | Operator::Dedent => {}
        }
    }

    fn range_text(&self, from: Pos, to: Pos, inclusive: bool) -> String {
        if from == to && !inclusive {
            return String::new();
        }
        if from.row == to.row {
            let chars: Vec<char> = self.buffer.line(from.row).chars().collect();
            let hi = if inclusive {
                (to.col + 1).min(chars.len())
            } else {
                to.col.min(chars.len())
            };
            if from.col >= hi {
                return String::new();
            }
            return chars[from.col..hi].iter().collect();
        }
        let mut out = String::new();
        let first: Vec<char> = self.buffer.line(from.row).chars().collect();
        let lo = from.col.min(first.len());
        out.extend(&first[lo..]);
        for row in from.row + 1..to.row {
            out.push('\n');
            out.push_str(&self.buffer.line(row).to_string());
        }
        out.push('\n');
        let last: Vec<char> = self.buffer.line(to.row).chars().collect();
        let hi = if inclusive {
            (to.col + 1).min(last.len())
        } else {
            to.col.min(last.len())
        };
        out.extend(&last[..hi]);
        out
    }

    fn delete_range(&mut self, from: Pos, to: Pos, inclusive: bool) {
        if from == to && !inclusive {
            return;
        }
        if from.row == to.row {
            let count = self.range_text(from, to, inclusive).chars().count();
            for _ in 0..count {
                self.buffer.delete_char_at(from.row, from.col);
            }
            return;
        }
        let first_len = self.buffer.line(from.row).chars().count();
        let prefix: String = self
            .buffer
            .line(from.row)
            .chars()
            .take(from.col.min(first_len))
            .collect();
        let last_chars: Vec<char> = self.buffer.line(to.row).chars().collect();
        let suffix_start = if inclusive {
            (to.col + 1).min(last_chars.len())
        } else {
            to.col.min(last_chars.len())
        };
        let suffix: String = last_chars[suffix_start..].iter().collect();
        let prefix_len = prefix.chars().count() as isize;
        self.adjust_join_rows_cols(from.row + 1, to.row, from.row, prefix_len);
        let remove_count = to.row - from.row;
        for _ in 0..remove_count {
            self.buffer.delete_line(from.row);
        }
        self.buffer.set_line(from.row, format!("{prefix}{suffix}"));
    }

    fn finish_block_insert(&mut self) {
        let Some(state) = self.block_insert_rows.take() else {
            return;
        };
        let chars: Vec<char> = self.buffer.line(state.top).chars().collect();
        let end = self.cursor_col.min(chars.len());
        if end <= state.col || state.col >= chars.len() {
            return;
        }
        let text: String = chars[state.col..end].iter().collect();
        for row in state.top + 1..=state.bottom {
            if row >= self.buffer.line_count() {
                break;
            }
            let chars: Vec<char> = self.buffer.line(row).chars().collect();
            let width = line_width(&chars);
            if state.skip_short && width < state.vcol {
                continue;
            }
            let at = coladvance_chars(&chars, state.vcol, true);
            let inserted = if state.pad && width < state.vcol {
                let pad = " ".repeat(state.vcol - width);
                format!("{pad}{text}")
            } else {
                text.clone()
            };
            self.buffer.insert_str(row, at, &inserted);
            if self.block_insert_extend {
                let len = inserted.chars().count();
                self.insert_block_end = Some(Pos {
                    row,
                    col: at + len,
                });
            }
        }
    }

    fn handle_insert(&mut self, key: Key) {
        if key == Key::Esc {
            let block_cursor = self.block_insert_rows.map(|state| state.cursor_col);
            self.finish_block_insert();
            if self.insert_repeat > 1 {
                let extra = self.insert_repeat - 1;
                let keys = self.insert_keys.clone().unwrap_or_default();
                self.insert_keys = None;
                self.insert_repeat = 1;
                for _ in 0..extra {
                    for k in &keys {
                        self.handle_insert(*k);
                    }
                }
                self.insert_keys = Some(keys);
            }
            let _ = &self.insert_entry;
            let repeat = std::mem::replace(&mut self.insert_repeat, 1);
            let entry = self.insert_entry.take().unwrap_or(Key::Char('i'));
            if self.autoindent {
                self.autoindent = false;
                let row = self.cursor_row;
                if row < self.buffer.line_count() {
                    let line: String = self.buffer.line(row).to_string();
                    if !line.is_empty() && line.chars().all(|c| c.is_whitespace()) {
                        self.buffer.set_line(row, String::new());
                    }
                }
                self.cursor_col = 0;
            }
            let insert_end = self.insert_block_end.take().unwrap_or(Pos {
                row: self.cursor_row,
                col: self.cursor_col,
            });
            if let Some(start) = self.insert_start.take() {
                self.set_op_marks(start, insert_end);
            }
            self.block_insert_extend = false;
            self.history.seal();
            self.mode = Mode::Normal;
            if let Some(col) = block_cursor {
                self.cursor_col = col;
            } else if self.cursor_col > 0 {
                self.cursor_col -= 1;
            }
            self.clamp_cursor_col();
            self.set_curswant = true;
            if let Some(mut keys) = self.pending_visual_keys.take() {
                if let Some(inserted) = self.insert_keys.take() {
                    keys.extend(inserted);
                }
                keys.push(Key::Esc);
                self.last_change = Some(Recorded::VisualKeys { keys });
            } else if let Some(keys) = self.insert_keys.take() {
                if self.pending_change_mark {
                    self.last_change = Some(Recorded::OpMark);
                } else if !keys.is_empty() {
                    self.last_change = if let Some((kind, target, count)) = self.pending_change_find.take() {
                        Some(Recorded::ChangeFind { kind, target, count, keys })
                    } else if let Some((obj, around, count)) = self.pending_text_obj.take() {
                        Some(Recorded::ChangeTextObj { obj, around, count, keys })
                    } else if let Some((key, count)) = self.pending_change_key.take() {
                        Some(Recorded::Change { key, count, keys })
                    } else {
                        Some(Recorded::Insert {
                            entry,
                            count: repeat,
                            keys,
                        })
                    };
                } else if let Some((kind, target, count)) = self.pending_change_find.take() {
                    self.last_change = Some(Recorded::ChangeFind { kind, target, count, keys });
                } else if let Some((obj, around, count)) = self.pending_text_obj.take() {
                    self.last_change = Some(Recorded::ChangeTextObj { obj, around, count, keys });
                } else if let Some((key, count)) = self.pending_change_key.take() {
                    self.last_change = Some(Recorded::Change { key, count, keys });
                }
            }
            self.pending_change_key = None;
            self.pending_change_find = None;
            self.pending_change_mark = false;
            self.pending_text_obj = None;
            return;
        }
        if let Some(keys) = self.insert_keys.as_mut() {
            keys.push(key);
        }
        match key {
            Key::Ctrl('s') => self.save(),
            Key::Ctrl('q') => self.should_quit = true,
            Key::Ctrl('u') => self.undo(),
            Key::Char(ch) => {
                self.autoindent = false;
                self.snapshot();
                self.insert_char(ch);
            }
            Key::Enter => {
                self.autoindent = false;
                self.snapshot();
                self.newline();
            }
            Key::Backspace => {
                if self.autoindent {
                    self.snapshot();
                    let row = self.cursor_row;
                    if row < self.buffer.line_count() {
                        self.buffer.set_line(row, String::new());
                    }
                    self.cursor_col = 0;
                } else {
                    self.snapshot();
                    self.backspace();
                }
            }
            Key::Delete => {
                self.snapshot();
                self.delete_forward();
            }
            Key::Left => self.move_left(),
            Key::Right => self.move_right(),
            Key::Up => self.move_up(),
            Key::Down => self.move_down(),
            Key::Home => self.cursor_col = 0,
            Key::End => self.cursor_col = self.line_len(),
            Key::Tab => {
                self.autoindent = false;
                self.snapshot();
                self.insert_char('\t');
            }
            _ => {}
        }
    }

    fn handle_command(&mut self, key: Key) {
        match key {
            Key::Esc => {
                self.mode = Mode::Normal;
                self.command_line.clear();
            }
            Key::Enter => {
                let cmd = self.command_line.trim().to_string();
                self.command_line.clear();
                self.mode = Mode::Normal;
                self.execute_command(&cmd);
            }
            Key::Backspace => {
                self.command_line.pop();
                if self.command_line.is_empty() {
                    self.mode = Mode::Normal;
                }
            }
            Key::Char(ch) => self.command_line.push(ch),
            _ => {}
        }
    }

    fn handle_search(&mut self, key: Key) {
        match key {
            Key::Esc => {
                self.mode = Mode::Normal;
                self.command_line.clear();
            }
            Key::Enter => {
                let pattern = self.command_line.trim().to_string();
                self.command_line.clear();
                self.mode = Mode::Normal;
                if pattern.is_empty() {
                    if !self.last_search.is_empty() {
                        self.search_next(self.search_backwards, 1);
                    }
                } else {
                    let rust_pattern = vim_pattern_to_rust(&pattern);
                    match regex::RegexBuilder::new(&rust_pattern).multi_line(true).build() {
                        Ok(re) => {
                            self.last_search = pattern;
                            self.search_re = Some(re);
                            self.search_highlight = true;
                            self.search_from_cursor(self.search_backwards);
                        }
                        Err(e) => self.status = format!("invalid pattern: {e}"),
                    }
                }
            }
            Key::Backspace => {
                self.command_line.pop();
                if self.command_line.is_empty() {
                    self.mode = Mode::Normal;
                }
            }
            Key::Char(ch) => self.command_line.push(ch),
            _ => {}
        }
    }

    pub fn execute_command(&mut self, cmd: &str) {
        match cmd {
            "q" => {
                if self.buffer.is_dirty() {
                    self.status = "unsaved changes (use :q! to discard)".to_string();
                } else {
                    self.should_quit = true;
                }
            }
            "q!" => self.should_quit = true,
            "w" => self.save(),
            "wq" => {
                self.save();
                if !self.buffer.is_dirty() {
                    self.should_quit = true;
                }
            }
            other if other.starts_with("w ") || other.starts_with("wq ") => {
                let (is_quit, path) = if let Some(p) = other.strip_prefix("wq ") {
                    (true, p.trim())
                } else {
                    (false, other.strip_prefix("w ").unwrap_or("").trim())
                };
                if path.is_empty() {
                    self.status = "E32: no file name".to_string();
                } else {
                    let path = self.resolve_save_path(path);
                    self.buffer.set_path(path);
                    self.save();
                    if is_quit && !self.buffer.is_dirty() {
                        self.should_quit = true;
                    }
                }
            }
            "noh" | "nohlsearch" => {
                self.search_highlight = false;
            }
            "set hlsearch" => {
                self.search_highlight = true;
            }
            "set nohlsearch" => {
                self.search_highlight = false;
            }
            "" => {}
            other => {
                let (name, args) = match other.split_once(char::is_whitespace) {
                    Some((n, a)) => (n.to_string(), a.trim().to_string()),
                    None => (other.to_string(), String::new()),
                };
                self.pending_plugin_command = Some((name, args));
            }
        }
    }

    fn replay_insert_entry(&mut self, entry: Key, count: usize) {
        match entry {
            Key::Char('a') => {
                self.insert_repeat = count;
                if self.line_len() > 0 {
                    self.cursor_col += 1;
                }
                self.enter_insert();
            }
            Key::Char('A') => {
                self.insert_repeat = count;
                self.cursor_col = self.line_len();
                self.enter_insert();
            }
            Key::Char('I') => {
                self.insert_repeat = count;
                self.cursor_col = self.first_non_blank();
                self.enter_insert();
            }
            Key::Char('o') => {
                self.insert_repeat = count;
                self.snapshot();
                self.buffer.split_line(self.cursor_row, self.line_len());
                self.cursor_row += 1;
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('O') => {
                self.insert_repeat = count;
                self.snapshot();
                self.buffer.insert_lines(self.cursor_row, &[String::new()]);
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('i') => {
                self.insert_repeat = count;
                self.enter_insert();
            }
            Key::Char('c') => {
                self.enter_insert();
            }
            _ => self.enter_insert(),
        }
    }

    fn enter_insert(&mut self) {
        self.snapshot();
        self.insert_start = Some(Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        });
        self.insert_block_end = None;
        self.block_insert_extend = false;
        self.mode = Mode::Insert;
        self.insert_keys = Some(Vec::new());
    }

    fn line_len(&self) -> usize {
        self.buffer.line(self.cursor_row).chars().count()
    }

    fn first_non_blank(&self) -> usize {
        self.first_non_blank_at(self.cursor_row)
    }

    fn first_non_blank_at(&self, row: usize) -> usize {
        let chars: Vec<char> = self.buffer.line(row).chars().collect();
        let mut col = 0usize;
        while col < chars.len() && chars[col].is_whitespace() && col + 1 < chars.len() {
            col += 1;
        }
        col
    }

    fn insert_char(&mut self, ch: char) {
        self.buffer.insert_char(self.cursor_row, self.cursor_col, ch);
        self.cursor_col += 1;
    }

    fn newline(&mut self) {
        self.buffer.split_line(self.cursor_row, self.cursor_col);
        self.cursor_row += 1;
        self.cursor_col = 0;
    }

    fn backspace(&mut self) {
        if let Some((row, col)) = self.buffer.delete_char_before(self.cursor_row, self.cursor_col) {
            self.cursor_row = row;
            self.cursor_col = col;
        }
    }

    fn delete_forward(&mut self) {
        self.buffer.delete_char_at(self.cursor_row, self.cursor_col);
        self.clamp_cursor_col();
    }

    fn replace_char(&mut self, ch: char, count: usize) {
        let len = self.line_len();
        if len == 0 {
            return;
        }
        let start_col = self.cursor_col;
        let end = (self.cursor_col + count).min(len);
        self.snapshot();
        for col in self.cursor_col..end {
            self.buffer.delete_char_at(self.cursor_row, col);
            self.buffer.insert_char(self.cursor_row, col, ch);
        }
        self.cursor_col = end.saturating_sub(1);
        self.set_op_marks(
            Pos {
                row: self.cursor_row,
                col: start_col,
            },
            Pos {
                row: self.cursor_row,
                col: self.cursor_col,
            },
        );
        self.set_curswant = true;
        self.history.seal();
    }

    fn join_lines(&mut self, count: usize) {
        if self.cursor_row + 1 >= self.buffer.line_count() {
            return;
        }
        self.snapshot();
        let row = self.cursor_row;
        let first_len = self.line_len_at(row);
        let mut joined = count.saturating_sub(1).max(1);
        let mut first = true;
        while joined > 0 && self.cursor_row + 1 < self.buffer.line_count() {
            let next_orig = self.buffer.line(self.cursor_row + 1).to_string();
            let leading_ws = next_orig
                .chars()
                .take_while(|c| c.is_whitespace())
                .count();
            let next = next_orig.trim_start().to_string();
            let cur_len = self.line_len();
            let cur_line = self.buffer.line(self.cursor_row).to_string();
            let space = cur_len > 0
                && !next.is_empty()
                && !cur_line.ends_with(' ')
                && !cur_line.ends_with('\t')
                && !next.starts_with(')');
            if space {
                self.buffer.insert_str(self.cursor_row, cur_len, " ");
            }
            self.buffer.insert_str(self.cursor_row, self.line_len(), &next);
            let spaces_added = usize::from(space);
            let col_amount = cur_len as isize + spaces_added as isize - leading_ws as isize;
            let spaces_removed = leading_ws as isize - spaces_added as isize;
            self.buffer.delete_line(self.cursor_row + 1);
            self.adjust_join_cols(
                self.cursor_row + 1,
                self.cursor_row,
                col_amount,
                spaces_removed,
            );
            if first {
                self.cursor_col = cur_len.min(self.line_len().saturating_sub(1));
                first = false;
            }
            joined -= 1;
        }
        self.set_op_marks(
            Pos { row, col: first_len },
            Pos {
                row,
                col: self.line_len_at(row),
            },
        );
        self.set_curswant = true;
        self.history.seal();
    }

    fn case_change_range(&mut self, op: Operator, from: Pos, to: Pos, inclusive: bool) {
        if from == to && !inclusive {
            return;
        }
        let mut row = from.row;
        while row <= to.row && row < self.buffer.line_count() {
            let chars: Vec<char> = self.buffer.line(row).chars().collect();
            let start_col = if row == from.row { from.col.min(chars.len()) } else { 0 };
            let end_col = if row == to.row {
                if inclusive {
                    (to.col + 1).min(chars.len())
                } else {
                    to.col.min(chars.len())
                }
            } else {
                chars.len()
            };
            let mut new_text = String::new();
            let mut consumed = 0;
            for idx in start_col..end_col {
                let ch = chars[idx];
                let converted: String = match op {
                    Operator::ToggleCase => {
                        if ch.is_uppercase() {
                            ch.to_lowercase().collect()
                        } else {
                            ch.to_uppercase().collect()
                        }
                    }
                    Operator::Upper => ch.to_uppercase().collect(),
                    Operator::Lower => ch.to_lowercase().collect(),
                    _ => ch.to_string(),
                };
                new_text.push_str(&converted);
                consumed += 1;
            }
            if consumed > 0 {
                let _ = consumed;
                self.buffer.set_line_range(row, start_col, end_col, &new_text);
            }
            row += 1;
        }
    }

    fn toggle_case(&mut self, count: usize) {
        if self.line_len() == 0 {
            return;
        }
        let start_col = self.cursor_col;
        self.snapshot();
        let mut col = self.cursor_col;
        let mut changed = false;
        for _ in 0..count {
            let Some(ch) = self.buffer.line(self.cursor_row).chars().nth(col) else {
                break;
            };
            let swapped: String = if ch.is_uppercase() {
                ch.to_lowercase().collect()
            } else {
                ch.to_uppercase().collect()
            };
            self.buffer.delete_char_at(self.cursor_row, col);
            self.buffer.insert_str(self.cursor_row, col, &swapped);
            changed = true;
            col += swapped.chars().count();
            if col >= self.line_len() {
                col = self.line_len().saturating_sub(1);
                break;
            }
        }
        self.cursor_col = col;
        if changed {
            self.set_op_marks(
                Pos {
                    row: self.cursor_row,
                    col: start_col,
                },
                Pos {
                    row: self.cursor_row,
                    col: self.cursor_col.saturating_sub(1),
                },
            );
        }
        self.set_curswant = true;
        self.history.seal();
    }

    fn delete_forward_n(&mut self, count: usize) {
        if self.cursor_col >= self.line_len() {
            return;
        }
        self.snapshot();
        let pos = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        for _ in 0..count {
            if self.cursor_col >= self.line_len() {
                break;
            }
            self.delete_forward();
        }
        self.set_op_marks(pos, pos);
        self.set_curswant = true;
        self.history.seal();
    }

    fn store_register(&mut self, reg: Register) {
        if let Some(name) = self.active_register.take() {
            if name == '"' {
                self.register = Some(reg);
                return;
            }
            let stored = if name.is_ascii_uppercase() {
                let lower = name.to_ascii_lowercase();
                let merged = match (self.named_registers.get(&lower).cloned(), reg) {
                    (Some(Register::Charwise(mut a)), Register::Charwise(b)) => {
                        a.push_str(&b);
                        Register::Charwise(a)
                    }
                    (Some(Register::Linewise(mut a)), Register::Linewise(b)) => {
                        a.extend(b);
                        Register::Linewise(a)
                    }
                    (_, other) => other,
                };
                self.named_registers.insert(lower, merged.clone());
                merged
            } else {
                self.named_registers.insert(name, reg.clone());
                reg
            };
            self.register = Some(stored);
        } else {
            self.register = Some(reg);
        }
    }

    fn read_register(&mut self) -> Option<Register> {
        match self.active_register.take() {
            Some('"') | None => self.register.clone(),
            Some(name) => self.named_registers.get(&name).cloned(),
        }
    }

    fn repeat_last_change(&mut self) {
        let Some(recorded) = self.last_change.clone() else {
            self.status = "no previous change".to_string();
            return;
        };
        match recorded {
            Recorded::OpMotion { op, key, count } => {
                self.handle_operator_key(op, key, Some(count));
            }
            Recorded::Change { key, count, keys } => {
                self.handle_operator_key(Operator::Change, key, Some(count));
                for k in keys {
                    self.handle_insert(k);
                }
                self.handle_insert(Key::Esc);
            }
            Recorded::Insert {
                entry,
                count,
                keys,
            } => {
                self.replay_insert_entry(entry, count);
                for k in keys {
                    self.handle_insert(k);
                }
                self.handle_insert(Key::Esc);
            }
            Recorded::OpFind { op, kind, target, count } => {
                let start = Pos { row: self.cursor_row, col: self.cursor_col };
                self.execute_find(
                    FindReq { kind, count, op: Some(op), start },
                    target,
                );
            }
            Recorded::ChangeFind { kind, target, count, keys } => {
                let start = Pos { row: self.cursor_row, col: self.cursor_col };
                self.execute_find(
                    FindReq { kind, count, op: Some(Operator::Change), start },
                    target,
                );
                for k in keys {
                    self.handle_insert(k);
                }
                self.handle_insert(Key::Esc);
            }
            Recorded::TextObj { op, obj, around, count } => {
                let req = TextObjReq {
                    op,
                    count,
                    around,
                    start_row: self.cursor_row,
                    start_col: self.cursor_col,
                };
                self.execute_text_obj(req, obj);
            }
            Recorded::ChangeTextObj { obj, around, count, keys } => {
                let req = TextObjReq {
                    op: Operator::Change,
                    count,
                    around,
                    start_row: self.cursor_row,
                    start_col: self.cursor_col,
                };
                self.execute_text_obj(req, obj);
                for k in keys {
                    self.handle_insert(k);
                }
                self.handle_insert(Key::Esc);
            }
            Recorded::Action { key, count, arg } => match key {
                Key::Char('x') => self.delete_forward_n(count),
                Key::Char('J') => self.join_lines(count),
                Key::Char('g') => {
                    if arg == Some('J') {
                        self.join_lines_no_space(count);
                    }
                }
                Key::Char('~') => self.toggle_case(count),
                Key::Char('r') => {
                    if let Some(ch) = arg {
                        self.replace_char(ch, count);
                    }
                }
                _ => {}
            },
            Recorded::VisualKeys { keys } => {
                for key in keys {
                    self.process_key(key);
                    if self.beep {
                        if is_visual_mode(self.mode) {
                            self.save_visual_marks();
                            self.mode = Mode::Normal;
                            self.visual_anchor = None;
                            self.visual_capture = None;
                        }
                        break;
                    }
                }
            }
            Recorded::OpMark => {}
        }
    }

    fn put(&mut self, count: usize, after: bool) {
        let Some(reg) = self.read_register() else {
            self.status = "nothing in register".to_string();
            return;
        };
        self.snapshot();
        match reg {
            Register::Linewise(lines) => {
                let mut block = Vec::with_capacity(lines.len() * count);
                for _ in 0..count {
                    block.extend(lines.iter().cloned());
                }
                let at = if after {
                    self.cursor_row + 1
                } else {
                    self.cursor_row
                };
                self.buffer.insert_lines(at, &block);
                self.cursor_row = at;
                self.cursor_col = 0;
                let last_row = (at + block.len().saturating_sub(1))
                    .min(self.buffer.line_count().saturating_sub(1));
                let last_len = self.line_len_at(last_row);
                self.set_op_marks(
                    Pos { row: at, col: 0 },
                    Pos {
                        row: last_row,
                        col: last_len.saturating_sub(1),
                    },
                );
            }
            Register::Charwise(text) => {
                let text = text.repeat(count);
                let len = self.line_len();
                let at = if after {
                    (self.cursor_col + 1).min(len)
                } else {
                    self.cursor_col
                };
                let row = self.cursor_row;
                self.buffer.insert_str(self.cursor_row, at, &text);
                self.cursor_col = at + text.chars().count();
                self.clamp_cursor_col();
                let start = Pos { row, col: at };
                let end = if text.is_empty() {
                    start
                } else if text.contains('\n') {
                    let segments: Vec<&str> = text.split('\n').collect();
                    let last_row = row + segments.len() - 1;
                    let last_len = segments.last().map(|s| s.chars().count()).unwrap_or(0);
                    Pos {
                        row: last_row.min(self.buffer.line_count().saturating_sub(1)),
                        col: last_len.saturating_sub(1),
                    }
                } else {
                    Pos {
                        row,
                        col: at + text.chars().count() - 1,
                    }
                };
                self.set_op_marks(start, end);
            }
            Register::Block(lines) => {
                let col = if after {
                    (self.cursor_col + 1).min(self.line_len())
                } else {
                    self.cursor_col
                };
                let start_row = self.cursor_row;
                for (i, text) in lines.iter().enumerate() {
                    let row = self.cursor_row + i;
                    if row >= self.buffer.line_count() {
                        self.buffer.append_line(String::new());
                    }
                    self.buffer.insert_str(row, col, text);
                }
                self.cursor_row = self.cursor_row.min(self.buffer.line_count().saturating_sub(1));
                self.cursor_col = col;
                self.clamp_cursor_col();
                let last_row = (start_row + lines.len().saturating_sub(1))
                    .min(self.buffer.line_count().saturating_sub(1));
                let last_len = lines.last().map(|t| t.chars().count()).unwrap_or(0);
                self.set_op_marks(
                    Pos {
                        row: start_row,
                        col,
                    },
                    Pos {
                        row: last_row,
                        col: col + last_len.saturating_sub(1),
                    },
                );
            }
        }
        self.set_curswant = true;
        self.history.seal();
    }

    fn move_word_forward_n(&mut self, count: usize, big: bool) {
        self.set_curswant = true;
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let end = self.word_forward_pos(start, count, big, false);
        let (pos, _) = self.adjust_cursor(start, end);
        if pos == start {
            self.beep = true;
        }
        self.cursor_row = pos.row;
        self.cursor_col = pos.col;
    }

    fn move_word_backward_n(&mut self, count: usize, big: bool) {
        self.set_curswant = true;
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let end = self.word_backward_pos(start, count, big);
        if end == start {
            self.beep = true;
        }
        self.cursor_row = end.row;
        self.cursor_col = end.col;
    }

    fn move_word_end_n(&mut self, count: usize, big: bool) {
        self.set_curswant = true;
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let end = self.word_end_pos(start, count, false, big);
        let (pos, _) = self.adjust_cursor(start, end);
        if pos == start {
            self.beep = true;
        }
        self.cursor_row = pos.row;
        self.cursor_col = pos.col;
    }

    pub fn search_highlights(&self) -> Vec<Vec<(usize, usize)>> {
        let total = self.buffer.line_count();
        let mut out = vec![Vec::new(); total];
        if !self.search_highlight {
            return out;
        }
        let Some(re) = self.search_re.as_ref() else {
            return out;
        };
        let (text, line_starts, line_byte_lens) = self.search_text();
        for m in re.find_iter(&text) {
            if m.start() == m.end() {
                continue;
            }
            let start_row = line_starts
                .partition_point(|&s| s <= m.start())
                .saturating_sub(1)
                .min(total.saturating_sub(1));
            let last_byte = m.end().saturating_sub(1);
            let end_row = line_starts
                .partition_point(|&s| s <= last_byte)
                .saturating_sub(1)
                .min(total.saturating_sub(1));
            for row in start_row..=end_row {
                let line_start = line_starts[row];
                let line_end = line_start + line_byte_lens[row];
                let lo = m.start().max(line_start);
                let hi = m.end().min(line_end);
                if lo < hi {
                    let start_col = text[line_start..lo].chars().count();
                    let end_col = text[line_start..hi].chars().count();
                    if end_col > start_col {
                        out[row].push((start_col, end_col));
                    }
                }
            }
        }
        out
    }

    fn search_text(&self) -> (String, Vec<usize>, Vec<usize>) {
        let total = self.buffer.line_count();
        let mut text = String::new();
        let mut line_starts = Vec::with_capacity(total);
        let mut line_byte_lens = Vec::with_capacity(total);
        for row in 0..total {
            if row > 0 {
                text.push('\n');
            }
            line_starts.push(text.len());
            let line = self.buffer.line_string(row);
            line_byte_lens.push(line.len());
            text.push_str(&line);
        }
        (text, line_starts, line_byte_lens)
    }

    fn byte_to_search_pos(
        text: &str,
        line_starts: &[usize],
        line_byte_lens: &[usize],
        byte: usize,
    ) -> Pos {
        let row = line_starts
            .partition_point(|&s| s <= byte)
            .saturating_sub(1)
            .min(line_starts.len().saturating_sub(1));
        let line_start = line_starts[row];
        let offset = byte.saturating_sub(line_start);
        let content_len = line_byte_lens[row];
        let col = if offset >= content_len {
            text[line_start..line_start + content_len]
                .chars()
                .count()
                .saturating_sub(1)
        } else {
            text[line_start..byte].chars().count()
        };
        Pos { row, col }
    }

    fn find_search_match(&self, backwards: bool) -> Option<Pos> {
        let re = self.search_re.as_ref()?;
        let (text, line_starts, line_byte_lens) = self.search_text();
        if line_starts.is_empty() {
            return None;
        }
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let mut found = None;
        if backwards {
            for m in re.find_iter(&text) {
                let pos = Self::byte_to_search_pos(&text, &line_starts, &line_byte_lens, m.start());
                if pos < cursor {
                    found = Some(pos);
                } else {
                    break;
                }
            }
            found.or_else(|| {
                re.find_iter(&text)
                    .last()
                    .map(|m| Self::byte_to_search_pos(&text, &line_starts, &line_byte_lens, m.start()))
            })
        } else {
            for m in re.find_iter(&text) {
                let pos = Self::byte_to_search_pos(&text, &line_starts, &line_byte_lens, m.start());
                if pos > cursor {
                    found = Some(pos);
                    break;
                }
            }
            found.or_else(|| {
                re.find(&text)
                    .map(|m| Self::byte_to_search_pos(&text, &line_starts, &line_byte_lens, m.start()))
            })
        }
    }

    fn search_next(&mut self, backwards: bool, count: usize) {
        if self.search_re.is_none() {
            self.status = "no previous search".to_string();
            return;
        }
        for _ in 0..count.max(1) {
            if !self.search_from_cursor(backwards) {
                break;
            }
        }
    }

    fn search_from_cursor(&mut self, backwards: bool) -> bool {
        self.set_curswant = true;
        let Some(pos) = self.find_search_match(backwards) else {
            self.status = format!("pattern not found: {}", self.last_search);
            return false;
        };
        self.set_pcmark();
        self.cursor_row = pos.row;
        self.cursor_col = pos.col;
        self.clamp_cursor_col();
        true
    }

    fn rope_lines(rope: &Rope) -> Vec<String> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for ch in rope.chars() {
            if ch == '\n' {
                if current.ends_with('\r') {
                    current.pop();
                }
                lines.push(std::mem::take(&mut current));
            } else {
                current.push(ch);
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    fn diff_line_adjust(old: &[String], new: &[String]) -> Option<LineAdjust> {
        let mut prefix = 0;
        while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix < old.len() - prefix
            && suffix < new.len() - prefix
            && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let oldsize = old.len() - prefix - suffix;
        let newsize = new.len() - prefix - suffix;
        if oldsize == 0 && newsize == 0 {
            return None;
        }
        Some(LineAdjust {
            line1: prefix + 1,
            line2: prefix + oldsize,
            amount: None,
            amount_after: newsize as isize - oldsize as isize,
        })
    }

    fn undo(&mut self) {
        self.sync_adjustments();
        let Some(target) = self.history.undo_target_rope() else {
            self.status = "already at oldest change".to_string();
            self.set_curswant = true;
            return;
        };
        self.set_pcmark();
        let old_lines: Vec<String> = (0..self.buffer.line_count())
            .map(|row| self.buffer.line_string(row))
            .collect();
        let new_lines = Self::rope_lines(&target);
        let adjust = Self::diff_line_adjust(&old_lines, &new_lines);
        let marks_before = self.marks.clone();
        let visual_before = self.visual_marks();
        if let Some(adj) = adjust {
            self.apply_line_adjustments(&[adj]);
        }
        let mut visual = self.visual_marks();
        if self.history.undo(
            &mut self.buffer,
            &mut self.cursor_row,
            &mut self.cursor_col,
            &mut self.marks,
            marks_before,
            &mut visual,
            visual_before,
        ) {
            self.apply_visual_marks_opt(visual);
            self.op_marks_after_change(&old_lines, &new_lines);
            self.status = "undo".to_string();
            let last = self.buffer.line_count().saturating_sub(1);
            self.cursor_row = self.cursor_row.min(last);
            self.clamp_cursor_col();
        } else {
            self.status = "already at oldest change".to_string();
        }
        self.set_curswant = true;
    }

    fn redo(&mut self) {
        self.sync_adjustments();
        let Some(target) = self.history.redo_target_rope() else {
            self.status = "already at newest change".to_string();
            self.set_curswant = true;
            return;
        };
        self.set_pcmark();
        let old_lines: Vec<String> = (0..self.buffer.line_count())
            .map(|row| self.buffer.line_string(row))
            .collect();
        let new_lines = Self::rope_lines(&target);
        let adjust = Self::diff_line_adjust(&old_lines, &new_lines);
        let marks_before = self.marks.clone();
        let visual_before = self.visual_marks();
        if let Some(adj) = adjust {
            self.apply_line_adjustments(&[adj]);
        }
        let mut visual = self.visual_marks();
        if self.history.redo(
            &mut self.buffer,
            &mut self.cursor_row,
            &mut self.cursor_col,
            &mut self.marks,
            marks_before,
            &mut visual,
            visual_before,
        ) {
            self.apply_visual_marks_opt(visual);
            self.op_marks_after_change(&old_lines, &new_lines);
            self.status = "redo".to_string();
            let last = self.buffer.line_count().saturating_sub(1);
            self.cursor_row = self.cursor_row.min(last);
            self.clamp_cursor_col();
        } else {
            self.status = "already at newest change".to_string();
        }
        self.set_curswant = true;
    }

    fn move_up(&mut self) {
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            let one_more = self.one_more();
            self.cursor_col = self.coladvance_on_row(self.cursor_row, self.curswant, one_more);
        } else {
            self.beep = true;
        }
    }

    fn move_down(&mut self) {
        if self.cursor_row + 1 < self.buffer.line_count() {
            self.cursor_row += 1;
            let one_more = self.one_more();
            self.cursor_col = self.coladvance_on_row(self.cursor_row, self.curswant, one_more);
        } else {
            self.beep = true;
        }
    }

    fn move_left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.cursor_col = self.line_len();
        }
    }

    fn move_left_normal(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
            self.set_curswant = true;
        } else {
            self.beep = true;
        }
    }

    fn move_right_normal(&mut self) {
        let len = self.line_len();
        if self.cursor_col + 1 < len {
            self.cursor_col += 1;
            self.set_curswant = true;
        } else {
            self.beep = true;
        }
    }

    fn move_left_visual(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
            self.set_curswant = true;
        } else {
            self.beep = true;
        }
    }

    fn move_right_visual(&mut self) {
        let len = self.line_len();
        if self.cursor_col < len {
            self.cursor_col += 1;
            self.set_curswant = true;
        } else {
            self.beep = true;
        }
    }

    fn move_right(&mut self) {
        let len = self.line_len();
        if self.cursor_col < len {
            self.cursor_col += 1;
        } else if self.cursor_row + 1 < self.buffer.line_count() {
            self.cursor_row += 1;
            self.cursor_col = 0;
        }
    }

    fn move_up_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_up();
        }
    }

    fn move_down_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_down();
        }
    }

    fn move_left_normal_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_left_normal();
        }
    }

    fn move_right_normal_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_right_normal();
        }
    }

    fn one_more(&self) -> bool {
        matches!(
            self.mode,
            Mode::Insert | Mode::Visual | Mode::VisualLine | Mode::VisualBlock
        )
    }

    fn coladvance_on_row(&self, row: usize, target: usize, one_more: bool) -> usize {
        let chars: Vec<char> = self.buffer.line(row).chars().collect();
        coladvance_chars(&chars, target, one_more)
    }

    fn cursor_vcol(&self) -> usize {
        let chars: Vec<char> = self.buffer.line(self.cursor_row).chars().collect();
        let visual = is_visual_mode(self.mode);
        let normal_like = matches!(
            self.mode,
            Mode::Normal | Mode::Visual | Mode::VisualLine | Mode::VisualBlock
        );
        let at_or_before_anchor = visual
            && self
                .visual_anchor
                .is_some_and(|anchor| {
                    Pos {
                        row: self.cursor_row,
                        col: self.cursor_col,
                    } <= anchor
                });
        let mut vcol = 0usize;
        for (i, &ch) in chars.iter().enumerate() {
            if i == self.cursor_col {
                let width = char_cell_width(ch, vcol);
                if ch == '\t' && normal_like && !at_or_before_anchor {
                    return vcol + width - 1;
                }
                return vcol;
            }
            vcol += char_cell_width(ch, vcol);
        }
        vcol
    }

    fn dollar_motion(&mut self, count: usize) {
        let last = self.buffer.line_count().saturating_sub(1);
        self.curswant = MAXCOL;
        self.set_curswant = false;
        if count > 1 && self.cursor_row >= last {
            self.beep = true;
            return;
        }
        self.cursor_row = (self.cursor_row + count.saturating_sub(1)).min(last);
        let one_more = self.one_more();
        self.cursor_col = self.coladvance_on_row(self.cursor_row, MAXCOL, one_more);
    }

    fn goto_line(&mut self, row: usize) {
        self.set_pcmark();
        let last = self.buffer.line_count().saturating_sub(1);
        let row = row.min(last);
        let one_more = self.one_more();
        let col = self.coladvance_on_row(row, self.curswant, one_more);
        self.cursor_row = row;
        self.cursor_col = col;
    }

    fn page_move(&mut self, dir: isize) {
        let step = 20isize;
        let target = self.cursor_row as isize + dir * step;
        let max = self.buffer.line_count().saturating_sub(1) as isize;
        self.cursor_row = target.clamp(0, max) as usize;
        self.clamp_cursor_col();
        self.set_curswant = true;
    }

    fn clamp_cursor_col(&mut self) {
        let len = self.line_len();
        if self.mode == Mode::Normal {
            self.cursor_col = self.cursor_col.min(len.saturating_sub(1));
        } else {
            self.cursor_col = self.cursor_col.min(len);
        }
    }

    fn resolve_save_path(&self, path: &str) -> PathBuf {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            path
        } else {
            self.startup_dir.join(path)
        }
    }

    fn save(&mut self) {
        self.history.seal();
        if self.buffer.path().is_none() {
            self.mode = Mode::Prompt;
            let mut default_path = self.startup_dir.to_string_lossy().into_owned();
            if !default_path.ends_with(std::path::MAIN_SEPARATOR) {
                default_path.push(std::path::MAIN_SEPARATOR);
            }
            self.command_line = default_path;
            return;
        }
        match self.buffer.save() {
            Ok(()) => {
                self.status = "saved".to_string();
                self.queue_event("save");
            }
            Err(e) => self.status = format!("save failed: {e}"),
        }
    }
}

pub fn run(editor: Rc<RefCell<Editor>>, host: Rc<PluginHost>) -> io::Result<()> {
    let mut terminal = ui::init()?;
    let result = event_loop(editor, &mut terminal, host);
    ui::restore(&mut terminal)?;
    result
}

fn event_loop(
    editor: Rc<RefCell<Editor>>,
    terminal: &mut ui::Terminal,
    host: Rc<PluginHost>,
) -> io::Result<()> {
    if let Err(e) = host.fire_event("open", None) {
        editor.borrow_mut().status = format!("plugin error: {e}");
    }
    while !editor.borrow().is_done() {
        terminal.draw(&mut editor.borrow_mut())?;
        let key = input::read_key()?;
        let (command, events) = {
            let mut e = editor.borrow_mut();
            e.handle_key(key);
            (e.take_plugin_command(), e.take_events())
        };
        if let Some((name, args)) = command {
            if let Err(e) = host.run_command(&name, &args) {
                editor.borrow_mut().status = format!("plugin error: {e}");
            }
        }
        for (event, data) in events {
            if let Err(e) = host.fire_event(&event, data.as_deref()) {
                editor.borrow_mut().status = format!("plugin error: {e}");
            }
        }
    }
    Ok(())
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Normal => "normal",
        Mode::Insert => "insert",
        Mode::Command => "command",
        Mode::Search => "search",
        Mode::Visual => "visual",
        Mode::VisualLine => "visual_line",
        Mode::VisualBlock => "visual_block",
        Mode::Prompt => "prompt",
    }
}

fn key_label(key: Key) -> String {
    match key {
        Key::Char(ch) => ch.to_string(),
        Key::Ctrl(ch) => format!("<C-{ch}>"),
        Key::Enter => "<CR>".to_string(),
        Key::Backspace => "<BS>".to_string(),
        Key::Delete => "<Del>".to_string(),
        Key::Esc => "<Esc>".to_string(),
        Key::Up => "<Up>".to_string(),
        Key::Down => "<Down>".to_string(),
        Key::Left => "<Left>".to_string(),
        Key::Right => "<Right>".to_string(),
        Key::Home => "<Home>".to_string(),
        Key::End => "<End>".to_string(),
        Key::PageUp => "<PageUp>".to_string(),
        Key::PageDown => "<PageDown>".to_string(),
        Key::Tab => "<Tab>".to_string(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum VimMagic {
    Magic,
    NoMagic,
    VeryMagic,
    VeryNoMagic,
}

fn vim_brace_to_rust(spec: &str) -> String {
    if spec.is_empty() {
        return "*".to_string();
    }
    if let Some(rest) = spec.strip_prefix(',') {
        return format!("{{0,{rest}}}");
    }
    format!("{{{spec}}}")
}

fn vim_pattern_to_rust(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut mode = VimMagic::Magic;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            i += 1;
            if i >= chars.len() {
                out.push_str("\\\\");
                break;
            }
            let e = chars[i];
            match e {
                '(' => out.push('('),
                ')' => out.push(')'),
                '|' => out.push('|'),
                '+' => out.push('+'),
                '=' | '?' => out.push('?'),
                '<' | '>' => out.push_str("\\b"),
                '{' => {
                    let mut j = i + 1;
                    let mut spec = String::new();
                    while j < chars.len() && chars[j] != '}' {
                        spec.push(chars[j]);
                        j += 1;
                    }
                    let spec = spec.trim_end_matches('\\').to_string();
                    if let Some(rest) = spec.strip_prefix('-') {
                        out.push_str(&vim_brace_to_rust(rest));
                        out.push('?');
                    } else {
                        out.push_str(&vim_brace_to_rust(&spec));
                    }
                    i = j.min(chars.len().saturating_sub(1));
                }
                '%' => {
                    let next = chars.get(i + 1).copied();
                    match next {
                        Some('(') => {
                            out.push_str("(?:");
                            i += 1;
                        }
                        Some('d') | Some('x') | Some('o') | Some('u') | Some('U') => {
                            let kind = next.unwrap();
                            let mut j = i + 2;
                            let mut num = String::new();
                            while j < chars.len() && chars[j].is_ascii_alphanumeric() {
                                num.push(chars[j]);
                                j += 1;
                            }
                            if kind == 'd' {
                                if let Ok(code) = num.parse::<u32>() {
                                    if let Some(c) = char::from_u32(code) {
                                        out.push_str(&regex::escape(&c.to_string()));
                                    }
                                }
                            } else {
                                let radix = match kind {
                                    'x' => 16,
                                    'o' => 8,
                                    'u' | 'U' => 16,
                                    _ => 16,
                                };
                                if let Ok(code) = u32::from_str_radix(&num, radix) {
                                    if let Some(c) = char::from_u32(code) {
                                        out.push_str(&regex::escape(&c.to_string()));
                                    }
                                }
                            }
                            i = j.saturating_sub(1);
                        }
                        _ => out.push('%'),
                    }
                }
                '_' => {
                    let next = chars.get(i + 1).copied();
                    match next {
                        Some('.') => {
                            out.push_str("(?s:.)");
                            i += 1;
                        }
                        Some('s') | Some('S') | Some('d') | Some('D') | Some('w') | Some('W') => {
                            out.push_str("(?s:");
                            out.push('\\');
                            out.push(next.unwrap());
                            out.push(')');
                            i += 1;
                        }
                        _ => out.push('_'),
                    }
                }
                'c' => out.push_str("(?i)"),
                'C' => out.push_str("(?-i)"),
                'v' => mode = VimMagic::VeryMagic,
                'm' => mode = VimMagic::Magic,
                'M' => mode = VimMagic::NoMagic,
                'V' => mode = VimMagic::VeryNoMagic,
                'a' => out.push_str("[A-Za-z]"),
                'A' => out.push_str("[^A-Za-z]"),
                'l' => out.push_str("[a-z]"),
                'L' => out.push_str("[^a-z]"),
                'u' => out.push_str("[A-Z]"),
                'U' => out.push_str("[^A-Z]"),
                'x' => out.push_str("[0-9A-Fa-f]"),
                'X' => out.push_str("[^0-9A-Fa-f]"),
                'o' => out.push_str("[0-7]"),
                'O' => out.push_str("[^0-7]"),
                'h' => out.push_str("[A-Za-z_]"),
                'H' => out.push_str("[^A-Za-z_]"),
                'i' => out.push_str("[A-Za-z0-9_]"),
                'I' => out.push_str("[A-Za-z_]"),
                'k' => out.push_str("[A-Za-z0-9_]"),
                'K' => out.push_str("[A-Za-z_]"),
                'e' => out.push_str("\\x1b"),
                'b' => out.push_str("\\x08"),
                'd' => out.push_str("[0-9]"),
                'D' => out.push_str("[^0-9]"),
                's' | 'S' | 'w' | 'W' | 't' | 'r' | 'n' => {
                    out.push('\\');
                    out.push(e);
                }
                '1'..='9' => {
                    out.push('\\');
                    out.push(e);
                }
                '.' | '*' | '[' | ']' | '^' | '$' | '\\' | '/' | '~' => {
                    if matches!(mode, VimMagic::VeryNoMagic) {
                        out.push_str(&regex::escape(&e.to_string()));
                    } else {
                        out.push('\\');
                        out.push(e);
                    }
                }
                _ => {
                    if matches!(mode, VimMagic::VeryNoMagic) {
                        out.push_str(&regex::escape(&e.to_string()));
                    } else if "+?(){}|".contains(e) && matches!(mode, VimMagic::VeryMagic) {
                        out.push('\\');
                        out.push(e);
                    } else {
                        out.push_str(&regex::escape(&e.to_string()));
                    }
                }
            }
            i += 1;
            continue;
        }
        let literal_magic = matches!(mode, VimMagic::Magic | VimMagic::VeryMagic);
        match c {
            '+' | '?' | '(' | ')' | '|' | '{' | '}' | '~' => {
                if matches!(mode, VimMagic::VeryMagic) {
                    out.push(c);
                } else {
                    out.push('\\');
                    out.push(c);
                }
            }
            '.' | '*' | '[' | '^' | '$' => {
                if literal_magic {
                    out.push(c);
                } else {
                    out.push('\\');
                    out.push(c);
                }
            }
            ']' => out.push(']'),
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

fn indent_width(line: &str) -> usize {
    const TAB_WIDTH: usize = 8;
    let mut width = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => width += 1,
            '\t' => {
                width += TAB_WIDTH - (width % TAB_WIDTH);
            }
            _ => break,
        }
    }
    width
}

fn indent_string(width: usize) -> String {
    const TAB_WIDTH: usize = 8;
    let mut out = String::new();
    let mut done = 0usize;
    while done + TAB_WIDTH <= width {
        out.push('\t');
        done += TAB_WIDTH;
    }
    let remain = width - done;
    if remain > 0 {
        out.push_str(&" ".repeat(remain));
    }
    out
}

const MAXCOL: usize = usize::MAX;

fn is_visual_mode(mode: Mode) -> bool {
    matches!(mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock)
}

fn char_cell_width(ch: char, vcol: usize) -> usize {
    const TAB_WIDTH: usize = 8;
    if ch == '\t' {
        TAB_WIDTH - (vcol % TAB_WIDTH)
    } else {
        1
    }
}

fn line_width(chars: &[char]) -> usize {
    let mut vcol = 0usize;
    for &ch in chars {
        vcol += char_cell_width(ch, vcol);
    }
    vcol
}

fn coladvance_chars(line: &[char], target: usize, one_more: bool) -> usize {
    if target >= MAXCOL {
        if line.is_empty() {
            return 0;
        }
        return line.len() - 1 + usize::from(one_more);
    }
    let mut col = 0usize;
    let mut idx = 0usize;
    while col <= target && idx < line.len() {
        col += char_cell_width(line[idx], col);
        idx += 1;
    }
    if col > target || !one_more {
        idx = idx.saturating_sub(1);
    }
    idx
}

fn tabstop_fromto(start: usize, end: usize, ts: usize) -> (usize, usize) {
    let mut spaces = end.saturating_sub(start);
    let initspc = ts - (start % ts);
    let mut tabs = 0usize;
    if spaces >= initspc {
        spaces -= initspc;
        tabs += 1;
    }
    tabs += spaces / ts;
    spaces -= (spaces / ts) * ts;
    (tabs, spaces)
}

struct BlockDef {
    startspaces: usize,
    endspaces: usize,
    textlen: usize,
    start_vcol: usize,
    end_vcol: usize,
    is_short: bool,
    pre_whitesp: usize,
    pre_whitesp_c: usize,
    start_char_vcols: usize,
    textcol: usize,
}

fn block_prep(
    line: &[char],
    target_start: usize,
    target_end: usize,
    is_del: bool,
    is_lshift: bool,
) -> BlockDef {
    let mut bd = BlockDef {
        startspaces: 0,
        endspaces: 0,
        textlen: 0,
        start_vcol: 0,
        end_vcol: 0,
        is_short: false,
        pre_whitesp: 0,
        pre_whitesp_c: 0,
        start_char_vcols: 0,
        textcol: 0,
    };
    let mut incr = 0usize;
    let mut vcol = 0usize;
    let mut idx = 0usize;
    let mut prev_pstart = 0usize;
    while vcol < target_start && idx < line.len() {
        let ch = line[idx];
        incr = char_cell_width(ch, vcol);
        vcol += incr;
        if ch == ' ' || ch == '\t' {
            bd.pre_whitesp += incr;
            bd.pre_whitesp_c += 1;
        } else {
            bd.pre_whitesp = 0;
            bd.pre_whitesp_c = 0;
        }
        prev_pstart = idx;
        idx += 1;
    }
    bd.start_vcol = vcol;
    let mut pstart = idx;
    bd.start_char_vcols = incr;
    if bd.start_vcol < target_start {
        bd.end_vcol = bd.start_vcol;
        bd.is_short = true;
        if !is_del {
            bd.endspaces = target_end.saturating_sub(target_start) + 1;
        }
    } else {
        bd.startspaces = bd.start_vcol - target_start;
        if is_del && bd.startspaces != 0 {
            bd.startspaces = bd.start_char_vcols - bd.startspaces;
        }
        let mut pend = pstart;
        bd.end_vcol = bd.start_vcol;
        if bd.end_vcol > target_end {
            bd.startspaces = target_end.saturating_sub(target_start) + 1;
            if is_del && !is_lshift {
                bd.startspaces = bd.start_char_vcols - (bd.start_vcol - target_start);
                bd.endspaces = bd.end_vcol - target_end - 1;
            }
        } else {
            let mut vcol2 = bd.end_vcol;
            let mut i2 = pend;
            let mut prev_pend = pend;
            while vcol2 <= target_end && i2 < line.len() {
                prev_pend = i2;
                let ch = line[i2];
                incr = char_cell_width(ch, vcol2);
                vcol2 += incr;
                i2 += 1;
            }
            bd.end_vcol = vcol2;
            pend = i2;
            if bd.end_vcol <= target_end && !is_del {
                bd.is_short = true;
            } else if bd.end_vcol > target_end {
                bd.endspaces = bd.end_vcol - target_end - 1;
                if !is_del && bd.endspaces != 0 {
                    bd.endspaces = incr - bd.endspaces;
                    if pend != pstart {
                        pend = prev_pend;
                    }
                }
            }
        }
        if is_del && bd.startspaces != 0 {
            pstart = prev_pstart;
        }
        bd.textlen = pend.saturating_sub(pstart);
    }
    bd.textcol = pstart;
    bd
}

fn shift_block_line(
    line: &[char],
    bd: &BlockDef,
    left: bool,
    amount: usize,
    target_start: usize,
) -> Vec<char> {
    const TAB_WIDTH: usize = 8;
    let total_base = amount;
    if !left {
        let mut total = total_base + bd.pre_whitesp;
        let mut ws_vcol = bd.start_vcol - bd.pre_whitesp;
        let mut textstart = bd.textcol;
        let mut startspaces = bd.startspaces;
        if startspaces != 0 {
            let single_byte = line
                .get(textstart)
                .is_some_and(|ch| ch.len_utf8() == 1);
            if single_byte {
                textstart += 1;
            } else {
                ws_vcol = 0;
                startspaces = 0;
            }
        }
        let mut vcol = bd.start_vcol;
        while textstart < line.len() && (line[textstart] == ' ' || line[textstart] == '\t') {
            let incr = char_cell_width(line[textstart], vcol);
            total += incr;
            vcol += incr;
            textstart += 1;
        }
        let (tabs, spaces) = tabstop_fromto(ws_vcol, ws_vcol + total, TAB_WIDTH);
        let col_pre = bd
            .pre_whitesp_c
            .saturating_sub(usize::from(startspaces != 0));
        let textcol = bd.textcol.saturating_sub(col_pre);
        let mut new_line: Vec<char> = Vec::new();
        new_line.extend_from_slice(&line[..textcol.min(line.len())]);
        new_line.extend(std::iter::repeat('\t').take(tabs));
        new_line.extend(std::iter::repeat(' ').take(spaces));
        new_line.extend_from_slice(&line[textstart.min(line.len())..]);
        new_line
    } else {
        let total = total_base;
        let mut non_white = bd.textcol;
        if bd.startspaces != 0 {
            non_white += 1;
        }
        let mut non_white_col = bd.start_vcol;
        while non_white < line.len() && (line[non_white] == ' ' || line[non_white] == '\t') {
            let incr = char_cell_width(line[non_white], non_white_col);
            non_white_col += incr;
            non_white += 1;
        }
        let block_space_width = non_white_col.saturating_sub(target_start);
        let shift_amount = block_space_width.min(total);
        let destination_col = non_white_col - shift_amount;
        let mut verbatim_copy_width = bd.start_vcol;
        if bd.startspaces != 0 {
            verbatim_copy_width = verbatim_copy_width.saturating_sub(bd.start_char_vcols);
        }
        let mut vce = bd.textcol;
        while verbatim_copy_width < destination_col && vce < line.len() {
            let incr = char_cell_width(line[vce], verbatim_copy_width);
            if verbatim_copy_width + incr > destination_col {
                break;
            }
            verbatim_copy_width += incr;
            vce += 1;
        }
        let fill = destination_col - verbatim_copy_width;
        let fixedlen = vce;
        let mut new_line: Vec<char> = Vec::new();
        new_line.extend_from_slice(&line[..fixedlen]);
        new_line.extend(std::iter::repeat(' ').take(fill));
        new_line.extend_from_slice(&line[non_white.min(line.len())..]);
        new_line
    }
}

fn order(a: Pos, b: Pos) -> (Pos, Pos) {
    if a.row < b.row || (a.row == b.row && a.col <= b.col) {
        (a, b)
    } else {
        (b, a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_with(text: &str) -> Editor {
        let mut editor = Editor::new(None).unwrap();
        editor.buffer.restore_rope(Rope::from_str(text), false);
        editor.cursor_row = 0;
        editor.cursor_col = editor.first_non_blank();
        editor.curswant = editor.cursor_vcol();
        let last = editor.buffer.line_count().saturating_sub(1);
        if last > 0 || editor.line_len_at(0) > 0 {
            editor.op_start = Some(Pos { row: 0, col: 0 });
            editor.op_end = Some(Pos { row: last, col: 0 });
        }
        editor
    }

    fn feed(editor: &mut Editor, keys: &str) {
        let chars: Vec<char> = keys.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '<' {
                if let Some(off) = chars[i..].iter().position(|&c| c == '>') {
                    let tok: String = chars[i + 1..i + off].iter().collect();
                    let key = match tok.as_str() {
                        "Esc" => Some(Key::Esc),
                        "CR" => Some(Key::Enter),
                        "BS" => Some(Key::Backspace),
                        "C-v" => Some(Key::Ctrl('v')),
                        "C-r" => Some(Key::Ctrl('r')),
                        "C-o" => Some(Key::Ctrl('o')),
                        "C-i" => Some(Key::Ctrl('i')),
                        _ => None,
                    };
                    if let Some(k) = key {
                        editor.handle_key(k);
                        i += off + 1;
                        continue;
                    }
                }
            }
            editor.handle_key(Key::Char(chars[i]));
            i += 1;
        }
    }

    fn op_marks(editor: &Editor) -> ((usize, usize), (usize, usize)) {
        let s = editor.op_start.expect("op_start");
        let e = editor.op_end.expect("op_end");
        ((s.row, s.col), (e.row, e.col))
    }

    fn visual_marks(editor: &Editor) -> ((usize, usize), (usize, usize)) {
        let s = editor.resolve_visual_mark('<').expect("'<");
        let e = editor.resolve_visual_mark('>').expect("'>");
        ((s.row, s.col), (e.row, e.col))
    }

    fn check_ops(content: &str, cases: &[(&str, (usize, usize), (usize, usize))]) {
        for &(keys, start, end) in cases {
            let mut e = editor_with(content);
            feed(&mut e, keys);
            assert_eq!(op_marks(&e), (start, end), "keys={keys} content={content}");
        }
    }

    #[test]
    fn op_marks_delete_ops() {
        let c = "abcdef ghi\nghijkl\nmnopqr";
        check_ops(
            c,
            &[
                ("0llx", (0, 2), (0, 2)),
                ("0llX", (0, 1), (0, 1)),
                ("0llD", (0, 2), (0, 2)),
                ("0lldw", (0, 2), (0, 2)),
                ("0llwdiw", (0, 7), (0, 7)),
                ("0llwdaw", (0, 6), (0, 6)),
                ("0ll2Gdk", (0, 2), (0, 2)),
                ("0ll2GdG", (1, 2), (1, 2)),
                ("2ldd", (0, 2), (0, 2)),
                ("0lljmaggd'a", (0, 2), (0, 2)),
                ("0llmaggd'a", (0, 0), (0, 0)),
                ("0llmaggjd'a", (0, 0), (0, 0)),
                ("vllD", (0, 0), (0, 0)),
            ],
        );
    }

    #[test]
    fn op_marks_yank_ops() {
        let c = "abcdef ghi\nghijkl\nmnopqr";
        check_ops(
            c,
            &[
                ("yy", (0, 0), (0, MAXCOL)),
                ("0llyy", (0, 0), (0, MAXCOL)),
                ("0llyj", (0, 0), (1, MAXCOL)),
                ("Vjy", (0, 0), (1, MAXCOL)),
                ("yw", (0, 0), (0, 6)),
                ("ye", (0, 0), (0, 5)),
                ("y$", (0, 0), (0, 9)),
                ("yiw", (0, 0), (0, 5)),
                ("yaw", (0, 0), (0, 6)),
                ("0llyiw", (0, 0), (0, 5)),
                ("0llyaw", (0, 0), (0, 6)),
                ("vly", (0, 0), (0, 1)),
                ("v$y", (0, 0), (0, 9)),
                ("v$jy", (0, 0), (1, 5)),
                ("$v$y", (0, 9), (0, 9)),
                ("0vly", (0, 0), (0, 1)),
            ],
        );
        check_ops("one two three\nfour", &[("y2w", (0, 0), (0, 7))]);
        check_ops("abcdef\nghijkl", &[("v$y", (0, 0), (0, 5))]);
        check_ops("abc\nghijkl", &[("v$y", (0, 0), (0, 2))]);
    }

    #[test]
    fn op_marks_case_ops() {
        let c = "abcdef ghi\nghijkl\nmnopqr";
        check_ops(
            c,
            &[
                ("gUw", (0, 0), (0, 6)),
                ("g~w", (0, 0), (0, 6)),
                ("gUU", (0, 0), (0, 9)),
                ("0llgUU", (0, 0), (0, 9)),
                ("0ll2GgUU", (1, 0), (1, 5)),
                ("g~~", (0, 0), (0, 9)),
                ("V~", (0, 0), (0, 9)),
                ("0llVj~", (0, 0), (1, 5)),
                ("vl~", (0, 0), (0, 1)),
                ("v$~", (0, 0), (0, 10)),
                ("v$j$~", (0, 0), (1, 6)),
                ("0llvll~", (0, 2), (0, 4)),
                ("$vh~", (0, 8), (0, 9)),
                ("2llgUU", (0, 0), (0, 9)),
            ],
        );
        check_ops("abcdef", &[("v$~", (0, 0), (0, 5)), ("3~", (0, 0), (0, 2))]);
        check_ops(
            "foo bar\nbaz qux\n\nend line",
            &[
                ("dip", (0, 0), (0, 0)),
                ("gUip", (0, 0), (1, 6)),
                ("yip", (0, 0), (1, MAXCOL)),
                ("gUiw", (0, 0), (0, 2)),
                ("diw", (0, 0), (0, 0)),
                ("daw", (0, 0), (0, 0)),
            ],
        );
    }

    #[test]
    fn op_marks_shift_ops() {
        let c = "abcdef\nghijkl\nmnopqr";
        check_ops(
            c,
            &[
                (">>", (0, 0), (0, 6)),
                ("0ll>>", (0, 2), (0, 6)),
                ("<<", (0, 0), (0, 5)),
                ("j>l", (1, 0), (1, 6)),
                ("2G>k", (0, 0), (1, 6)),
                ("0llVj>", (0, 0), (1, 6)),
                ("V>", (0, 0), (0, 6)),
                ("vl>", (0, 0), (0, 6)),
                ("0llvl>", (0, 2), (0, 6)),
                ("v$j$>", (0, 0), (1, 6)),
                ("$vh>", (0, 4), (0, 6)),
            ],
        );
        check_ops("  abcdef\n  ghijkl", &[("2l>>", (0, 4), (0, 8))]);
        check_ops("  abcdef\n  ghijkl", &[("0ll<<", (0, 2), (0, 5))]);
        check_ops("  abcdef\n  ghijkl", &[("j<l", (1, 2), (1, 5))]);
        check_ops("  abcdef\n  ghijkl", &[("0llvl<", (0, 2), (0, 5))]);
    }

    #[test]
    fn op_marks_join_replace_tilde() {
        check_ops("abcdef\nghijkl", &[("J", (0, 6), (0, 13))]);
        check_ops("abcdef\nghijkl", &[("gJ", (0, 6), (0, 12))]);
        check_ops("abc\ndef\nghi", &[("3J", (0, 3), (0, 11))]);
        check_ops("abcdef\nghijkl", &[("0llJ", (0, 6), (0, 13))]);
        check_ops("abcdef\n\n", &[("J", (0, 6), (0, 6))]);
        check_ops("abc \ndef", &[("J", (0, 4), (0, 7))]);
        check_ops("abcdef\nghij", &[("2llJ", (0, 6), (0, 11))]);
        check_ops(
            "abcdef",
            &[
                ("rX", (0, 0), (0, 0)),
                ("2rX", (0, 0), (0, 1)),
                ("3rX", (0, 0), (0, 2)),
                ("0llrZ", (0, 2), (0, 2)),
                ("~", (0, 0), (0, 0)),
                ("3~", (0, 0), (0, 2)),
                ("0ll~", (0, 2), (0, 2)),
                ("99~", (0, 0), (0, 4)),
            ],
        );
    }

    #[test]
    fn op_marks_insert_and_change() {
        let c = "abcdef\nghijkl";
        check_ops(
            c,
            &[
                ("iX<Esc>", (0, 0), (0, 1)),
                ("aX<Esc>", (0, 1), (0, 2)),
                ("AX<Esc>", (0, 6), (0, 7)),
                ("IX<Esc>", (0, 0), (0, 1)),
                ("oX<Esc>", (1, 0), (1, 1)),
                ("OX<Esc>", (0, 0), (0, 1)),
                ("0llA<Esc>", (0, 6), (0, 6)),
                ("0lli<Esc>", (0, 2), (0, 2)),
                ("0lliXY<Esc>", (0, 2), (0, 4)),
                ("0lliA<CR>B<Esc>", (0, 2), (1, 1)),
                ("cwX<Esc>", (0, 0), (0, 1)),
                ("CX<Esc>", (0, 0), (0, 1)),
                ("sX<Esc>", (0, 0), (0, 1)),
                ("SX<Esc>", (0, 0), (0, 1)),
                ("2lcwX<Esc>", (0, 2), (0, 3)),
                ("2lsX<Esc>", (0, 2), (0, 3)),
                ("2liX<Esc>", (0, 2), (0, 3)),
                ("2laX<Esc>", (0, 3), (0, 4)),
                ("0llccX<Esc>", (0, 0), (0, 1)),
                ("2llccX<Esc>", (0, 0), (0, 1)),
                ("0llCX<Esc>", (0, 2), (0, 3)),
                ("0llsX<Esc>", (0, 2), (0, 3)),
                ("0llSX<Esc>", (0, 0), (0, 1)),
            ],
        );
        check_ops("  abcdef", &[("ccX<Esc>", (0, 2), (0, 3))]);
        check_ops("  abcdef", &[("2llccX<Esc>", (0, 2), (0, 3))]);
        check_ops("  abcdef", &[("cc<Esc>", (0, 2), (0, 0))]);
        check_ops("  abcdef", &[("0llccX<Esc>", (0, 2), (0, 3))]);
    }

    #[test]
    fn op_marks_put() {
        check_ops(
            "abcdef\nghijkl\nmnopqr",
            &[
                ("yy2Gp", (2, 0), (2, 5)),
                ("yy2GP", (1, 0), (1, 5)),
                ("1Gyyp", (1, 0), (1, 5)),
                ("yy3p", (1, 0), (3, 5)),
                ("0dl$p", (0, 5), (0, 5)),
                ("0dl2Gp", (1, 1), (1, 1)),
                ("0dl2GP", (1, 0), (1, 0)),
                ("0dl3p", (0, 1), (0, 3)),
            ],
        );
        check_ops("abc", &[("y$p", (0, 1), (0, 3))]);
        check_ops(
            "abcdef\nghijkl\nmnopqr",
            &[("0<C-v>jlyGp", (2, 1), (3, 2))],
        );
        check_ops(
            "abcdef\nghijkl\nmnopqr",
            &[("0<C-v>jlyGP", (2, 0), (3, 1))],
        );
    }

    #[test]
    fn op_marks_block_ops() {
        let c = "abcdef\nghijkl\nmnopqr";
        check_ops(
            c,
            &[
                ("0<C-v>jld", (0, 0), (1, 0)),
                ("0ll<C-v>jld", (0, 2), (1, 2)),
                ("0<C-v>jlD", (0, 0), (1, 0)),
                ("0<C-v>jly", (0, 0), (1, 1)),
                ("0<C-v>jl~", (0, 0), (1, 1)),
                ("l<C-v>jl~", (0, 1), (1, 2)),
                ("0<C-v>jl>", (0, 0), (1, 6)),
                ("l<C-v>jl>", (0, 1), (1, 7)),
                ("0<C-v>jlIX<Esc>", (0, 0), (1, 1)),
                ("0<C-v>jlAX<Esc>", (0, 2), (1, 3)),
                ("0<C-v>jlI<Esc>", (0, 0), (0, 0)),
                ("0<C-v>jlA<Esc>", (0, 2), (0, 2)),
                ("0<C-v>jlcX<Esc>", (0, 0), (0, 1)),
                ("l<C-v>jlcX<Esc>", (0, 1), (0, 2)),
                ("0<C-v>jlc<Esc>", (0, 0), (0, 0)),
                ("0<C-v>jlCX<Esc>", (0, 0), (0, 1)),
            ],
        );
        check_ops("  abcdef\n  ghijkl", &[("0ll<C-v>jl<", (0, 2), (1, 7))]);
    }

    #[test]
    fn visual_marks_basic() {
        let cases: &[(&str, &str, (usize, usize), (usize, usize))] = &[
            ("abcdef\nghijkl", "0v<Esc>", (0, 0), (0, 0)),
            ("abcdef\nghijkl", "0vll<Esc>", (0, 0), (0, 2)),
            ("abcdef\nghijkl", "0<C-v>jl<Esc>", (0, 0), (1, 1)),
            ("abcdef\nghijkl", "0V<Esc>", (0, 0), (0, MAXCOL)),
            ("abcdef\nghijkl", "0vj<Esc>", (0, 0), (1, 0)),
            ("abcdef\nghijkl", "vll<Esc>", (0, 0), (0, 2)),
            ("abcdef\nghijkl", "v$<Esc>", (0, 0), (0, 6)),
            ("abcdef\nghijkl", "vllD", (0, 0), (0, 2)),
            ("abcdef\nghijkl", "VjD", (0, 0), (0, MAXCOL)),
            ("abcdef\nghijkl", "Vjy", (0, 0), (1, MAXCOL)),
        ];
        for &(content, keys, s, e) in cases {
            let mut ed = editor_with(content);
            feed(&mut ed, keys);
            assert_eq!(visual_marks(&ed), (s, e), "keys={keys}");
        }
    }

    #[test]
    fn visual_marks_join_and_undo() {
        let mut e = editor_with("abcdef\nghijkl\nmnopqr");
        feed(&mut e, "0jvj<Esc>2G0J");
        assert_eq!(visual_marks(&e), ((1, 0), (1, 7)));
        let mut e = editor_with("abcdef\nghijkl\nmnopqr");
        feed(&mut e, "0jvjll<Esc>2G0J");
        assert_eq!(visual_marks(&e), ((1, 0), (1, 9)));
        let mut e = editor_with("abc\ndef\nghi");
        feed(&mut e, "0vjll<Esc>gg2J");
        assert_eq!(visual_marks(&e), ((0, 0), (0, 6)));

        let mut e = editor_with("abcdef\nghijkl\nmnopqr");
        feed(&mut e, "0vjll<Esc>2G0dd");
        assert_eq!(visual_marks(&e), ((0, 0), (1, 2)));
        let mut e = editor_with("abcdef\nghijkl\nmnopqr");
        feed(&mut e, "2Gvjll<Esc>ggdd");
        assert_eq!(visual_marks(&e), ((0, 0), (1, 2)));

        let mut e = editor_with("abcdef\nghijkl\nmnopqr");
        feed(&mut e, "0jvjll<Esc>ggddu");
        assert_eq!(visual_marks(&e), ((1, 0), (2, 2)));
        feed(&mut e, "<C-r>");
        assert_eq!(visual_marks(&e), ((0, 0), (1, 2)));

        let mut e = editor_with("abcdef\nghijkl\nmnopqr");
        feed(&mut e, "0vjll<Esc>ggxu");
        assert_eq!(visual_marks(&e), ((0, 0), (1, 2)));
    }

    #[test]
    fn op_marks_undo_redo() {
        let c = "abcdef\ncdef\nghij\nqrst";
        let cases: &[(&str, (usize, usize), (usize, usize))] = &[
            ("xu", (0, 0), (0, 0)),
            ("xu<C-r>", (0, 0), (0, 0)),
            ("2Gxu", (1, 0), (1, 0)),
            ("ddu", (0, 0), (0, 0)),
            ("2Gddu", (1, 0), (1, 0)),
            ("3Gddu", (2, 0), (2, 0)),
            ("4Gddu", (2, 0), (3, 0)),
            ("4Gddu<C-r>", (2, 0), (2, 0)),
            ("iXY<Esc>u", (0, 0), (0, 0)),
            ("ox<Esc>u", (1, 0), (1, 0)),
            ("Ju", (0, 0), (1, 0)),
        ];
        for &(keys, s, e) in cases {
            let mut ed = editor_with(c);
            feed(&mut ed, keys);
            assert_eq!(op_marks(&ed), (s, e), "keys={keys}");
        }
    }

    #[test]
    fn vim_pattern_translation() {
        assert_eq!(vim_pattern_to_rust("foo\\|bar"), "foo|bar");
        assert_eq!(vim_pattern_to_rust("a\\+"), "a+");
        assert_eq!(vim_pattern_to_rust("a+b"), "a\\+b");
        assert_eq!(vim_pattern_to_rust("\\(abc\\)\\1"), "(abc)\\1");
        assert_eq!(vim_pattern_to_rust("a\\{2,3}"), "a{2,3}");
        assert_eq!(vim_pattern_to_rust("\\<foo\\>"), "\\bfoo\\b");
        assert_eq!(vim_pattern_to_rust("\\va+b"), "a+b");
        assert_eq!(vim_pattern_to_rust("\\Va.b"), "a\\.b");
        assert_eq!(vim_pattern_to_rust("\\d"), "[0-9]");
    }

    #[test]
    fn search_multiline_highlight() {
        let mut editor = editor_with("foo\nbar\nbaz\n");
        editor.last_search = "foo\\nbar".to_string();
        editor.search_re = Some(
            regex::RegexBuilder::new("foo\\nbar")
                .multi_line(true)
                .build()
                .unwrap(),
        );
        editor.search_highlight = true;
        assert!(editor.search_from_cursor(false));
        assert_eq!((editor.cursor_row, editor.cursor_col), (0, 0));
        let highlights = editor.search_highlights();
        assert_eq!(highlights[0], vec![(0, 3)]);
        assert_eq!(highlights[1], vec![(0, 3)]);
        assert!(highlights[2].is_empty());
    }
}
