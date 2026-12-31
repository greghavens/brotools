//! The system's own dialogs. The window stands still behind them, so
//! whatever is played in the meantime is not meant for it.
use std::{
    cell::Cell,
    path::{Path, PathBuf},
};

thread_local! {
    static SHOWN: Cell<bool> = const { Cell::new(false) };
}
/// Whether there was one since this was last asked.
pub(super) fn shown() -> bool {
    SHOWN.take()
}
#[cfg(test)]
pub(super) fn pretend() {
    SHOWN.set(true);
}
#[cfg(test)]
thread_local! {
    /// What the next question and the next choice of a file or folder get.
    pub(super) static ANSWER: Cell<Option<rfd::MessageDialogResult>> = const { Cell::new(None) };
    pub(super) static FOLDER: Cell<Option<Option<PathBuf>>> = const { Cell::new(None) };
}

/// A question with Yes, No and Cancel.
pub(super) fn ask(title: &str, text: String) -> rfd::MessageDialogResult {
    SHOWN.set(true);
    #[cfg(test)]
    if let Some(answer) = ANSWER.take() {
        return answer;
    }
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(text)
        .set_buttons(rfd::MessageButtons::YesNoCancel)
        .show()
}
pub(super) struct FileDialog(rfd::FileDialog);
impl FileDialog {
    pub fn new() -> Self {
        Self(rfd::FileDialog::new())
    }
    pub fn add_filter(self, name: &str, ends: &[impl ToString]) -> Self {
        Self(self.0.add_filter(name, ends))
    }
    pub fn set_directory(self, path: impl AsRef<Path>) -> Self {
        Self(self.0.set_directory(path))
    }
    pub fn set_file_name(self, name: impl Into<String>) -> Self {
        Self(self.0.set_file_name(name))
    }
    pub fn set_title(self, title: impl Into<String>) -> Self {
        Self(self.0.set_title(title))
    }
    pub fn pick_file(self) -> Option<PathBuf> {
        SHOWN.set(true);
        #[cfg(test)]
        if let Some(file) = FOLDER.take() {
            return file;
        }
        self.0.pick_file()
    }
    pub fn pick_files(self) -> Option<Vec<PathBuf>> {
        SHOWN.set(true);
        self.0.pick_files()
    }
    pub fn pick_folder(self) -> Option<PathBuf> {
        SHOWN.set(true);
        #[cfg(test)]
        if let Some(folder) = FOLDER.take() {
            return folder;
        }
        self.0.pick_folder()
    }
    pub fn save_file(self) -> Option<PathBuf> {
        SHOWN.set(true);
        #[cfg(test)]
        if let Some(file) = FOLDER.take() {
            return file;
        }
        self.0.save_file()
    }
}
