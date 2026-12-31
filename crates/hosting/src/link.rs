//! The way between Bro Tools and a helper. It is one stream for both directions that
//! no plug-in can print into or read from: on Unix one end of a pair of sockets takes
//! the place of the standard input, and elsewhere the helper calls back on this
//! computer alone and shows a password. The standard output is not used at all.
//!
//! Either end can be cut at any time, which ends every read and write on it.
use super::{Helper, Result};
#[cfg(unix)]
use std::os::{
    fd::{AsFd, OwnedFd},
    unix::net::UnixStream,
};
use std::{
    hash::{BuildHasher, RandomState},
    io::{BufRead, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Tells the helper how it is reached. Without it that is its standard input.
const PORT: &str = "BROTOOLS_HELPER_PORT";
const ALONE: &str = "only Bro Tools starts this program";
/// How long who calls may take to show the password.
const SHOW: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub enum Stream {
    #[cfg(unix)]
    Pair(UnixStream),
    Net(TcpStream),
}
impl Stream {
    pub fn try_clone(&self) -> Result<Self> {
        Ok(match self {
            #[cfg(unix)]
            Self::Pair(s) => Self::Pair(s.try_clone()?),
            Self::Net(s) => Self::Net(s.try_clone()?),
        })
    }
    /// Ends all that goes on here, whoever waits for it.
    pub fn cut(&self) {
        let _ = match self {
            #[cfg(unix)]
            Self::Pair(s) => s.shutdown(Shutdown::Both),
            Self::Net(s) => s.shutdown(Shutdown::Both),
        };
    }
}
impl Read for Stream {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Pair(s) => s.read(to),
            Self::Net(s) => s.read(to),
        }
    }
}
impl Write for Stream {
    fn write(&mut self, from: &[u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Self::Pair(s) => s.write(from),
            Self::Net(s) => s.write(from),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
/// Starts a helper. `stop` is asked while it is waited for, and says why not to.
pub fn begin(
    helper: &Helper,
    args: &[&std::ffi::OsStr],
    stop: &dyn Fn() -> Result<()>,
) -> Result<(Child, Stream)> {
    stop()?;
    let mut command = helper.command()?;
    command.args(args);
    let failed = |e| format!("cannot start {}: {e}", helper.program.display());
    #[cfg(unix)]
    if !helper.net {
        let (own, other) = UnixStream::pair()?;
        command.stdin(Stdio::from(OwnedFd::from(other)));
        return Ok((command.spawn().map_err(failed)?, Stream::Pair(own)));
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let word = || format!("{:016x}", RandomState::new().hash_one(0));
    let password = [word(), word(), word(), word()].concat();
    command.env(PORT, listener.local_addr()?.port().to_string());
    let mut child = command.stdin(Stdio::piped()).spawn().map_err(failed)?;
    let called = (|| {
        let mut say = child.stdin.take().ok_or("no pipe to the helper")?;
        writeln!(say, "{password}")?;
        drop(say);
        loop {
            stop()?;
            if let Ok((mut stream, from)) = listener.accept() {
                // Whoever else calls is sent away.
                let mut shown = vec![0; password.len()];
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(SHOW))?;
                let right = from.ip().is_loopback() && stream.read_exact(&mut shown).is_ok();
                if right && shown == password.as_bytes() {
                    stream.set_read_timeout(None)?;
                    stream.set_nodelay(true)?;
                    return Ok(Stream::Net(stream));
                }
                continue;
            }
            if !matches!(child.try_wait(), Ok(None)) {
                return Err("the helper has ended".into());
            }
            thread::sleep(Duration::from_millis(2));
        }
    })();
    match called {
        Ok(stream) => Ok((child, stream)),
        Err(e) => {
            end(&mut child, Duration::from_secs(2));
            Err(e)
        }
    }
}
/// The other end, in the helper. Call it once, before any code of a plug-in runs.
pub fn join() -> Result<Stream> {
    if let Some(port) = std::env::var_os(PORT) {
        let port = port.to_str().ok_or("no port")?.parse::<u16>()?;
        let mut password = String::new();
        std::io::stdin().lock().read_line(&mut password)?;
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        stream.set_nodelay(true)?;
        stream.write_all(password.trim_end().as_bytes())?;
        return Ok(Stream::Net(stream));
    }
    #[cfg(unix)]
    {
        let own = std::io::stdin().as_fd().try_clone_to_owned()?;
        let own = UnixStream::from(own);
        // It is no socket if somebody else has started this.
        own.peer_addr().map_err(|_| ALONE)?;
        Ok(Stream::Pair(own))
    }
    #[cfg(not(unix))]
    Err(ALONE.into())
}
/// Kills it, and waits this long at most for the system to let go of it.
pub(crate) fn end(child: &mut Child, wait: Duration) {
    let _ = child.kill();
    let since = Instant::now();
    while matches!(child.try_wait(), Ok(None)) && since.elapsed() < wait {
        thread::sleep(Duration::from_millis(1));
    }
}
