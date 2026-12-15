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
BINARY = os.path.join(ROOT, "target", "release", "vim-rust")
NVIM = shutil.which("nvim")

NAMED = {
    "<Esc>": "\x1b",
    "<CR>": "\r",
    "<BS>": "\x7f",
    "<Tab>": "\t",
    "<C-r>": "\x12",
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
        [NVIM, "--headless", "-u", "NONE", "-n", "-S", script, path],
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
            print(f"  vim-rust: {actual}")
            failures.append(name)
    if failures:
        print(f"\n{len(failures)} failed: {', '.join(failures)}")
        return 1
    print("\nall golden cases passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
