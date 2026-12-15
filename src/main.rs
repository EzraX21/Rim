mod buffer;
mod editor;
mod history;
mod input;
mod plugin;
mod ui;

use std::cell::RefCell;
use std::env;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

fn main() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let file = args.first().map(PathBuf::from);

    let editor = Rc::new(RefCell::new(editor::Editor::new(file)?));
    let host = Rc::new(
        plugin::PluginHost::new(Rc::clone(&editor))
            .map_err(|e| io::Error::other(e.to_string()))?,
    );
    host.load_default();
    editor::run(editor, host)
}
