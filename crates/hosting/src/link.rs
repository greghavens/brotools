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
/// So many can do so at once.
const CALLS: usize = 32;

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
/// Somebody who has called, and may be the helper.
struct Call {
    stream: TcpStream,
    shown: Vec<u8>,
    since: Instant,
}
impl Call {
    /// Whether it has shown the password, or never will. Does not wait.
    fn look(&mut self, password: &[u8]) -> Option<bool> {
        let mut some = [0; 64];
        let room = some.len().min(password.len() - self.shown.len());
        if self.stream.set_nonblocking(true).is_err() || self.since.elapsed() > SHOW {
            return Some(false);
        }
        match self.stream.read(&mut some[..room]) {
            Ok(0) => return Some(false),
            Ok(n) => self.shown.extend(&some[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return None,
            Err(_) => return Some(false),
        }
        if !password.starts_with(&self.shown) {
            return Some(false);
        }
        (self.shown.len() == password.len()).then_some(true)
    }
}
/// Waits for whoever knows the password, until `stop` says why not to. Whatever others do
/// that call, none of them is waited for.
fn greet(
    listener: &TcpListener,
    password: &[u8],
    mut stop: impl FnMut() -> Result<()>,
) -> Result<Stream> {
    listener.set_nonblocking(true)?;
    let mut calls: Vec<Call> = vec![];
    loop {
        stop()?;
        if let Ok((stream, from)) = listener.accept()
            && from.ip().is_loopback()
            && calls.len() < CALLS
        {
            calls.push(Call {
                stream,
                shown: vec![],
                since: Instant::now(),
            });
        }
        // Each shows its password bit by bit. Whoever does not know it is sent away.
        for n in (0..calls.len()).rev() {
            match calls[n].look(password) {
                None => {}
                Some(false) => _ = calls.remove(n),
                Some(true) => {
                    let stream = calls.remove(n).stream;
                    stream.set_nonblocking(false)?;
                    stream.set_nodelay(true)?;
                    return Ok(Stream::Net(stream));
                }
            }
        }
        thread::sleep(Duration::from_millis(2));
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
    let word = || format!("{:016x}", RandomState::new().hash_one(0));
    let password = [word(), word(), word(), word()].concat();
    command.env(PORT, listener.local_addr()?.port().to_string());
    let mut child = command.stdin(Stdio::piped()).spawn().map_err(failed)?;
    let called = (|| {
        let mut say = child.stdin.take().ok_or("no pipe to the helper")?;
        writeln!(say, "{password}")?;
        drop(say);
        // One that is quick has called, said all and ended before anybody looks.
        let mut gone = None;
        greet(&listener, password.as_bytes(), || {
            stop()?;
            if !matches!(child.try_wait(), Ok(None)) {
                let since = *gone.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_millis(500) {
                    return Err("the helper for plug-ins does not start".into());
                }
            }
            Ok(())
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_calls_and_says_nothing_holds_nobody_up() -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let place = listener.local_addr()?;
        let call = |says: &[u8]| -> Result<TcpStream> {
            let mut stream = TcpStream::connect(place)?;
            stream.write_all(says)?;
            Ok(stream)
        };
        // One is silent, one shows a part and one something else. They all stay.
        let _others = [call(b"")?, call(b"pass")?, call(b"wrong one")?];
        let since = Instant::now();
        let late = || match since.elapsed() < Duration::from_millis(300) {
            true => Ok(()),
            false => Err("too late".into()),
        };
        let told = greet(&listener, b"password", late).unwrap_err();
        assert_eq!(told.to_string(), "too late");
        assert!(since.elapsed() < Duration::from_millis(900));
        // The right one shows it in two parts, behind more of the others.
        let _more = [call(b"")?, call(b"passwore")?];
        let mut right = call(b"passw")?;
        let shows = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            right.write_all(b"ord and what follows").map(|()| right)
        });
        let since = Instant::now();
        let mut stream = greet(&listener, b"password", || Ok(()))?;
        assert!(since.elapsed() < Duration::from_millis(900));
        let _right = shows.join().map_err(|_| "nobody showed it")??;
        // Nothing of what follows was taken.
        let mut next = [0; 16];
        stream.read_exact(&mut next)?;
        assert_eq!(&next, b" and what follow");
        Ok(())
    }
}
