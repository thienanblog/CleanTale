//! Real removal: the Trash / Recycle Bin, or permanent deletion.

use std::path::Path;

use crate::clean::{Mode, Remover};

pub struct SystemRemover {
    trash: trash::TrashContext,
}

impl SystemRemover {
    pub fn new() -> SystemRemover {
        #[allow(unused_mut)]
        let mut trash = trash::TrashContext::default();
        #[cfg(target_os = "macos")]
        {
            use trash::macos::{DeleteMethod, TrashContextExtMacos};
            // The crate's default asks Finder through AppleScript, which a sandboxed (Mac App
            // Store) app may not do. NSFileManager trashItem works on folders the user granted.
            trash.set_delete_method(DeleteMethod::NsFileManager);
        }
        SystemRemover { trash }
    }
}

impl Default for SystemRemover {
    fn default() -> Self {
        SystemRemover::new()
    }
}

impl Remover for SystemRemover {
    fn remove(&self, path: &Path, is_dir: bool, mode: Mode) -> Result<(), String> {
        match mode {
            Mode::Trash => self.trash.delete(path).map_err(|e| e.to_string()),
            // remove_dir_all does not follow symlinks inside the tree.
            Mode::Delete if is_dir => std::fs::remove_dir_all(path).map_err(|e| e.to_string()),
            Mode::Delete => std::fs::remove_file(path).map_err(|e| e.to_string()),
        }
    }
}
