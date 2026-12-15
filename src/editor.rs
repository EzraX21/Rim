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
}

impl Operator {
    fn key(self) -> char {
        match self {
            Operator::Delete => 'd',
            Operator::Yank => 'y',
            Operator::Change => 'c',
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
    Insert {
        keys: Vec<Key>,
    },
    Action {
        key: Key,
        count: usize,
        arg: Option<char>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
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
    block_insert_rows: Option<(usize, usize, usize)>,
    last_search: String,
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
}

#[derive(Default)]
struct Pending {
    count: Option<usize>,
    g: bool,
    op: Option<Operator>,
    op_count: Option<usize>,
    r: bool,
    reg: bool,
    q: bool,
    at: bool,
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
            block_insert_rows: None,
            last_search: String::new(),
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
            Key::Char('h') | Key::Left => self.move_left(),
            Key::Char('j') | Key::Down => self.move_down(),
            Key::Char('k') | Key::Up => self.move_up(),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right(),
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
            Key::Char('h') | Key::Left => self.move_left(),
            Key::Char('j') | Key::Down => self.move_down(),
            Key::Char('k') | Key::Up => self.move_up(),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right(),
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
            Key::Char('h') | Key::Left => self.move_left(),
            Key::Char('j') | Key::Down => self.move_down(),
            Key::Char('k') | Key::Up => self.move_up(),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right(),
            Key::Char('w') => self.move_word_forward(),
            Key::Char('b') => self.move_word_backward(),
            Key::Char('e') => self.move_word_end(),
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

        let count = self.pending.count.take();
        let pending_g = std::mem::take(&mut self.pending.g);

        if std::mem::take(&mut self.pending.r) {
            if let Key::Char(ch) = key {
                self.replace_char(ch, count.unwrap_or(1));
                self.last_change = Some(Recorded::Action {
                    key: Key::Char('r'),
                    count: count.unwrap_or(1),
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
            match key {
                Key::Char('@') => {
                    if let Some(reg) = self.last_macro {
                        self.replay_macro(reg, count.unwrap_or(1));
                    } else {
                        self.status = "no previous macro".to_string();
                    }
                }
                Key::Char(ch) => self.replay_macro(ch, count.unwrap_or(1)),
                _ => {}
            }
            return;
        }

        if let Some(op) = self.pending.op {
            self.handle_operator_key(op, key, count);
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
            return;
        }

        match key {
            Key::Ctrl('q') => self.should_quit = true,
            Key::Ctrl('s') => self.save(),
            Key::Ctrl('r') => self.redo(),
            Key::Ctrl('u') => self.undo(),
            Key::Char('h') | Key::Left => self.move_left_n(count.unwrap_or(1)),
            Key::Char('j') | Key::Down => self.move_down_n(count.unwrap_or(1)),
            Key::Char('k') | Key::Up => self.move_up_n(count.unwrap_or(1)),
            Key::Char('l') | Key::Right | Key::Char(' ') => self.move_right_n(count.unwrap_or(1)),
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
            Key::Char('g') => self.pending.g = true,
            Key::Char('i') => self.enter_insert(),
            Key::Char('a') => {
                if self.line_len() > 0 {
                    self.cursor_col += 1;
                }
                self.enter_insert();
            }
            Key::Char('A') => {
                self.cursor_col = self.line_len();
                self.enter_insert();
            }
            Key::Char('I') => {
                self.cursor_col = self.first_non_blank();
                self.enter_insert();
            }
            Key::Char('o') => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.buffer.split_line(self.cursor_row, self.line_len());
                self.cursor_row += 1;
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('O') => {
                self.history.snapshot(&self.buffer, self.cursor_row, self.cursor_col);
                self.buffer.insert_lines(self.cursor_row, &[String::new()]);
                self.cursor_col = 0;
                self.enter_insert();
            }
            Key::Char('r') => self.pending.r = true,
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
                self.command_line.clear();
            }
            Key::Char('n') => self.search_next(false),
            Key::Char('N') => self.search_next(true),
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
    }

    fn clear_pending(&mut self) {
        self.pending.op = None;
        self.pending.op_count = None;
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
            && ch == op.key()
        {
            self.clear_pending();
            self.apply_linewise(op, self.cursor_row, effective);
            self.record_op(op, key, effective);
            return;
        }

        self.clear_pending();

        let linewise_motion = matches!(
            key,
            Key::Char('j')
                | Key::Down
                | Key::Char('k')
                | Key::Up
                | Key::Char('G')
        );
        let start = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };

        if !self.apply_motion_key(key, effective) {
            return;
        }

        let end = Pos {
            row: self.cursor_row,
            col: self.cursor_col,
        };

        if linewise_motion {
            let (from, to) = order(start, end);
            self.apply_linewise(op, from.row, to.row - from.row + 1);
            self.record_op(op, key, effective);
            return;
        }

        let mut end = end;
        match key {
            Key::Char('w') => {
                if op == Operator::Change {
                    let mut target = start;
                    target.row = start.row;
                    target.col = self.word_end_from(start);
                    end = target;
                } else if end.row == start.row {
                    let line_len = self.buffer.line(start.row).chars().count();
                    let word_end = self.word_end_from(start);
                    if word_end + 1 >= line_len {
                        end = Pos {
                            row: start.row,
                            col: line_len.saturating_sub(1),
                        };
                    } else if end.col > start.col {
                        end.col -= 1;
                    }
                }
            }
            _ => {}
        }
        self.apply_charwise(op, start, end);
        if op != Operator::Change {
            self.record_op(op, key, effective);
        }
    }

    fn record_op(&mut self, op: Operator, key: Key, count: usize) {
        if op != Operator::Yank {
            self.last_change = Some(Recorded::OpMotion { op, key, count });
        }
    }

    fn word_end_from(&self, start: Pos) -> usize {
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
        let line = self.buffer.line(start.row);
        let len = line.chars().count();
        let mut col = start.col;
        if col < len && line.chars().nth(col).map(is_word).unwrap_or(false) {
            while col + 1 < len && line.chars().nth(col + 1).map(is_word).unwrap_or(false) {
                col += 1;
            }
            return col;
        }
        while col < len && !line.chars().nth(col).map(is_word).unwrap_or(false) {
            col += 1;
        }
        while col < len && line.chars().nth(col).map(is_word).unwrap_or(false) {
            col += 1;
        }
        col.saturating_sub(1).min(len.saturating_sub(1))
    }

    fn apply_motion_key(&mut self, key: Key, count: usize) -> bool {
        match key {
            Key::Char('h') | Key::Left => {
                self.move_left_n(count);
                true
            }
            Key::Char('j') | Key::Down => {
                self.move_down_n(count);
                true
            }
            Key::Char('k') | Key::Up => {
                self.move_up_n(count);
                true
            }
            Key::Char('l') | Key::Right | Key::Char(' ') => {
                self.move_right_n(count);
                true
            }
            Key::Char('0') | Key::Home => {
                self.cursor_col = 0;
                true
            }
            Key::Char('$') | Key::End => {
                self.cursor_col = self.line_len().saturating_sub(1);
                true
            }
            Key::Char('w') => {
                self.move_word_forward_n(count);
                true
            }
            Key::Char('b') => {
                self.move_word_backward_n(count);
                true
            }
            Key::Char('e') => {
                self.move_word_end_n(count);
                true
            }
            Key::Char('G') => {
                self.cursor_row = self.buffer.line_count().saturating_sub(1);
                self.clamp_cursor_col();
                true
            }
            _ => false,
        }
    }

    fn apply_linewise(&mut self, op: Operator, start_row: usize, count: usize) {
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
        }
    }

    fn apply_charwise(&mut self, op: Operator, start: Pos, end: Pos) {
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
            self.history.seal();
            self.mode = Mode::Normal;
            self.clamp_cursor_col();
            if let Some(keys) = self.insert_keys.take() {
                if !keys.is_empty() {
                    self.last_change = Some(Recorded::Insert { keys });
                }
            }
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
                for _ in 0..4 {
                    self.insert_char(' ');
                }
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
                        self.search_next(false);
                    }
                } else {
                    match regex::Regex::new(&pattern) {
                        Ok(re) => {
                            self.last_search = pattern;
                            self.search_re = Some(re);
                            self.search_highlight = true;
                            self.search_from_cursor(false);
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
        let mut joined = count;
        while joined > 0 && self.cursor_row + 1 < self.buffer.line_count() {
            let next = self.buffer.line(self.cursor_row + 1).to_string();
            let next = next.trim_start().to_string();
            let cur_len = self.line_len();
            if cur_len > 0 && !next.is_empty() {
                self.buffer.insert_str(self.cursor_row, cur_len, " ");
            }
            self.buffer.insert_str(self.cursor_row, self.line_len(), &next);
            self.buffer.delete_line(self.cursor_row + 1);
            joined -= 1;
        }
        self.history.seal();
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
            } else {
                self.named_registers.insert(name, reg);
            }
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
            Recorded::Insert { keys } => {
                self.mode = Mode::Insert;
                self.insert_keys = Some(keys.clone());
                for k in keys {
                    self.handle_insert(k);
                }
                self.handle_insert(Key::Esc);
            }
            Recorded::Action { key, count, arg } => match key {
                Key::Char('x') => self.delete_forward_n(count),
                Key::Char('J') => self.join_lines(count),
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
        for _ in 0..count {
            self.move_word_forward();
        }
    }

    fn move_word_forward(&mut self) {
        let len = self.line_len();
        let mut col = self.cursor_col;
        let line = self.buffer.line(self.cursor_row);
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';

        let current_is_word = line.chars().nth(col).map(is_word).unwrap_or(false);
        if current_is_word {
            while col < len && line.chars().nth(col).map(is_word).unwrap_or(false) {
                col += 1;
            }
        }
        while col < len && !line.chars().nth(col).map(is_word).unwrap_or(false) {
            col += 1;
        }

        if col >= len && self.cursor_row + 1 < self.buffer.line_count() {
            self.cursor_row += 1;
            self.cursor_col = 0;
            let next = self.buffer.line(self.cursor_row);
            let next_len = next.chars().count();
            let mut c = 0;
            while c < next_len && !next.chars().nth(c).map(is_word).unwrap_or(false) {
                c += 1;
            }
            self.cursor_col = c.min(next_len.saturating_sub(1));
        } else {
            self.cursor_col = col.min(len.saturating_sub(1));
        }
    }

    fn move_word_backward_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_word_backward();
        }
    }

    fn move_word_backward(&mut self) {
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
        if self.cursor_col == 0 {
            if self.cursor_row == 0 {
                return;
            }
            self.cursor_row -= 1;
            self.cursor_col = self.line_len().saturating_sub(1);
            return;
        }
        let line = self.buffer.line(self.cursor_row);
        let mut col = self.cursor_col;
        while col > 0 && !line.chars().nth(col - 1).map(is_word).unwrap_or(false) {
            col -= 1;
        }
        while col > 0 && line.chars().nth(col - 1).map(is_word).unwrap_or(false) {
            col -= 1;
        }
        self.cursor_col = col;
    }

    fn move_word_end_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_word_end();
        }
    }

    fn move_word_end(&mut self) {
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
        let len = self.line_len();
        let line = self.buffer.line(self.cursor_row);
        let mut col = self.cursor_col;
        if col < len && line.chars().nth(col).map(is_word).unwrap_or(false) {
            while col + 1 < len && line.chars().nth(col + 1).map(is_word).unwrap_or(false) {
                col += 1;
            }
            self.cursor_col = col;
            return;
        }
        while col < len && !line.chars().nth(col).map(is_word).unwrap_or(false) {
            col += 1;
        }
        while col < len && line.chars().nth(col).map(is_word).unwrap_or(false) {
            col += 1;
        }
        self.cursor_col = col.saturating_sub(1).min(len.saturating_sub(1));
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

    fn move_left_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_left();
        }
    }

    fn move_right_n(&mut self, count: usize) {
        for _ in 0..count {
            self.move_right();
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
