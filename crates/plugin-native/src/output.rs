//! Keeps the way to Bro Tools for the helper alone. What a plug-in prints would
//! otherwise land in the middle of a message. It goes to the error output.
use brotools_hosting::Result;
use std::fs::File;

/// The standard output, which nobody else has from here on. Call this before any
/// plug-in is loaded.
#[cfg(unix)]
pub fn keep_output() -> Result<File> {
    use std::os::fd::AsFd;
    let own = std::io::stdout().as_fd().try_clone_to_owned()?;
    rustix::stdio::dup2_stdout(std::io::stderr())?;
    Ok(own.into())
}
#[cfg(windows)]
pub fn keep_output() -> Result<File> {
    use std::os::windows::io::{AsHandle, AsRawHandle};
    use windows_sys::Win32::System::Console::{STD_OUTPUT_HANDLE, SetStdHandle};
    let own = std::io::stdout().as_handle().try_clone_to_owned()?;
    let other = std::io::stderr().as_raw_handle();
    // SAFETY: the handle is that of the error output, which stays open for as long
    // as the process lives. The call only notes it.
    #[allow(unsafe_code)]
    let done = unsafe { SetStdHandle(STD_OUTPUT_HANDLE, other) };
    match done {
        0 => Err(std::io::Error::last_os_error().into()),
        _ => Ok(own.into()),
    }
}
