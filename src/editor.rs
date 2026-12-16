use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use crate::buffer::Buffer;
use crate::history::History;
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}

pub struct Editor {
    pub buffer: Buffer,
    pub mode: Mode,
    pub cursor_row: usize,
    pub cursor_col: usize,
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
    pending_text_obj: Option<(char, bool, usize)>,
    block_insert_rows: Option<(usize, usize, usize)>,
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
    visual_text_obj_req: Option<(bool, usize, usize)>,
    op_g_pending: Option<(Operator, usize, usize, usize)>,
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
    op_count_digits: bool,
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
        Ok(Self {
            buffer: Buffer::open(file)?,
            mode: Mode::Normal,
            cursor_row: 0,
            cursor_col: 0,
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
            pending_text_obj: None,
            block_insert_rows: None,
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
        })
    }

    pub fn handle_key(&mut self, key: Key) {
        let before = self.mode;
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
        if let Some((op, count, srow, scol)) = self.op_g_pending.take() {
            if let Key::Char(c) = key {
                let start = Pos { row: srow, col: scol };
                let (which, big) = match c {
                    'e' => ('e', false),
                    'E' => ('E', true),
                    _ => return,
                };
                let _ = which;
                let end = self.word_back_end_pos(start, count, big);
                self.apply_operator_range(op, Key::Char(c), count, start, end, true);
            }
            return;
        }
        if self.find_req.is_some() {
            if let Some(req) = self.find_req.take() {
                if let Key::Char(target) = key {
                    self.execute_find(req, target);
                }
            }
            if self.mode != before {
                self.queue_event_with("mode_change", mode_name(self.mode));
            }
            return;
        }
        if self.text_obj_req.is_some() {
            if let Some(req) = self.text_obj_req.take() {
                if let Key::Char(obj) = key {
                    self.execute_text_obj(req, obj);
                }
            }
            if self.mode != before {
                self.queue_event_with("mode_change", mode_name(self.mode));
            }
            return;
        }
        if let Some((around, srow, scol)) = self.visual_text_obj_req.take() {
            if let Key::Char(obj) = key {
                if let Some((lo, hi, _)) = self.text_obj_range(Pos { row: srow, col: scol }, obj, around, 1) {
                    self.visual_anchor = Some(lo);
                    self.cursor_row = hi.row;
                    self.cursor_col = hi.col;
                    self.mode = Mode::Visual;
                }
            }
            if self.mode != before {
                self.queue_event_with("mode_change", mode_name(self.mode));
            }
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
        if self.mode != before {
            self.queue_event_with("mode_change", mode_name(self.mode));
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
                    self.buffer.set_path(PathBuf::from(path));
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
        match key {
            Key::Esc | Key::Ctrl('v') => {
                self.mode = Mode::Normal;
                self.visual_anchor = None;
            }
            Key::Ctrl('q') => self.should_quit = true,
            Key::Char('h') | Key::Left => self.move_left_normal(),
            Key::Char('j') | Key::Down => self.move_down(),
            Key::Char('k') | Key::Up => self.move_up(),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right_normal(),
            Key::Char('0') | Key::Home => self.cursor_col = 0,
            Key::Char('$') | Key::End => self.cursor_col = self.line_len().saturating_sub(1),
            Key::Char('G') => {
                self.cursor_row = self.buffer.line_count().saturating_sub(1);
                self.clamp_cursor_col();
            }
            Key::Char('g') => {
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            Key::Char('d') | Key::Char('x') => self.visual_block_operator(Operator::Delete),
            Key::Char('y') => self.visual_block_operator(Operator::Yank),
            Key::Char('c') => self.visual_block_operator(Operator::Change),
            Key::Char('p') | Key::Char('P') => self.visual_block_put(),
            Key::Char('I') => self.visual_block_insert(true),
            Key::Char('A') => self.visual_block_insert(false),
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
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        for (i, text) in lines.iter().enumerate() {
            let row = top + i;
            if row >= self.buffer.line_count() {
                self.buffer.append_line(String::new());
            }
            self.buffer.insert_str(row, left, text);
        }
        self.history.seal();
    }

    fn visual_block_insert(&mut self, before: bool) {
        let Some((top, bottom, left, right)) = self.visual_block_bounds() else {
            self.mode = Mode::Normal;
            return;
        };
        let col = if before { left } else { right + 1 };
        self.visual_anchor = None;
        self.mode = Mode::Insert;
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        self.cursor_row = top;
        self.cursor_col = col.min(self.line_len());
        self.block_insert_rows = Some((top, bottom, col));
        self.insert_keys = Some(Vec::new());
    }

    pub fn visual_block_bounds(&self) -> Option<(usize, usize, usize, usize)> {
        let anchor = self.visual_anchor?;
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        let (from, to) = order(anchor, cursor);
        Some((from.row, to.row, from.col, to.col))
    }

    fn visual_block_operator(&mut self, op: Operator) {
        let Some((top, bottom, left, right)) = self.visual_block_bounds() else {
            self.mode = Mode::Normal;
            return;
        };
        self.visual_anchor = None;
        self.mode = Mode::Normal;
        let right = right + 1;
        match op {
            Operator::Yank => {
                let mut lines = Vec::new();
                for row in top..=bottom {
                    let chars: Vec<char> = self.buffer.line(row).chars().collect();
                    let lo = left.min(chars.len());
                    let hi = right.min(chars.len());
                    lines.push(chars[lo..hi].iter().collect());
                }
                self.store_register(Register::Block(lines));
                self.cursor_row = top;
                self.cursor_col = left;
                self.clamp_cursor_col();
                self.status = "yanked".to_string();
            }
            Operator::Delete | Operator::Change => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                let mut removed = Vec::new();
                for row in top..=bottom {
                    let chars: Vec<char> = self.buffer.line(row).chars().collect();
                    let lo = left.min(chars.len());
                    let hi = right.min(chars.len());
                    removed.push(chars[lo..hi].iter().collect::<String>());
                    for _ in 0..hi.saturating_sub(lo) {
                        self.buffer.delete_char_at(row, lo);
                    }
                }
                self.store_register(Register::Block(removed));
                self.cursor_row = top;
                self.cursor_col = left;
                self.clamp_cursor_col();
                if op == Operator::Change {
                    self.mode = Mode::Insert;
                    self.insert_keys = Some(Vec::new());
                    self.block_insert_rows = Some((top, bottom, left));
                } else {
                    self.history.seal();
                }
            }
            Operator::ToggleCase | Operator::Upper | Operator::Lower => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                for row in top..=bottom {
                    let len = self.line_len_at(row);
                    let lo = left.min(len);
                    let hi = right.min(len);
                    if hi > lo {
                        self.case_change_range(op, Pos { row, col: lo }, Pos { row, col: hi - 1 });
                    }
                }
                self.cursor_row = top;
                self.cursor_col = left;
                self.clamp_cursor_col();
                self.history.seal();
            }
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
        match key {
            Key::Esc | Key::Char('V') => {
                self.mode = Mode::Normal;
                self.visual_anchor = None;
            }
            Key::Ctrl('q') => self.should_quit = true,
            Key::Char('h') | Key::Left => self.move_left_normal(),
            Key::Char('j') | Key::Down => self.move_down(),
            Key::Char('k') | Key::Up => self.move_up(),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right_normal(),
            Key::Char('G') => {
                self.cursor_row = self.buffer.line_count().saturating_sub(1);
                self.clamp_cursor_col();
            }
            Key::Char('g') => {
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            Key::Char('d') | Key::Char('x') => self.visual_line_operator(Operator::Delete),
            Key::Char('y') => self.visual_line_operator(Operator::Yank),
            Key::Char('c') => self.visual_line_operator(Operator::Change),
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
        self.apply_linewise(op, from.row, to.row - from.row + 1);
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
        match key {
            Key::Esc | Key::Char('v') => {
                self.mode = Mode::Normal;
                self.visual_anchor = None;
            }
            Key::Ctrl('q') => self.should_quit = true,
            Key::Char('h') | Key::Left => self.move_left_normal(),
            Key::Char('j') | Key::Down => self.move_down(),
            Key::Char('k') | Key::Up => self.move_up(),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right_normal(),
            Key::Char('w') => self.move_word_forward(),
            Key::Char('b') => self.move_word_backward(),
            Key::Char('e') => self.move_word_end(),
            Key::Char('f') | Key::Char('F') | Key::Char('t') | Key::Char('T') => {
                if let Key::Char(kind) = key {
                    self.find_req = Some(FindReq {
                        kind,
                        count: 1,
                        op: None,
                        start: Pos { row: self.cursor_row, col: self.cursor_col },
                    });
                }
            }
            Key::Char('0') | Key::Home => self.cursor_col = 0,
            Key::Char('$') | Key::End => self.cursor_col = self.line_len().saturating_sub(1),
            Key::Char('G') => {
                self.cursor_row = self.buffer.line_count().saturating_sub(1);
                self.clamp_cursor_col();
            }
            Key::Char('g') => {
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            Key::Char('d') | Key::Char('x') => self.visual_operator(Operator::Delete),
            Key::Char('y') => self.visual_operator(Operator::Yank),
            Key::Char('c') => self.visual_operator(Operator::Change),
            Key::Char('i') | Key::Char('a') => {
                let around = key == Key::Char('a');
                self.visual_text_obj_req = Some((around, self.cursor_row, self.cursor_col));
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

    fn visual_operator(&mut self, op: Operator) {
        let Some(anchor) = self.visual_anchor.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let cursor = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };
        self.mode = Mode::Normal;
        self.apply_charwise(op, anchor, cursor);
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
            let current = self.pending.op_count.unwrap_or(0);
            if !self.pending.op_count_digits {
                self.pending.op_count = Some(digit);
                self.pending.op_count_digits = true;
            } else {
                self.pending.op_count = Some(current * 10 + digit);
            }
            return;
        }

        let count = self.pending.count.take();
        let pending_g = std::mem::take(&mut self.pending.g);

        if std::mem::take(&mut self.pending.match_pending) {
            if let Key::Char(m) = key {
                if let Some(op) = self.pending.op.take() {
                    let n = self.pending.op_count.take().unwrap_or(1);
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
            Key::Char('0') | Key::Home => self.cursor_col = 0,
            Key::Char('$') | Key::End => self.cursor_col = self.line_len().saturating_sub(1),
            Key::Char('G') => {
                self.cursor_row = self.buffer.line_count().saturating_sub(1);
                self.clamp_cursor_col();
            }
            Key::Char('g') if pending_g => {
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            Key::Char('e') if pending_g => {
                let pos = self.word_back_end_pos(
                    Pos { row: self.cursor_row, col: self.cursor_col },
                    count.unwrap_or(1),
                    false,
                );
                self.cursor_row = pos.row;
                self.cursor_col = pos.col;
            }
            Key::Char('E') if pending_g => {
                let pos = self.word_back_end_pos(
                    Pos { row: self.cursor_row, col: self.cursor_col },
                    count.unwrap_or(1),
                    true,
                );
                self.cursor_row = pos.row;
                self.cursor_col = pos.col;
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
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.buffer.split_line(self.cursor_row, self.line_len());
                self.cursor_row += 1;
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('O') => {
                self.insert_entry = Some(Key::Char('O'));
                self.insert_repeat = count.unwrap_or(1);
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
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
            Key::Char('p') => self.put(count.unwrap_or(1), true),
            Key::Char('P') => self.put(count.unwrap_or(1), false),
            Key::Char('w') => self.move_word_forward_n(count.unwrap_or(1)),
            Key::Char('b') => self.move_word_backward_n(count.unwrap_or(1)),
            Key::Char('e') => self.move_word_end_n(count.unwrap_or(1)),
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
            Key::Char('n') => self.search_next(self.search_backwards),
            Key::Char('N') => self.search_next(!self.search_backwards),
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
        self.pending.op_count_digits = false;
    }

    fn clear_pending(&mut self) {
        self.pending.op = None;
        self.pending.op_count = None;
        self.pending.op_count_digits = false;
        self.pending.count = None;
    }

    fn handle_operator_key(&mut self, op: Operator, key: Key, count: Option<usize>) {
        let op_count = self.pending.op_count;
        let effective = match (op_count, count) {
            (Some(a), Some(b)) => a * b,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => 1,
        };

        if key == Key::Esc {
            self.clear_pending();
            return;
        }

        if let Key::Char(ch) = key
            && ch == op.repeat_key()
        {
            self.clear_pending();
            self.apply_linewise(op, self.cursor_row, effective);
            self.record_op(op, key, effective);
            return;
        }

        self.clear_pending();

        let start = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };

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
            let (from, to) = if target < start.row {
                (target, start.row)
            } else {
                (start.row, target)
            };
            self.apply_linewise(op, from, to - from + 1);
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
        self.apply_operator_range(op, Key::Char('%'), count, start, cur, true);
    }

    fn execute_find(&mut self, req: FindReq, target: char) {
        self.last_find = Some((req.kind, target));
        let forward = matches!(req.kind, 'f' | 't');
        let Some(landed) = self.find_target(req.start, req.kind, target, req.count) else {
            if req.op.is_none() {
                self.status = format!("pattern not found: {target}");
            }
            return;
        };
        match req.op {
            None => {
                self.cursor_row = landed.row;
                self.cursor_col = landed.col;
            }
            Some(op) => {
                let (end, inclusive) = if forward {
                    (landed, true)
                } else {
                    (landed, false)
                };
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
                    Operator::ToggleCase | Operator::Upper | Operator::Lower => {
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
        } else {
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
                    self.apply_linewise(op, lo.row, hi.row - lo.row + 1);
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
        if op == Operator::Delete && lo.row != hi.row {
            let chars: Vec<char> = self.buffer.line(hi.row).chars().collect();
            let mut col = hi.col + usize::from(inclusive);
            while col < chars.len() && chars[col].is_whitespace() {
                col += 1;
            }
            if col >= chars.len() && self.in_indent(lo) {
                self.apply_linewise(op, lo.row, hi.row - lo.row + 1);
                self.record_op(op, key, count);
                return;
            }
        }
        self.apply_charwise(op, lo, hi);
        self.record_op(op, key, count);
    }

    fn record_op(&mut self, op: Operator, key: Key, count: usize) {
        match op {
            Operator::Yank => {}
            Operator::Change => self.pending_change_key = Some((key, count)),
            Operator::Delete | Operator::ToggleCase | Operator::Upper | Operator::Lower => {
                self.last_change = Some(Recorded::OpMotion { op, key, count });
            }
        }
    }

    fn execute_text_obj(&mut self, req: TextObjReq, obj: char) {
        let cur = Pos { row: req.start_row, col: req.start_col };
        let Some((lo, hi, linewise)) = self.text_obj_range(cur, obj, req.around, req.count) else {
            return;
        };
        if linewise {
            self.apply_linewise(req.op, lo.row, hi.row - lo.row + 1);
            self.record_text_obj(req, obj);
            return;
        }
        self.apply_charwise(req.op, lo, hi);
        self.record_text_obj(req, obj);
    }

    fn record_text_obj(&mut self, req: TextObjReq, obj: char) {
        match req.op {
            Operator::Delete | Operator::ToggleCase | Operator::Upper | Operator::Lower => {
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
        obj: char,
        around: bool,
        count: usize,
    ) -> Option<(Pos, Pos, bool)> {
        match obj {
            'w' => self.word_text_obj(cur, around, false),
            'W' => self.word_text_obj(cur, around, true),
            '"' => self.quote_text_obj(cur, '"', around),
            '\'' => self.quote_text_obj(cur, '\'', around),
            '`' => self.quote_text_obj(cur, '`', around),
            '(' | ')' | 'b' => self.bracket_text_obj(cur, '(', ')', around),
            '[' | ']' => self.bracket_text_obj(cur, '[', ']', around),
            '{' | '}' | 'B' => self.bracket_text_obj(cur, '{', '}', around),
            '<' | '>' => self.bracket_text_obj(cur, '<', '>', around),
            'p' => self.paragraph_text_obj(cur, around, count),
            _ => None,
        }
    }

    fn word_text_obj(&self, cur: Pos, around: bool, big: bool) -> Option<(Pos, Pos, bool)> {
        let line: Vec<char> = self.buffer.line(cur.row).chars().collect();
        if line.is_empty() {
            return None;
        }
        let class = |ch: char| -> u8 {
            if ch.is_whitespace() {
                0
            } else if big || !(ch.is_alphanumeric() || ch == '_') {
                1
            } else {
                2
            }
        };
        let col = cur.col.min(line.len() - 1);
        let mut start = col;
        let mut end = col;
        if class(line[col]) == 0 {
            while start > 0 && class(line[start]) == 0 && start > 0 {
                start -= 1;
            }
            if class(line[start]) == 0 {
                return None;
            }
            while end + 1 < line.len() && class(line[end + 1]) == 0 {
                end += 1;
            }
            if around {
                while end + 1 < line.len() && class(line[end + 1]) == 0 {
                    end += 1;
                }
                return Some((Pos { row: cur.row, col: start }, Pos { row: cur.row, col: end }, false));
            }
            return Some((Pos { row: cur.row, col: start }, Pos { row: cur.row, col: end }, false));
        }
        let target = class(line[col]);
        while start > 0 && class(line[start - 1]) == target {
            start -= 1;
        }
        while end + 1 < line.len() && class(line[end + 1]) == target {
            end += 1;
        }
        if around {
            let mut tail = end;
            while tail + 1 < line.len() && class(line[tail + 1]) == 0 {
                tail += 1;
            }
            if tail != end {
                end = tail;
            } else {
                while start > 0 && class(line[start - 1]) == 0 {
                    start -= 1;
                }
            }
        }
        Some((Pos { row: cur.row, col: start }, Pos { row: cur.row, col: end }, false))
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
        for _ in 0..count {
            let Some(t) = self.match_pair_pos(cur) else {
                return;
            };
            cur = t;
            if self.char_at(cur) == target {
                break;
            }
        }
        self.cursor_row = cur.row;
        self.cursor_col = cur.col;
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
            Key::Char('l') | Key::Right | Key::Char(' ') => {
                let len = self.line_len_at(start.row);
                let target = (start.col + count).min(len);
                Some((Pos { row: start.row, col: target }, false))
            }
            Key::Char('0') | Key::Home => Some((Pos { row: start.row, col: 0 }, false)),
            Key::Char('$') | Key::End => {
                let len = self.line_len_at(start.row);
                Some((Pos { row: start.row, col: len.saturating_sub(1) }, true))
            }
            Key::Char('w') => {
                if op == Operator::Change && !self.is_blank_at(start) {
                    let end = self.word_end_pos(start, count, true);
                    let (pos, _) = self.adjust_cursor(start, end);
                    Some((pos, true))
                } else {
                    let end = self.word_forward_pos(start, count);
                    Some(self.adjust_cursor(start, end))
                }
            }
            Key::Char('b') => {
                let end = self.word_backward_pos(start, count);
                Some((end, false))
            }
            Key::Char('e') => {
                let end = self.word_end_pos(start, count, false);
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
            .map(|first| pos.col < first)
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

    fn char_class(&self, pos: Pos) -> u8 {
        match self.buffer.line(pos.row).chars().nth(pos.col) {
            None => 0,
            Some(ch) if ch.is_whitespace() => 0,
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

    fn word_forward_pos(&self, start: Pos, count: usize) -> Pos {
        let mut pos = start;
        for i in 0..count {
            let sclass = self.char_class(pos);
            let last_line = pos.row + 1 >= self.buffer.line_count();
            let Some(mut next) = self.inc_pos(pos) else {
                return pos;
            };
            if next.row > pos.row && last_line {
                return pos;
            }
            let crossed = next.row > pos.row;
            if crossed && i + 1 == count {
                return next;
            }
            pos = next;
            if sclass != 0 {
                loop {
                    if self.char_class(pos) != sclass {
                        break;
                    }
                    match self.inc_pos(pos) {
                        Some(n) => {
                            if n.row > pos.row && i + 1 == count {
                                next = n;
                                let _ = next;
                                return n;
                            }
                            pos = n;
                        }
                        None => return pos,
                    }
                }
            }
            loop {
                if self.char_class(pos) != 0 {
                    break;
                }
                if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                    break;
                }
                match self.inc_pos(pos) {
                    Some(n) => {
                        if n.row > pos.row && i + 1 == count {
                            return n;
                        }
                        pos = n;
                    }
                    None => return pos,
                }
            }
        }
        pos
    }

    fn word_backward_pos(&self, start: Pos, count: usize) -> Pos {
        let mut pos = start;
        for _ in 0..count {
            let sclass = self.char_class(pos);
            let Some(prev) = self.dec_pos(pos) else {
                return pos;
            };
            pos = prev;
            if sclass == 0 || sclass == self.char_class(pos) {
                loop {
                    if self.char_class(pos) != 0 {
                        break;
                    }
                    if pos.col == 0 && self.line_len_at(pos.row) == 0 {
                        return pos;
                    }
                    match self.dec_pos(pos) {
                        Some(n) => pos = n,
                        None => return pos,
                    }
                }
                let cls = self.char_class(pos);
                while self.char_class(pos) == cls && cls != 0 {
                    match self.dec_pos(pos) {
                        Some(n) => pos = n,
                        None => return pos,
                    }
                }
                if let Some(n) = self.inc_pos(pos) {
                    pos = n;
                }
            }
        }
        pos
    }

    fn word_end_pos(&self, start: Pos, count: usize, stop: bool) -> Pos {
        let mut pos = start;
        let mut stop = stop;
        for _ in 0..count {
            let sclass = self.char_class(pos);
            let Some(next) = self.inc_pos(pos) else {
                return pos;
            };
            pos = next;
            if self.char_class(pos) == sclass && sclass != 0 {
                while self.char_class(pos) == sclass {
                    match self.inc_pos(pos) {
                        Some(n) => pos = n,
                        None => return self.dec_pos(pos).unwrap_or(pos),
                    }
                }
            } else if !stop || sclass == 0 {
                while self.char_class(pos) == 0 {
                    match self.inc_pos(pos) {
                        Some(n) => pos = n,
                        None => return self.dec_pos(pos).unwrap_or(pos),
                    }
                }
                let cls = self.char_class(pos);
                while self.char_class(pos) == cls {
                    match self.inc_pos(pos) {
                        Some(n) => pos = n,
                        None => return self.dec_pos(pos).unwrap_or(pos),
                    }
                }
            }
            if let Some(p) = self.dec_pos(pos) {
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
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        let col = self.cursor_col;
        let mut joined = count.saturating_sub(1).max(1);
        while joined > 0 && self.cursor_row + 1 < self.buffer.line_count() {
            let next = self.buffer.line(self.cursor_row + 1).to_string();
            let next = next.trim_start().to_string();
            self.buffer.insert_str(self.cursor_row, self.line_len(), &next);
            self.buffer.delete_line(self.cursor_row + 1);
            joined -= 1;
        }
        self.cursor_col = col;
        self.clamp_cursor_col();
        self.history.seal();
    }

    fn apply_linewise(&mut self, op: Operator, start_row: usize, count: usize) {
        if matches!(op, Operator::ToggleCase | Operator::Upper | Operator::Lower) {
            self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
            let last = (start_row + count).min(self.buffer.line_count());
            let mut row = start_row;
            while row < last {
                let len = self.line_len_at(row);
                if len > 0 {
                    self.case_change_range(op, Pos { row, col: 0 }, Pos { row, col: len - 1 });
                }
                row += 1;
            }
            self.cursor_row = start_row.min(self.buffer.line_count().saturating_sub(1));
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
            }
            Operator::Delete => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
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
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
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
                if !single_cleared {
                    self.buffer.insert_lines(start_row, &[String::new()]);
                }
                self.cursor_row = start_row;
                self.cursor_col = 0;
                self.mode = Mode::Insert;
                self.insert_keys = Some(Vec::new());
            }
            Operator::ToggleCase | Operator::Upper | Operator::Lower => {}
        }
    }

    fn apply_charwise(&mut self, op: Operator, start: Pos, end: Pos) {
        if matches!(op, Operator::ToggleCase | Operator::Upper | Operator::Lower) {
            let (from, to) = order(start, end);
            self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
            self.case_change_range(op, from, to);
            self.cursor_row = from.row;
            self.cursor_col = from.col;
            self.clamp_cursor_col();
            self.history.seal();
            return;
        }
        let (from, to) = order(start, end);
        let text = self.range_text(from, to);
        if text.is_empty() {
            return;
        }

        match op {
            Operator::Yank => {
                self.store_register(Register::Charwise(text));
                self.status = "yanked".to_string();
            }
            Operator::Delete => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.store_register(Register::Charwise(text));
                self.delete_range(from, to);
                self.cursor_row = from.row;
                self.cursor_col = from.col;
                self.clamp_cursor_col();
                self.history.seal();
            }
            Operator::Change => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.store_register(Register::Charwise(text));
                self.delete_range(from, to);
                self.cursor_row = from.row;
                self.cursor_col = from.col;
                self.mode = Mode::Insert;
                self.insert_keys = Some(Vec::new());
            }
            Operator::ToggleCase | Operator::Upper | Operator::Lower => {}
        }
    }

    fn range_text(&self, from: Pos, to: Pos) -> String {
        if from.row == to.row {
            let chars: Vec<char> = self.buffer.line(from.row).chars().collect();
            let hi = (to.col + 1).min(chars.len());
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
        let hi = (to.col + 1).min(last.len());
        out.extend(&last[..hi]);
        out
    }

    fn delete_range(&mut self, from: Pos, to: Pos) {
        if from.row == to.row {
            let count = self.range_text(from, to).chars().count();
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
        let suffix_start = (to.col + 1).min(last_chars.len());
        let suffix: String = last_chars[suffix_start..].iter().collect();
        for row in (from.row..=to.row).rev() {
            self.buffer.delete_line(row);
        }
        self.buffer.insert_lines(from.row, &[format!("{prefix}{suffix}")]);
    }

    fn finish_block_insert(&mut self) {
        let Some((top, bottom, col)) = self.block_insert_rows.take() else {
            return;
        };
        let chars: Vec<char> = self.buffer.line(top).chars().collect();
        let end = self.cursor_col.min(chars.len());
        if end <= col || col >= chars.len() {
            return;
        }
        let text: String = chars[col..end].iter().collect();
        for row in top + 1..=bottom {
            if row >= self.buffer.line_count() {
                break;
            }
            let len = self.buffer.line(row).chars().count();
            let at = col.min(len);
            self.buffer.insert_str(row, at, &text);
        }
    }

    fn handle_insert(&mut self, key: Key) {
        if key == Key::Esc {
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
            self.history.seal();
            self.mode = Mode::Normal;
            self.clamp_cursor_col();
            if let Some(keys) = self.insert_keys.take() {
                if !keys.is_empty() {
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
                }
            }
            self.pending_change_key = None;
            self.pending_change_find = None;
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
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.insert_char(ch);
            }
            Key::Enter => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.newline();
            }
            Key::Backspace => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.backspace();
            }
            Key::Delete => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.delete_forward();
            }
            Key::Left => self.move_left(),
            Key::Right => self.move_right(),
            Key::Up => self.move_up(),
            Key::Down => self.move_down(),
            Key::Home => self.cursor_col = 0,
            Key::End => self.cursor_col = self.line_len(),
            Key::Tab => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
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
                        self.search_next(self.search_backwards);
                    }
                } else {
                    match regex::Regex::new(&pattern) {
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
                    self.buffer.set_path(PathBuf::from(path));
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
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.buffer.split_line(self.cursor_row, self.line_len());
                self.cursor_row += 1;
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('O') => {
                self.insert_repeat = count;
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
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
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        self.mode = Mode::Insert;
        self.insert_keys = Some(Vec::new());
    }

    fn line_len(&self) -> usize {
        self.buffer.line(self.cursor_row).chars().count()
    }

    fn first_non_blank(&self) -> usize {
        self.buffer
            .line(self.cursor_row)
            .chars()
            .position(|ch| !ch.is_whitespace())
            .unwrap_or_else(|| self.line_len())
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
        let end = (self.cursor_col + count).min(len);
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        for col in self.cursor_col..end {
            self.buffer.delete_char_at(self.cursor_row, col);
            self.buffer.insert_char(self.cursor_row, col, ch);
        }
        self.cursor_col = end.saturating_sub(1);
        self.history.seal();
    }

    fn join_lines(&mut self, count: usize) {
        if self.cursor_row + 1 >= self.buffer.line_count() {
            return;
        }
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        let mut joined = count.saturating_sub(1).max(1);
        let mut first = true;
        while joined > 0 && self.cursor_row + 1 < self.buffer.line_count() {
            let next = self.buffer.line(self.cursor_row + 1).to_string();
            let next = next.trim_start().to_string();
            let cur_len = self.line_len();
            if cur_len > 0 && !next.is_empty() {
                self.buffer.insert_str(self.cursor_row, cur_len, " ");
            }
            self.buffer.insert_str(self.cursor_row, self.line_len(), &next);
            self.buffer.delete_line(self.cursor_row + 1);
            if first {
                self.cursor_col = cur_len.min(self.line_len().saturating_sub(1));
                first = false;
            }
            joined -= 1;
        }
        self.history.seal();
    }

    fn case_change_range(&mut self, op: Operator, from: Pos, to: Pos) {
        let mut row = from.row;
        while row <= to.row && row < self.buffer.line_count() {
            let chars: Vec<char> = self.buffer.line(row).chars().collect();
            let start_col = if row == from.row { from.col.min(chars.len()) } else { 0 };
            let end_col = if row == to.row { (to.col + 1).min(chars.len()) } else { chars.len() };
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
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        let mut col = self.cursor_col;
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
            col += swapped.chars().count();
            if col >= self.line_len() {
                col = self.line_len().saturating_sub(1);
                break;
            }
        }
        self.cursor_col = col;
        self.history.seal();
    }

    fn delete_forward_n(&mut self, count: usize) {
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
        for _ in 0..count {
            self.delete_forward();
        }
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
        }
    }

    fn put(&mut self, count: usize, after: bool) {
        let Some(reg) = self.read_register() else {
            self.status = "nothing in register".to_string();
            return;
        };
        self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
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
            }
            Register::Charwise(text) => {
                let text = text.repeat(count);
                let len = self.line_len();
                let at = if after {
                    (self.cursor_col + 1).min(len)
                } else {
                    self.cursor_col
                };
                self.buffer.insert_str(self.cursor_row, at, &text);
                self.cursor_col = at + text.chars().count();
                self.clamp_cursor_col();
            }
            Register::Block(lines) => {
                let col = if after {
                    (self.cursor_col + 1).min(self.line_len())
                } else {
                    self.cursor_col
                };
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
            }
        }
        self.history.seal();
    }

    fn move_word_forward_n(&mut self, count: usize) {
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let end = self.word_forward_pos(start, count);
        let (pos, _) = self.adjust_cursor(start, end);
        self.cursor_row = pos.row;
        self.cursor_col = pos.col;
    }

    fn move_word_forward(&mut self) {
        self.move_word_forward_n(1);
    }

    fn move_word_backward_n(&mut self, count: usize) {
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let end = self.word_backward_pos(start, count);
        self.cursor_row = end.row;
        self.cursor_col = end.col;
    }

    fn move_word_backward(&mut self) {
        self.move_word_backward_n(1);
    }

    fn move_word_end_n(&mut self, count: usize) {
        let start = Pos { row: self.cursor_row, col: self.cursor_col };
        let end = self.word_end_pos(start, count, false);
        let (pos, _) = self.adjust_cursor(start, end);
        self.cursor_row = pos.row;
        self.cursor_col = pos.col;
    }

    fn move_word_end(&mut self) {
        self.move_word_end_n(1);
    }

    pub fn search_matches(&self, row: usize) -> Vec<(usize, usize)> {
        if !self.search_highlight {
            return Vec::new();
        }
        let Some(re) = self.search_re.as_ref() else {
            return Vec::new();
        };
        let line = self.buffer.line_string(row);
        re.find_iter(&line)
            .map(|m| {
                let start_col = line[..m.start()].chars().count();
                let end_col = line[..m.end()].chars().count();
                (start_col, end_col)
            })
            .collect()
    }

    fn search_next(&mut self, backwards: bool) {
        if self.search_re.is_none() {
            self.status = "no previous search".to_string();
            return;
        }
        self.search_from_cursor(backwards);
    }

    fn search_from_cursor(&mut self, backwards: bool) {
        let Some(re) = self.search_re.clone() else {
            return;
        };
        let total = self.buffer.line_count();
        if total == 0 {
            return;
        }
        let start = self.cursor_row;
        for step in 0..total {
            let row = if backwards {
                (start + total - step) % total
            } else {
                (start + step) % total
            };
            let line = self.buffer.line_string(row);
            let found = if step == 0 {
                let cursor_byte = byte_to_char_start(&line, self.cursor_col);
                if backwards {
                    re.find_iter(&line)
                        .filter(|m| m.start() < cursor_byte)
                        .last()
                        .map(|m| m.start())
                } else {
                    let after = cursor_byte
                        + line[cursor_byte..]
                            .chars()
                            .next()
                            .map(char::len_utf8)
                            .unwrap_or(0);
                    re.find_at(&line, after).map(|m| m.start())
                }
            } else if backwards {
                re.find_iter(&line).last().map(|m| m.start())
            } else {
                re.find(&line).map(|m| m.start())
            };
            if let Some(byte_idx) = found {
                let char_col = line[..byte_idx].chars().count();
                self.cursor_row = row;
                self.cursor_col = char_col;
                return;
            }
        }
        self.status = format!("pattern not found: {}", self.last_search);
    }

    fn undo(&mut self) {
        if self.history.undo(&mut self.buffer, &mut self.cursor_row, &mut self.cursor_col) {
            self.status = "undo".to_string();
            self.clamp_cursor_col();
        } else {
            self.status = "already at oldest change".to_string();
        }
    }

    fn redo(&mut self) {
        if self.history.redo(&mut self.buffer, &mut self.cursor_row, &mut self.cursor_col) {
            self.status = "redo".to_string();
            self.clamp_cursor_col();
        } else {
            self.status = "already at newest change".to_string();
        }
    }

    fn move_up(&mut self) {
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            self.clamp_cursor_col();
        }
    }

    fn move_down(&mut self) {
        if self.cursor_row + 1 < self.buffer.line_count() {
            self.cursor_row += 1;
            self.clamp_cursor_col();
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
        }
    }

    fn move_right_normal(&mut self) {
        let len = self.line_len();
        if self.cursor_col + 1 < len {
            self.cursor_col += 1;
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

    fn page_move(&mut self, dir: isize) {
        let step = 20isize;
        let target = self.cursor_row as isize + dir * step;
        let max = self.buffer.line_count().saturating_sub(1) as isize;
        self.cursor_row = target.clamp(0, max) as usize;
        self.clamp_cursor_col();
    }

    fn clamp_cursor_col(&mut self) {
        let len = self.line_len();
        if self.mode == Mode::Normal {
            self.cursor_col = self.cursor_col.min(len.saturating_sub(1));
        } else {
            self.cursor_col = self.cursor_col.min(len);
        }
    }

    fn save(&mut self) {
        self.history.seal();
        if self.buffer.path().is_none() {
            self.mode = Mode::Prompt;
            self.command_line.clear();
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

fn byte_to_char_start(line: &str, char_col: usize) -> usize {
    line.char_indices()
        .nth(char_col)
        .map(|(i, _)| i)
        .unwrap_or(line.len())
}

fn order(a: Pos, b: Pos) -> (Pos, Pos) {
    if a.row < b.row || (a.row == b.row && a.col <= b.col) {
        (a, b)
    } else {
        (b, a)
    }
}
