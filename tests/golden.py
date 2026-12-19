#!/usr/bin/env python3
import fcntl
import os
import pty
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BINARY = os.path.join(ROOT, "target", "release", "rim")
NVIM = shutil.which("nvim")

NAMED = {
    "<Esc>": "\x1b",
    "<CR>": "\r",
    "<BS>": "\x7f",
    "<Tab>": "\t",
    "<C-r>": "\x12",
    "<C-o>": "\x0f",
    "<C-i>": "\x09",
    "<C-u>": "\x15",
    "<C-v>": "\x16",
    "<C-q>": "\x11",
    "<C-s>": "\x13",
    "<Del>": "\x1b[3~",
    "<Up>": "\x1b[A",
    "<Down>": "\x1b[B",
    "<Left>": "\x1b[D",
    "<Right>": "\x1b[C",
}

CASES = [
    ("insert_text", ["one", "two"], "ihello<Esc>"),
    ("insert_newline", ["one"], "ihello<CR>world<Esc>"),
    ("append_line_end", ["abc"], "A!<Esc>"),
    ("insert_line_start", ["  abc"], "I><Esc>"),
    ("open_below", ["one"], "otwo<Esc>"),
    ("open_above", ["one"], "Otwo<Esc>"),
    ("delete_word", ["one two three"], "dw"),
    ("delete_word_last", ["one two"], "w dw"),
    ("delete_line", ["one", "two", "three"], "dd"),
    ("delete_two_lines", ["one", "two", "three"], "2dd"),
    ("change_word", ["one two"], "cwX<Esc>"),
    ("change_line", ["one two"], "ccX<Esc>"),
    ("count_x", ["abcdef"], "3x"),
    ("replace_char", ["abc"], "rZ"),
    ("join_lines", ["one", "two"], "J"),
    ("toggle_case", ["abc"], "~"),
    ("yank_put_line", ["one", "two"], "yyjp"),
    ("yank_put_above", ["one", "two"], "yyjP"),
    ("yank_put_word", ["one two"], "yw$p"),
    ("named_register", ["one", "two"], "\"ayyj\"ap"),
    ("visual_delete", ["abcdef"], "vll d"),
    ("visual_line_delete", ["one", "two", "three"], "Vjd"),
    ("visual_block_delete", ["abc", "def", "ghi"], "<C-v>jjl d"),
    ("visual_block_insert", ["abc", "def"], "<C-v>jlIX<Esc>"),
    ("search_next", ["foo bar", "baz foo"], "/foo<CR>n"),
    ("search_prev", ["foo", "bar foo"], "G$/foo<CR>N"),
    ("dot_repeat_delete", ["one two three"], "dw."),
    ("dot_repeat_insert", ["abc"], "iX<Esc>."),
    ("undo_redo", ["one two"], "dwu<C-r>"),
    ("macro_replay", ["a", "b", "c"], "qaA!<Esc>jq@a@a"),
    ("count_motion", ["one", "two", "three", "four"], "3jdd"),
    ("move_top_bottom", ["one", "two", "three"], "Gxggx"),
    ("delete_to_eol", ["one two", "three"], "wd$"),
    ("delete_to_bol", ["one two"], "$d0"),
    ("delete_prev_word", ["one two three"], "$db"),
    ("delete_end_word", ["one two"], "de"),
    ("change_to_eol", ["one two"], "wc$X<Esc>"),
    ("change_prev_word", ["one two"], "$cbX<Esc>"),
    ("delete_count_word", ["a b c d e"], "d2w"),
    ("delete_down", ["one", "two", "three"], "dj"),
    ("delete_up", ["one", "two", "three"], "Gdk"),
    ("delete_to_bottom", ["one", "two", "three"], "dG"),
    ("yank_count_line", ["a", "b", "c"], "2yyGp"),
    ("put_count", ["one"], "yy3p"),
    ("change_motion_count", ["one two three"], "c2wX<Esc>"),
    ("x_at_eol", ["ab", "cd"], "llx"),
    ("r_count", ["abcde"], "rX"),
    ("r_count_multi", ["abcde"], "3rX"),
    ("join_two", ["one", "two", "three"], "3J"),
    ("toggle_count", ["abcdef"], "3~"),
    ("insert_backspace", ["one"], "iabc<BS><Esc>"),
    ("insert_delete", ["one"], "iabc<Del><Esc>"),
    ("insert_tab", ["one"], "i<Tab>x<Esc>"),
    ("insert_mid_line", ["one two"], "w iX<Esc>"),
    ("append_mid_line", ["one two"], "w aX<Esc>"),
    ("insert_empty_line", ["", "two"], "ihello<Esc>"),
    ("dd_last_line", ["one", "two"], "Gdd"),
    ("dd_only_line", ["only"], "dd"),
    ("cw_at_eol", ["one two"], "wcwX<Esc>"),
    ("cc_count", ["one", "two", "three"], "2ccX<Esc>"),
    ("visual_yank_put", ["one two", "three"], "vwy$p"),
    ("visual_line_yank_put", ["one", "two", "three"], "VjyGP"),
    ("visual_line_change", ["one", "two"], "VjcX<Esc>"),
    ("visual_block_yank_put", ["abc", "def", "ghi"], "<C-v>jly$p"),
    ("visual_swap_ends", ["abcdef"], "vllod"),
    ("visual_char_end", ["abc"], "v$d"),
    ("visual_word", ["one two"], "vw d"),
    ("search_wrap", ["foo", "bar"], "G/foo<CR>"),
    ("search_not_found", ["foo"], "/zzz<CR>"),
    ("search_empty_repeat", ["foo bar foo"], "/foo<CR>n"),
    ("search_backward", ["foo", "foo"], "G$?foo<CR>"),
    ("dot_repeat_change", ["one two three"], "cwX<Esc>w."),
    ("dot_repeat_x", ["abcdef"], "xx.."),
    ("dot_repeat_join", ["a", "b", "c"], "JJ."),
    ("dot_repeat_replace", ["abc"], "rXl."),
    ("dot_repeat_tilde", ["abcd"], "~~."),
    ("named_register_append", ["one", "two", "three"], "\"ayy\"AyyGp"),
    ("register_delete", ["one", "two", "three"], "\"adwjj\"ap"),
    ("undo_multiple", ["one two three"], "dwdwuu"),
    ("undo_redo_sequence", ["one two three"], "dwu<C-r>u"),
    ("macro_with_count", ["a", "b", "c", "d"], "qaA!<Esc>jq3@a"),
    ("macro_dot_repeat", ["one two three"], "qadwq@a."),
    ("count_insert", ["one"], "3iX<Esc>"),
    ("gg_and_G", ["one", "two", "three"], "Gxggx"),
    ("dollar_visual", ["abcdef"], "v$y$p"),
    ("0_and_dollar", ["  abc  "], "$x0x"),
    ("find_char", ["abcabc"], "fo"),
    ("find_char_count", ["abcabc"], "2fb"),
    ("find_till", ["abc,def"], "t,"),
    ("find_till_dot", ["abc,def"], "dt,"),
    ("find_dot", ["abc,def"], "df,"),
    ("delete_find_back", ["abcabc"], "$dFa"),
    ("delete_till_back", ["abcabc"], "$dTa"),
    ("delete_find_count", ["a.b.c.d"], "d2f."),
    ("change_till", ["abc,def"], "ct,X<Esc>"),
    ("change_find_back", ["abcabc"], "$cFaX<Esc>"),
    ("find_no_match", ["abc"], "dfz"),
    ("find_semicolon", ["abcabc"], "fa;"),
    ("find_comma", ["abcabc"], "$Fa,"),
    ("delete_till_count", ["a,b,c,d"], "d2t,"),
    ("dot_repeat_delfind", ["a,b,c"], "df,."),
    ("dot_repeat_deltill", ["abXcdXef"], "dtX."),
    ("text_obj_inner_word", ["foo bar baz"], "diw"),
    ("text_obj_word_at_word", ["foo bar baz"], "wdiw"),
    ("text_obj_around_word", ["foo bar baz"], "daw"),
    ("text_obj_around_word_mid", ["foo bar baz"], "wdaw"),
    ("text_obj_inner_word_spaces", ["foo   bar"], "diw"),
    ("text_obj_around_word_spaces", ["foo   bar"], "daw"),
    ("text_obj_change_word", ["foo bar"], "ciwX<Esc>"),
    ("text_obj_big_word", ["foo.bar baz"], "diW"),
    ("text_obj_around_word_last", ["foo bar"], "wdaw"),
    ("text_obj_inner_dquote", ["say \"hello world\" end"], "f\"di\""),
    ("text_obj_around_dquote", ["say \"hello world\" end"], "f\"da\""),
    ("text_obj_change_dquote", ["x \"abc\" y"], "f\"ci\"Z<Esc>"),
    ("text_obj_inner_squote", ["x 'abc' y"], "f'di'"),
    ("text_obj_inner_paren", ["f(a, b) x"], "fadi("),
    ("text_obj_around_paren", ["f(a, b) x"], "fada("),
    ("text_obj_inner_bracket", ["a[1, 2]z"], "f1di["),
    ("text_obj_inner_brace", ["x {a:1,b:2}y"], "fadi{"),
    ("text_obj_change_paren", ["f(a, b) x"], "faci(X<Esc>"),
    ("text_obj_nested_paren", ["f(a,(b),c) x"], "fadi("),
    ("text_obj_paragraph", ["a", "b", "c"], "dip"),
    ("text_obj_paragraph_mid", ["a", "b", "", "c"], "dip"),
    ("text_obj_dot_repeat", ["foo bar baz qux"], "diww."),
    ("visual_text_obj_word", ["foo bar baz"], "wviwd"),
    ("visual_text_obj_around_word", ["foo bar baz"], "wvawd"),
    ("visual_text_obj_paren", ["f(a, b) x"], "favi(d"),
    ("case_toggle_word", ["Hello World"], "g~w"),
    ("case_upper_word", ["hello world"], "gUw"),
    ("case_lower_word", ["HELLO WORLD"], "guw"),
    ("case_toggle_line", ["Hello World"], "g~~"),
    ("case_upper_line", ["hello world"], "gUU"),
    ("case_lower_line", ["HELLO WORLD"], "guu"),
    ("case_upper_count_lines", ["abc", "def", "ghi"], "3gUU"),
    ("case_upper_count_word", ["a b c d"], "gU2w"),
    ("case_toggle_inner_word", ["Hello World"], "g~iw"),
    ("case_upper_big_word", ["foo.bar baz"], "gUiW"),
    ("case_upper_to_eol", ["hello"], "gU$"),
    ("case_toggle_count_lines", ["abc", "def"], "3g~~"),
    ("case_upper_j_motion", ["hello", "world"], "gUj"),
    ("case_dot_repeat", ["ab cd ef"], "gUww."),
    ("gg_motion", ["one", "two", "three"], "Ggg"),
    ("match_paren", ["f(a, b) x"], "%"),
    ("match_paren_back", ["f(a, b) x"], "$%"),
    ("match_brace", ["x {a} y"], "f{%"),
    ("match_bracket", ["a[1]z"], "f[%"),
    ("match_delete", ["f(a, b) x"], "d%"),
    ("match_delete_inner", ["f(a, b) x"], "f(d%"),
    ("match_none", ["abc"], "%"),
    ("match_count", ["((a))"], "%%"),
    ("ge_motion", ["one two three"], "$ge"),
    ("gE_motion", ["one.two three"], "$gE"),
    ("delete_ge", ["one two"], "wdge"),
    ("delete_2ge", ["one two"], "wd2ge"),
    ("delete_ge_punct", ["a.b c"], "wdge"),
    ("gJ_join", ["one", "two", "three"], "gJ"),
    ("gJ_count", ["a", "b", "c", "d"], "3gJ"),
    ("gJ_dot_repeat", ["a", "b", "c"], "gJ."),
    ("J_count", ["a", "b", "c", "d"], "3J"),
    ("word_punct_dw", ["a.b c"], "dw"),
    ("word_punct_cw", ["a.b c"], "cwX<Esc>"),
    ("word_punct_w", ["a.b c"], "ww"),
    ("word_punct_b", ["a.b c"], "$b"),
    ("indent_line", ["    abcdefgh", "    ijklmnop"], ">>"),
    ("dedent_line", ["    abcdefgh", "    ijklmnop"], "<<"),
    ("indent_count", ["    abcdefgh"], "2>>"),
    ("indent_dollar", ["    abcdefgh"], "$>>r@"),
    ("indent_visual_char", ["    abcdefgh"], "vll>"),
    ("indent_visual_char_left", ["    abcdefgh"], "vll<"),
    ("indent_visual_line", ["    abcdefgh", "    ijklmnop"], "Vj>"),
    ("indent_visual_line_left", ["    abcdefgh", "    ijklmnop"], "llVj<"),
    ("indent_operator_j", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>jr@"),
    ("indent_operator_k", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "G$>kr@"),
    ("indent_operator_w", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>wr@"),
    ("indent_operator_2w", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>2wr@"),
    ("indent_operator_e", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>er@"),
    ("indent_operator_G", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>Gr@"),
    ("indent_operator_gg", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "Gllll>ggr@"),
    ("indent_operator_iw", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>iwr@"),
    ("indent_operator_ip", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>ipr@"),
    ("indent_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llll>>.r@"),
    ("indent_visual_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "Vj>j.r@"),
    ("indent_visual_char_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "vll>j.r@"),
    ("indent_block", ["    abcdefgh", "    ijklmnop"], "ll<C-v>j>r@"),
    ("indent_block_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "ll<C-v>j>j.r@"),
    ("indent_block_tabs", ["\tabcdefgh", "\tijklmnop"], "l<C-v>j>"),
    ("indent_block_tabs2", ["\tabcdefgh", "\tijklmnop"], "ll<C-v>j>"),
    ("indent_block_short", ["    abcdefgh", "    ijklmnop", "  short", "        tabbed", "\tabc"], "llllll<C-v>jjl>"),
    ("indent_block_short2", ["    abcdefgh", "    ijklmnop", "  short", "        tabbed", "\tabc"], "llllll<C-v>jjj>"),
    ("indent_block_left", ["    abcdefgh", "    ijklmnop", "  short", "        tabbed", "\tabc"], "ll<C-v>jjjl<"),
    ("indent_block_col0", ["    abcdefgh", "    ijklmnop", "  short", "        tabbed", "\tabc"], "<C-v>jjj>"),
    ("indent_block_col0_left", ["    abcdefgh", "    ijklmnop", "  short", "        tabbed", "\tabc"], "<C-v>jjj<"),
    ("case_upper_j", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllgUjr@"),
    ("case_upper_k", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "jllllgUkr@"),
    ("case_upper_repeat", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllgUUr@"),
    ("case_toggle_repeat", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllg~~r@"),
    ("case_lower", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "gUjgu"),
    ("case_word", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllgUwr@"),
    ("case_word2", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllgU2wr@"),
    ("case_ip", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllgUipr@"),
    ("case_aw", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llllgUawr@"),
    ("case_visual_char", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "vllU"),
    ("case_visual_char2", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "llvllU"),
    ("case_visual_char_toggle", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "vll~"),
    ("case_visual_line", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "VjU"),
    ("case_visual_line_toggle", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "Vj~"),
    ("case_visual_line_lower", ["    ABCDEFGH", "    IJKLMNOP"], "Vju"),
    ("case_visual_block", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "ll<C-v>jU"),
    ("case_visual_block2", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "l<C-v>j~"),
    ("case_visual_block_tabs", ["\tabcdefgh", "\tijklmnop"], "l<C-v>jU"),
    ("case_visual_block_tab_only", ["\tabcdefgh", "\tijklmnop"], "0<C-v>jU"),
    ("case_visual_char_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "vllUj.r@"),
    ("case_visual_line_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "VjUj.r@"),
    ("case_visual_block_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "ll<C-v>jUj.r@"),
    ("case_visual_block_toggle_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "l<C-v>j~j.r@"),
    ("visual_delete_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "vlldj."),
    ("visual_change_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "vllcX<Esc>j."),
    ("visual_line_delete_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "Vjdj."),
    ("visual_line_change_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "VjcX<Esc>j."),
    ("visual_block_change_dot", ["    abcdefgh", "    ijklmnop", "    qrstuvwx"], "ll<C-v>jcX<Esc>j."),
    ("change_line_indent", ["    abc"], "ccX<Esc>r@"),
    ("repeat_lineop_count", ["one", "two"], "3>>"),
    ("repeat_lineop_one_line", ["abc"], "2gUU"),
    ("visual_block_insert_cursor", ["abcd", "efgh"], "l<C-v>jIX<Esc>r@"),
    ("visual_block_append_cursor", ["abcd", "efgh"], "l<C-v>jAX<Esc>r@"),
    ("insert_esc_cursor", ["    abc"], "I<Esc>r@"),
    ("delete_to_eol", ["abcdef", "ghijkl"], "llDr@"),
    ("delete_to_eol_col0", ["abcdef"], "D"),
    ("delete_to_eol_count", ["abcdef", "ghijkl"], "ll2D"),
    ("delete_to_eol_count_last_line", ["abcdef", "ghijkl"], "Gll2D"),
    ("delete_to_eol_empty", ["", "abc"], "D"),
    ("delete_to_eol_dot", ["abcdef", "ghijkl"], "llD<Esc>j."),
    ("change_to_eol", ["abcdef", "ghijkl"], "llCX<Esc>r@"),
    ("change_to_eol_count", ["abcdef", "ghijkl"], "ll2CX<Esc>"),
    ("change_to_eol_empty", [""], "CX<Esc>"),
    ("change_to_eol_dot", ["abcdef", "ghijkl"], "llCX<Esc>2j."),
    ("yank_to_eol", ["abcdef"], "llY$p"),
    ("yank_to_eol_count", ["abcdef", "ghijkl"], "ll2Y$p"),
    ("yank_to_eol_plain", ["one", "two"], "Yjp"),
    ("yank_to_eol_last_line_count", ["one", "two"], "G2Yp"),
    ("substitute_line", ["    abc", "    def"], "llSX<Esc>r@"),
    ("substitute_line_count", ["    abc", "    def"], "2SX<Esc>"),
    ("substitute_line_count_last", ["one", "two"], "G2SX<Esc>"),
    ("substitute_line_dot", ["    abc", "    def"], "SX<Esc>j."),
    ("substitute_line_empty_dot", ["    abc"], "S<Esc>."),
    ("substitute_char", ["abcdef"], "llsX<Esc>r@"),
    ("substitute_char_count", ["abcdef"], "ll2sX<Esc>"),
    ("substitute_char_last", ["abcdef"], "$sX<Esc>"),
    ("substitute_char_empty_line", [""], "sX<Esc>"),
    ("substitute_char_dot", ["abcdef"], "llsX<Esc>0."),
    ("substitute_char_empty_dot", ["abcdef"], "ls<Esc>."),
    ("delete_char_before", ["abcdef"], "llXr@"),
    ("delete_char_before_count", ["abcdef"], "ll2X"),
    ("delete_char_before_clamp", ["abcdef"], "ll5X"),
    ("delete_char_before_col0", ["abcdef"], "X"),
    ("delete_char_before_dot", ["abcdef"], "llX."),
    ("change_line_autoindent_strip", ["    abc"], "cc<Esc>r@"),
    ("change_line_autoindent_bs", ["    abc"], "cc<BS>X<Esc>"),
    ("change_line_autoindent_typed_bs", ["    abc"], "ccX<BS><Esc>r@"),
    ("change_char0_empty", [""], "c0X<Esc>"),
    ("change_char_h_col0", ["abc"], "chX<Esc>"),
    ("delete_h_col0", ["abc"], "dh"),
    ("delete_0_col0", ["abc"], "d0"),
    ("yank_0_col0", ["abc"], "y0p"),
    ("dollar_count_last", ["abcdef"], "2$r@"),
    ("dollar_count_move", ["abcdef", "ghijkl"], "2$jr@"),
    ("dollar_count_clamp", ["abcdef", "ghijkl"], "3$r@"),
    ("case_upper_0", ["abc"], "gU0"),
    ("case_upper_h_mid", ["abc"], "lgUh"),
    ("W_forward_cursor", ["foo.bar baz-qux end"], "Wr@"),
    ("W_forward_2", ["foo.bar baz-qux end"], "2Wr@"),
    ("W_forward_multiline", ["foo.bar", "  baz-qux", "end"], "Wr@"),
    ("W_forward_multiline2", ["foo.bar", "  baz-qux", "end"], "2Wr@"),
    ("w_forward_contrast", ["foo.bar baz-qux end"], "wr@"),
    ("w_forward_cross_indent", ["foo", "  bar"], "$wr@"),
    ("w_forward_cross_spaces", ["foo", "   ", "bar"], "$wr@"),
    ("B_backward_cursor", ["foo.bar baz-qux end"], "$Br@"),
    ("B_backward_2", ["foo.bar baz-qux end"], "$2Br@"),
    ("B_backward_multiline", ["foo.bar", "  baz-qux", "end"], "G$Br@"),
    ("B_backward_multiline2", ["foo.bar", "  baz-qux", "end"], "G$2Br@"),
    ("b_backward_contrast", ["foo.bar baz-qux end"], "$br@"),
    ("E_end_cursor", ["foo.bar baz-qux end"], "Er@"),
    ("E_end_2", ["foo.bar baz-qux end"], "2Er@"),
    ("E_end_multiline", ["foo.bar", "  baz-qux", "end"], "2Er@"),
    ("e_end_contrast", ["foo.bar baz-qux end"], "er@"),
    ("E_from_space", ["foo.bar   baz"], "wEr@"),
    ("delete_W", ["foo.bar baz-qux end"], "dW"),
    ("delete_W_cursor", ["foo.bar baz-qux end"], "dWr@"),
    ("delete_2W", ["foo.bar baz-qux end"], "d2W"),
    ("delete_B", ["foo.bar baz-qux end"], "$dB"),
    ("delete_E", ["foo.bar baz-qux end"], "dE"),
    ("change_W", ["foo.bar baz-qux end"], "cWX<Esc>r@"),
    ("change_W_space", ["foo.bar   baz"], "wcWX<Esc>"),
    ("change_W_empty", ["foo.bar baz"], "cW<Esc>"),
    ("change_W_dot", ["foo.bar baz-qux end"], "cWX<Esc>w."),
    ("change_E", ["foo.bar baz-qux end"], "cEX<Esc>"),
    ("yank_W_put", ["foo.bar baz-qux end"], "yW$p"),
    ("yank_B_put", ["foo.bar baz-qux end"], "$yB$p"),
    ("dot_delete_W", ["foo.bar baz-qux end"], "dW."),
    ("dot_delete_W_multi", ["foo.bar baz-qux", "abc-def ghi-jkl"], "dWj."),
    ("upper_W_cursor", ["foo.bar baz-qux end"], "gUWr@"),
    ("upper_E", ["foo.bar baz-qux end"], "gUE"),
    ("upper_B", ["foo.bar baz-qux end"], "$gUB"),
    ("indent_W", ["foo.bar baz-qux end"], ">W"),
    ("visual_W_delete", ["foo.bar baz-qux end"], "vWd"),
    ("visual_W_upper", ["foo.bar baz-qux end"], "vWU"),
    ("visual_E_delete", ["foo.bar baz-qux end"], "vEd"),
    ("visual_B_delete", ["foo.bar baz-qux end"], "$vBd"),
    ("visual_W_dot", ["foo.bar baz-qux", "abc-def ghi-jkl"], "vWdj."),
    ("W_at_end", ["foo.bar baz"], "G$W"),
    ("B_at_start", ["foo.bar baz"], "B"),
    ("E_at_end", ["foo.bar baz"], "$E"),
    ("W_empty_line", ["foo.bar", "", "baz-qux"], "2Wr@"),
    ("W_tabs", ["foo.bar\tbaz-qux end"], "Wr@"),
    ("visual_count_W", ["foo.bar baz-qux end"], "v2Wd"),
    ("visual_count_w", ["foo.bar baz-qux end"], "v2wd"),
    ("visual_count_e", ["foo.bar baz-qux end"], "v2ed"),
    ("visual_count_b", ["foo.bar baz-qux end"], "v2bd"),
    ("visual_count_B", ["foo.bar baz-qux end"], "v2Bd"),
    ("visual_count_E", ["foo.bar baz-qux end"], "v2Ed"),
    ("visual_count_j", ["foo.bar baz-qux end", "second line here", "third line end"], "v2jd"),
    ("visual_count_k", ["foo.bar baz-qux end", "second line here", "third line end"], "v2kd"),
    ("visual_count_l", ["foo.bar baz-qux end", "second line here", "third line end"], "v3ld"),
    ("visual_count_h", ["foo.bar baz-qux end", "second line here", "third line end"], "v3hd"),
    ("visual_count_dollar", ["foo.bar baz-qux end", "second line here", "third line end"], "v2$d"),
    ("visual_count_G", ["foo.bar baz-qux end", "second line here", "third line end"], "v2Gd"),
    ("visual_count_gg", ["foo.bar baz-qux end", "second line here", "third line end"], "v2ggd"),
    ("visual_count_10l", ["0123456789abcdefghij"], "v10ld"),
    ("visual_count_f", ["foo.bar baz-qux end"], "v2f-d"),
    ("visual_count_fail_f", ["foo.bar baz-qux end"], "v2fzd"),
    ("visual_count_t", ["a-b-c-d"], "v2t-d"),
    ("visual_count_operator", ["foo.bar baz-qux end"], "v2d"),
    ("visual_count_esc_clear", ["foo.bar baz-qux end"], "v2<Esc>x"),
    ("visual_count_esc_curswant", ["foo.bar baz-qux end"], "v2l<Esc>r@"),
    ("visual_count_upper", ["foo.bar baz-qux end", "second line here", "third line end"], "v2jU"),
    ("visual_count_toggle", ["foo.bar baz-qux end", "second line here", "third line end"], "v2l~"),
    ("visual_count_shift", ["foo.bar baz-qux end", "second line here", "third line end"], "v2j>"),
    ("visual_count_delete_dot", ["foo.bar baz-qux", "abc-def ghi-jkl"], "v2Wdj."),
    ("visual_count_change_dot", ["foo bar baz", "qux quux corge"], "v2WcX<Esc>j."),
    ("visual_count_yank_put", ["foo bar baz", "qux quux corge"], "v2Wy$p"),
    ("visual_count_line_j", ["foo.bar baz-qux end", "second line here", "third line end"], "V2jd"),
    ("visual_count_line_k", ["foo.bar baz-qux end", "second line here", "third line end"], "V2kd"),
    ("visual_count_line_shift", ["foo.bar baz-qux end", "second line here", "third line end"], "V2j>"),
    ("visual_count_line_upper", ["foo.bar baz-qux end", "second line here", "third line end"], "V2jU"),
    ("visual_count_line_w", ["foo.bar baz-qux end", "second line here", "third line end"], "V2wd"),
    ("visual_count_line_esc_curswant", ["foo.bar baz-qux end", "second line here", "third line end"], "V2j<Esc>r@"),
    ("visual_count_line_change_dot", ["foo.bar baz-qux end", "second line here", "third line end"], "V2jcX<Esc>."),
    ("visual_count_block_j", ["foo.bar baz-qux end", "second line here", "third line end"], "<C-v>2jd"),
    ("visual_count_block_l", ["foo.bar baz-qux end", "second line here", "third line end"], "<C-v>2ld"),
    ("visual_count_block_upper", ["foo.bar baz-qux end", "second line here", "third line end"], "<C-v>2lU"),
    ("visual_count_block_shift", ["foo.bar baz-qux end", "second line here", "third line end"], "<C-v>2j>"),
    ("visual_count_block_change_dot", ["foo bar baz", "qux quux corge"], "<C-v>2lcX<Esc>j."),
    ("visual_dollar_del", ["abc", "def", "ghi"], "v$d"),
    ("visual_dollar_yank_put", ["abc", "def", "ghi"], "v$y$p"),
    ("visual_dollar_change", ["abc", "def", "ghi"], "v$cX<Esc>"),
    ("visual_dollar_upper", ["abc", "def", "ghi"], "v$U"),
    ("visual_dollar_indent", ["abc", "def", "ghi"], "v$>"),
    ("visual_dollar_last_del", ["abc", "def", "ghi"], "Gv$d"),
    ("visual_dollar_last_yank_put", ["abc", "def", "ghi"], "Gv$y$p"),
    ("visual_dollar_empty_first_del", ["", "abc"], "v$d"),
    ("visual_dollar_empty_last_del", ["abc", ""], "Gv$d"),
    ("visual_dollar_multi_del", ["abc", "def", "ghi"], "vj$d"),
    ("visual_dollar_rev_del", ["abc", "def", "ghi"], "$v$d"),
    ("visual_dollar_up_del", ["abc", "def", "ghi"], "G$vkd"),
    ("text_obj_count_iw", ["foo bar baz qux"], "d2iw"),
    ("text_obj_count_aw", ["foo bar baz qux"], "d2aw"),
    ("text_obj_count_3iw", ["foo bar baz qux"], "d3iw"),
    ("text_obj_count_3aw", ["foo bar baz qux"], "d3aw"),
    ("text_obj_count_iW", ["foo.bar baz-qux end"], "d2iW"),
    ("text_obj_count_aW", ["foo.bar baz-qux end"], "d2aW"),
    ("text_obj_count_mid_word", ["foo bar baz qux"], "wd2aw"),
    ("text_obj_count_dollar_fail", ["foo bar baz qux"], "$d2iw"),
    ("text_obj_count_spaces", ["foo   bar baz"], "d2aw"),
    ("text_obj_count_indent", ["    foo bar baz"], "d2aw"),
    ("text_obj_count_multiline", ["foo bar", "baz qux"], "d2aw"),
    ("text_obj_count_multiline_dollar", ["foo bar", "baz qux"], "$d2iw"),
    ("text_obj_count_change", ["foo bar baz qux"], "c2iwX<Esc>"),
    ("text_obj_count_upper", ["foo bar baz qux"], "gU2aw"),
    ("text_obj_count_yank_put", ["foo bar baz qux"], "y2iw$p"),
    ("text_obj_count_dot", ["foo bar baz qux", "aa bb cc dd"], "d2iwj."),
    ("text_obj_count_visual_iw", ["foo bar", "baz qux"], "v2iwd"),
    ("text_obj_count_visual_aw", ["foo bar", "baz qux"], "wv2awd"),
    ("text_obj_count_visual_dollar_fail", ["foo bar baz"], "$v2awd"),
    ("text_obj_count_visual_dot", ["foo bar baz qux", "aa bb cc dd"], "v2awdj."),
    ("text_obj_count_visual_extend_iw", ["foo bar baz"], "viw2iwd"),
    ("text_obj_count_visual_extend_aw", ["foo bar baz"], "vawawd"),
    ("text_obj_count_visual_backward", ["foo bar baz qux"], "wvb2iwd"),
    ("text_obj_count_visual_backward_ml", ["foo bar", "baz qux"], "G$vb2awd"),
    ("text_obj_count_visual_line", ["foo bar"], "V2iwd"),
    ("text_obj_count_visual_block", ["foo bar", "baz qux"], "l<C-v>j2awd"),
    ("text_obj_count_multiply_op", ["foo bar baz qux yyy"], "2d2iw"),
    ("text_obj_count_multiply_line", [f"L{i}" for i in range(1, 11)], "2d3d"),
    ("text_obj_count_multiply_yank", ["foo bar baz qux yyy"], "2y3iw$p"),
    ("mark_set_quote", ["foo bar", "baz qux"], "majj'ax"),
    ("mark_set_backtick", ["foo bar", "baz qux"], "majj`ax"),
    ("mark_quote_first_nonblank", ["  foo bar", "baz qux"], "majj'ax"),
    ("mark_backtick_exact_col", ["  foo bar", "baz qux"], "lllmajj`ax"),
    ("mark_upper_set", ["foo bar", "baz qux"], "mAj'Ax"),
    ("mark_dquote_forward", ["foo bar", "baz qux", "end line"], "maGd'a"),
    ("mark_dquote_backward", ["foo bar", "baz qux", "end line"], "Gma'axd'a"),
    ("mark_dquote_sameline", ["foo bar baz"], "mawwd'a"),
    ("mark_dquote_yank_put", ["foo bar", "baz qux"], "maGy'a$p"),
    ("mark_dquote_change", ["foo bar", "baz qux"], "majc'aX<Esc>"),
    ("mark_dquote_case", ["foo bar", "baz qux"], "maG$gU'a"),
    ("mark_dquote_indent", ["aaa", "bbb", "ccc"], "maj>'a"),
    ("mark_dquote_cursor", ["  aaa", "  bbb", "  ccc", "  ddd"], "Gk0majd'ax"),
    ("mark_dquote_yank_cursor", ["  aaa", "  bbb", "  ccc", "  ddd"], "Gk0majy'ax"),
    ("mark_dbacktick_back", ["foo bar baz"], "mawwd`a"),
    ("mark_dbacktick_forward", ["foo bar baz"], "wwma0d`a"),
    ("mark_dbacktick_multi", ["foo bar", "baz qux"], "maG$d`a"),
    ("mark_dbacktick_multi_fwd", ["foo bar", "baz qux"], "G$ma0d`a"),
    ("mark_dbacktick_yank_put", ["foo bar baz"], "mawwy`a$p"),
    ("mark_dbacktick_excl_col0", ["foo bar", "baz qux"], "G0magg4ld`a"),
    ("mark_dbacktick_excl_indent", ["  foo bar", "baz qux"], "G0magg2ld`a"),
    ("mark_count_ignored", ["a", "b", "c", "d", "e"], "maj2d'a"),
    ("mark_count_motion_ignored", ["a", "b", "c", "d", "e"], "maj2'ax"),
    ("mark_visual_quote", ["foo bar", "baz qux"], "majv'ad"),
    ("mark_visual_backtick", ["  foo bar", "  baz qux"], "lllmajv`ax"),
    ("mark_visual_line", ["foo bar", "baz qux", "end line"], "majV'ad"),
    ("mark_visual_block", ["foo bar", "baz qux"], "maj<C-v>j'ad"),
    ("mark_prev_context", ["foo bar", "baz qux", "end line"], "majj'a''x"),
    ("mark_prev_context_backtick", ["  foo bar", "  baz qux"], "lllmaG``x"),
    ("mark_prev_after_G", ["foo bar", "baz qux"], "magG''x"),
    ("mark_prev_after_search", ["foo bar", "baz qux"], "majj'a/foo<CR>''x"),
    ("mark_unset", ["foo bar"], "'ax"),
    ("mark_unset_operator", ["foo bar"], "d'ax"),
    ("mark_dot_noop", ["aa", "bb", "cc", "dd"], "xjjmakd'a."),
    ("mark_deleted_line", ["a", "b", "c"], "majjdd'ax"),
    ("mark_after_insert", ["foo bar", "baz qux"], "mai<Esc>jj'ax"),
    ("x_empty_line", ["", "abc"], "x"),
    ("x_count_over_line", ["abc", "def"], "10x"),
    ("jumplist_ctrl_o_basic", ["a", "b", "c", "d", "e"], "Gkkk<C-o>r@"),
    ("jumplist_ctrl_i_forward", ["a", "b", "c", "d", "e"], "Ggg<C-o><C-i>r@"),
    ("jumplist_ctrl_o_twice", ["a", "b", "c", "d", "e"], "Gkkk<C-o><C-o>r@"),
    ("jumplist_ctrl_o_at_start", ["a", "b", "c"], "Gkkk<C-o><C-o><C-o><C-o>r@"),
    ("jumplist_ctrl_i_at_end", ["a", "b", "c"], "Gkkk<C-o><C-i><C-i>r@"),
    ("jumplist_count_back", ["a", "b", "c", "d", "e"], "Ggg<C-o>2<C-o>r@"),
    ("jumplist_count_forward", ["a", "b", "c", "d", "e"], "Ggg<C-o>2<C-i>r@"),
    ("jumplist_search", ["foo", "bar", "foo"], "G/foo<CR><C-o>r@"),
    ("jumplist_search_back", ["foo", "bar", "foo"], "G?foo<CR><C-o>r@"),
    ("jumplist_search_next", ["foo", "bar", "foo", "baz"], "G/foo<CR>n<C-o>r@"),
    ("jumplist_percent", ["a", "(b)", "c"], "G%<C-o>r@"),
    ("jumplist_mark_quote", ["a", "b", "c"], "Gmagg'a<C-o>r@"),
    ("jumplist_mark_forward", ["a", "b", "c"], "Gmagg'a<C-i>r@"),
    ("jumplist_mark_op", ["a", "b", "c"], "GmaGd'a<C-o>r@"),
    ("jumplist_after_edit", ["a", "b", "c", "d"], "Gkkk<C-o>x<C-i>r@"),
    ("jumplist_col", ["abcdef", "ghijkl", "mnopqr"], "G$kk<C-o>r@"),
    ("jumplist_col_forward", ["abcdef", "ghijkl", "mnopqr"], "G$kk<C-o><C-i>r@"),
    ("jumplist_tab", ["a", "b", "c", "d", "e"], "Ggg<C-o><Tab>r@"),
    ("jumplist_dup_cleanup", ["a", "b", "c", "d"], "Gkkk<C-o>gg<C-o>r@"),
    ("jumplist_mid_jump", ["a", "b", "c", "d", "e", "f"], "Gkkkk<C-o>kk<C-o>r@"),
    ("jumplist_after_o", ["a", "b", "c", "d", "e"], "GkkoX<Esc><C-o>r@"),
    ("jumplist_after_dd", ["a", "b", "c", "d", "e"], "Gkkkdd<C-o>r@"),
    ("jumplist_after_undo_o", ["a", "b", "c", "d", "e"], "GkkoX<Esc>u<C-o>r@"),
    ("jumplist_after_undo_dd", ["a", "b", "c", "d", "e"], "Gkkkdd<C-o>u<C-o>r@"),
    ("jumplist_after_redo_o", ["a", "b", "c", "d", "e"], "GkkoX<Esc>u<C-r><C-o>r@"),
    ("jumplist_prev_context", ["a", "b", "c", "d", "e"], "Ggg''r@"),
    ("mark_adjust_after_dd", ["a", "b", "c", "d"], "3Gma1Gdd'ax"),
    ("mark_adjust_after_o", ["a", "b", "c"], "2Gma1Gox<Esc>'ax"),
    ("mark_adjust_after_undo", ["a", "b", "c", "d"], "3Gma1Gddu'ax"),
    ("mark_adjust_set_after_change_undo", ["a", "b", "c", "d"], "1Gdd3Gmau'ax"),
    ("mark_adjust_undo_o", ["a", "b", "c"], "2Gma1Gox<Esc>u'ax"),
    ("redo_cursor_insert", ["abc", "def", "ghi"], "2Giab<Esc>u<C-r>x"),
    ("redo_cursor_join", ["abc", "def", "ghi"], "2GJu<C-r>r@"),
    ("undo_redo_cursor_o", ["a", "b", "c", "d", "e"], "GkkoX<Esc>u<C-r>x"),
    ("vis_alias_D_char", ["hello world", "second line"], "vllD"),
    ("vis_alias_X_char", ["hello world", "second line"], "vllX"),
    ("vis_alias_C_char", ["hello world", "second line"], "vllCX<Esc>"),
    ("vis_alias_S_char", ["hello world", "second line"], "vllSX<Esc>"),
    ("vis_alias_R_char", ["hello world", "second line"], "vllRX<Esc>"),
    ("vis_alias_Y_char", ["hello world", "second line"], "vllY$p"),
    ("vis_alias_D_multiline", ["hello world", "second line", "third"], "vjlD"),
    ("vis_alias_X_multiline", ["hello world", "second line", "third"], "vjlX"),
    ("vis_alias_C_multiline", ["hello world", "second line", "third"], "vjlCX<Esc>"),
    ("vis_alias_D_line", ["hello", "world", "third"], "VjD"),
    ("vis_alias_X_line", ["hello", "world", "third"], "VjX"),
    ("vis_alias_C_line", ["hello", "world", "third"], "VjCX<Esc>"),
    ("vis_alias_S_line", ["hello", "world", "third"], "VjSX<Esc>"),
    ("vis_alias_R_line", ["hello", "world", "third"], "VjRX<Esc>"),
    ("vis_alias_Y_line", ["hello", "world", "third"], "VjY$p"),
    ("vis_alias_D_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlD"),
    ("vis_alias_X_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlX"),
    ("vis_alias_C_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlCX<Esc>"),
    ("vis_alias_S_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlSX<Esc>"),
    ("vis_alias_R_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlRX<Esc>"),
    ("vis_alias_Y_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlY$p"),
    ("vis_alias_C_block_short", ["abcdef", "gh", "mnopqr"], "ll<C-v>jjCX<Esc>"),
    ("vis_alias_C_block_past", ["abcdef", "gh", "mnopqr"], "l<C-v>jj4lCX<Esc>"),
    ("vis_alias_D_block_short", ["a", "ghijkl", "mnopqr"], "l<C-v>jjlD"),
    ("vis_alias_D_dot_char", ["hello world", "second line", "third"], "vllDj."),
    ("vis_alias_X_dot_char", ["hello world", "second line", "third"], "vllXj."),
    ("vis_alias_C_dot_char", ["hello world", "second line", "third"], "vllCX<Esc>j."),
    ("vis_alias_S_dot_char", ["hello world", "second line", "third"], "vllSX<Esc>j."),
    ("vis_alias_R_dot_char", ["hello world", "second line", "third"], "vllRX<Esc>j."),
    ("vis_alias_D_dot_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlDj."),
    ("vis_alias_C_dot_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlCX<Esc>j."),
    ("vis_alias_X_dot_block", ["abcdef", "ghijkl", "mnopqr"], "l<C-v>jlXj."),
    ("vis_alias_D_backward_cursor", ["hello world", "second line", "third"], "$v0Dr@"),
    ("vis_alias_D_register", ["hello world", "second"], "vllD\"ap"),
    ("vis_alias_Y_register", ["hello world", "second"], "vllY\"ay$p"),
    ("vis_alias_C_register", ["hello world", "second"], "vllCX<Esc>\"ap"),
    ("block_insert_short_I", ["abcdef", "gh", "mnopqr"], "lll<C-v>jjIX<Esc>"),
    ("block_change_short_c", ["abcdef", "gh", "mnopqr"], "lll<C-v>jjcX<Esc>"),
    ("block_append_short_A", ["abcdef", "gh", "mnopqr"], "lll<C-v>jjAX<Esc>"),
    ("search_multiline_basic", ["foo", "bar", "baz"], "/foo\\nbar<CR>r@"),
    ("search_multiline_dot", ["aaa", "bbb", "ccc"], "/a.\\n.b<CR>r@"),
    ("search_multiline_caret", ["foo", "bar", "baz"], "/^foo\\nbar$<CR>r@"),
    ("search_multiline_n", ["foo", "bar", "foo", "baz", "bar"], "/foo\\nbar<CR>nr@"),
    ("search_multiline_N", ["foo", "bar", "foo", "baz", "bar"], "/foo\\nbar<CR>Nr@"),
    ("search_multiline_back", ["foo", "bar", "baz"], "G?foo\\nbar<CR>r@"),
    ("search_multiline_count_n", ["foo", "bar", "x", "foo", "bar"], "/foo\\nbar<CR>2nx"),
    ("search_multiline_count_N", ["foo", "bar", "x", "foo", "bar"], "G?foo\\nbar<CR>2Nx"),
    ("search_multiline_wrap", ["foo", "bar", "x"], "/foo\\nbar<CR>nx"),
    ("search_multiline_overlap", ["aa", "aa", "aa"], "/a\\na<CR>nx"),
    ("search_multiline_mid", ["x", "a", "b", "c"], "/a\\nb<CR>x"),
    ("search_multiline_startcol", ["xxfoo", "yybar"], "/foo\\nyy<CR>r@"),
    ("search_multiline_newline_start", ["foo", "bar"], "/\\nbar<CR>r@"),
    ("search_multiline_newline_back", ["foo", "bar"], "G$?\\nbar<CR>x"),
    ("search_multiline_dollar", ["foo", "bar"], "/$<CR>x"),
    ("search_multiline_dollar_end", ["foo", "bar"], "G$/$<CR>x"),
    ("search_multiline_caret_anchor", ["foo", "bar"], "G/^<CR>x"),
    ("search_multiline_vis", ["foo", "bar", "baz"], "/foo\\nbar<CR>vd"),
    ("search_multiline_vis_line", ["foo", "bar", "baz"], "/foo\\nbar<CR>Vd"),
    ("search_single_wrap", ["foo bar"], "ll/foo<CR>x"),
    ("search_single_wrap_mid", ["foo bar"], "l/foo<CR>x"),
    ("search_count_n", ["foo bar", "baz foo", "qux foo"], "/foo<CR>2nx"),
    ("search_count_N", ["foo bar", "baz foo", "qux foo"], "/foo<CR>2Nx"),
    ("search_count_bwd", ["foo bar", "baz foo", "qux foo"], "G$?foo<CR>2nx"),
    ("search_same_line_n", ["foo foo"], "/foo<CR>nx"),
    ("search_mid_wrap", ["foo bar", "baz"], "w/foo<CR>x"),
    ("search_after_eol", ["foo", "bar"], "/o\\n<CR>x"),
    ("search_empty_line_anchor", ["", "foo"], "/^<CR>x"),
    ("search_overlap_n", ["aaa"], "/aa<CR>nr@"),
    ("search_vim_alt", ["foo", "bar", "baz"], "/foo\\|bar<CR>r@"),
    ("search_vim_group", ["abcabc"], "/\\(abc\\)\\1<CR>r@"),
    ("search_vim_plus", ["aaab"], "/a\\+<CR>r@"),
    ("search_vim_opt", ["color", "colour"], "/colou\\?r<CR>r@"),
    ("search_vim_brace", ["aaab"], "/a\\{3}<CR>r@"),
    ("search_vim_brace_range", ["abbc", "abc", "abbbc"], "/ab\\{2,3}c<CR>r@"),
    ("search_vim_brace_nongreedy", ["abcd"], "/a[bc]\\{-}[cd]<CR>r@"),
    ("search_vim_literal_plus", ["a+b", "aab"], "/a+b<CR>r@"),
    ("search_vim_literal_paren", ["a(b)", "ab"], "/a(b)<CR>r@"),
    ("search_vim_literal_bar", ["a|b"], "/a|b<CR>r@"),
    ("search_vim_word_start", ["foo barfoobar"], "/\\<bar<CR>r@"),
    ("search_vim_word_end", ["foobar foo"], "/bar\\><CR>r@"),
    ("search_vim_case_ignore", ["Foo foo"], "/\\cfoo<CR>r@"),
    ("search_vim_digit", ["a1b"], "/\\d<CR>r@"),
    ("search_vim_vismagic", ["a+b"], "/\\va+b<CR>r@"),
    ("search_vim_percent_group", ["abc"], "/\\%(ab\\)c<CR>r@"),
    ("search_vim_class", ["a1b", "axb"], "/a[0-9]b<CR>r@"),
    ("search_vim_class_neg", ["a1b", "axb"], "/a[^0-9]b<CR>r@"),
    ("search_vim_dot_literal", ["a.b", "axb"], "/a\\.b<CR>r@"),
    ("search_vim_very_nomagic", ["a.b"], "/\\Va.b<CR>r@"),
    ("search_vim_multiline_alt", ["foo", "bar", "baz"], "/foo\\|bar<CR>nr@"),
    ("search_vim_alt_group", ["foo bar baz", "qux"], "/\\(foo\\|qux\\)<CR>r@"),
    ("search_vim_underscore_dot", ["a", "b", "c"], "/\\_.<CR>r@"),
]


def to_vimscript(keys):
    out = keys.replace("\\", "\\\\").replace('"', '\\"')
    for name in sorted(NAMED, key=len, reverse=True):
        out = out.replace(name, "\\" + name)
    return out


def nvim_run(lines, keys, workdir):
    path = os.path.join(workdir, "nvim.txt")
    out = os.path.join(workdir, "nvim_out.txt")
    script = os.path.join(workdir, "run.vim")
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    with open(script, "w", encoding="utf-8") as f:
        f.write(f'call feedkeys("{to_vimscript(keys + "<Esc>")}", "xt")\n')
        f.write(f"call writefile(getline(1, '$'), '{out}')\n")
        f.write("qa!\n")
    subprocess.run(
        [NVIM, "--headless", "-u", "NONE", "-i", "NONE", "-n", "-S", script, path],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=10,
    )
    with open(out, "r", encoding="utf-8") as f:
        return f.read().splitlines()


def to_pty_chunks(keys):
    chunks = []
    i = 0
    while i < len(keys):
        if keys[i] == "<":
            end = keys.find(">", i)
            if end != -1 and keys[i : end + 1] in NAMED:
                chunks.append(NAMED[keys[i : end + 1]])
                i = end + 1
                continue
        chunks.append(keys[i])
        i += 1
    return chunks


def rust_run(lines, keys, workdir):
    path = os.path.join(workdir, "rust.txt")
    with open(path, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "xterm-256color"
        os.execv(BINARY, [BINARY, path])
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))

    def drain(timeout=0.15):
        end = time.time() + timeout
        while time.time() < end:
            r, _, _ = select.select([fd], [], [], 0.02)
            if r:
                try:
                    if not os.read(fd, 65536):
                        break
                except OSError:
                    break

    time.sleep(0.25)
    drain(0.2)
    for chunk in to_pty_chunks(keys):
        os.write(fd, chunk.encode("utf-8"))
        time.sleep(0.06)
        drain(0.03)
    time.sleep(0.1)
    os.write(fd, b"\x1b")
    time.sleep(0.15)
    drain(0.05)
    os.write(fd, b":wq\r")
    deadline = time.time() + 3
    while time.time() < deadline:
        r = os.waitpid(pid, os.WNOHANG)
        if r[0] != 0:
            break
        time.sleep(0.03)
    else:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        return ["<timeout>"]
    try:
        os.close(fd)
    except OSError:
        pass
    with open(path, "r", encoding="utf-8") as f:
        return f.read().splitlines()


def main():
    if not NVIM:
        print("nvim not found; cannot run golden tests")
        return 2
    if not os.path.exists(BINARY):
        print(f"missing {BINARY}; run cargo build --release first")
        return 2
    only = sys.argv[1:]
    failures = []
    for name, lines, keys in CASES:
        if only and name not in only:
            continue
        with tempfile.TemporaryDirectory() as workdir:
            expected = nvim_run(lines, keys, workdir)
            actual = rust_run(lines, keys, workdir)
        ok = expected == actual
        print(f"{'PASS' if ok else 'FAIL'} {name}")
        if not ok:
            print(f"  keys:     {keys}")
            print(f"  nvim:     {expected}")
            print(f"  rim:      {actual}")
            failures.append(name)
    if failures:
        print(f"\n{len(failures)} failed: {', '.join(failures)}")
        return 1
    print("\nall golden cases passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
