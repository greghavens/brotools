//! Opens the desktop without a console window. Windows packages ship this as
//! "Bro Tools.exe" beside brotools.exe, which keeps the command line.
#![cfg_attr(windows, windows_subsystem = "windows")]
use std::{env, io, process::Command};

fn open() -> io::Result<()> {
    let name = format!("brotools{}", env::consts::EXE_SUFFIX);
    let mut command = Command::new(env::current_exe()?.with_file_name(name));
    command.arg("studio").args(env::args_os().skip(1).take(1));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let result = command.output()?;
    if result.status.success() {
        return Ok(());
    }
    Err(io::Error::other(
        String::from_utf8_lossy(&result.stderr).into_owned(),
    ))
}

fn main() {
    if let Err(error) = open() {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Bro Tools")
            .set_description(format!("Bro Tools could not start.\n{error}"))
            .show();
    }
}
