mod buffer;
mod editor;
mod history;
mod input;
mod ui;

use std::env;
use std::io;
use std::path::PathBuf;

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let file = args.first().map(PathBuf::from);

    let mut editor = editor::Editor::new(file)?;
    editor.run()
}
