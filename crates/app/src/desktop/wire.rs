//! The local socket for scripts: one JSON object on each line, and one line back for
//! each. Only programs of the same user get to it. What a line asks for is done by the
//! window, which answers through the channel that came along.
use super::*;
use serde_json::{Value, json};
#[cfg(windows)]
use std::net::{Ipv4Addr, TcpListener as Listener, TcpStream as Stream};
#[cfg(unix)]
use std::os::unix::{
    fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
    net::{UnixListener as Listener, UnixStream as Stream},
};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    sync::{
        atomic::AtomicU8,
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
};

/// What a line may ask for changes with this.
pub(super) const VERSION: u64 = 1;
/// Bytes in a line.
const LINE: usize = 1 << 16;
/// Scripts at a time.
const CALLS: usize = 4;
/// Lines of one script in a second. More of them wait.
const RATE: u32 = 100;
/// How long the window may take to begin with a line.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long the hello may take, on either side.
const HELLO: Duration = Duration::from_secs(3);
const NAME: &str = "Bro Tools";
const TURN: Duration = Duration::from_millis(100);

pub(super) enum Reply {
    /// It goes on in the background, and the answer comes once that is over.
    Later,
    Done(std::result::Result<Value, String>),
}
/// A line that waits for the window.
pub(super) struct Asked {
    pub line: Value,
    pub reply: SyncSender<Reply>,
    state: Arc<AtomicU8>,
}
const NEW: u8 = 0;
const TAKEN: u8 = 1;
const GONE: u8 = 2;
impl Asked {
    /// Whether it is still wanted. Nobody is told afterwards that nothing was done.
    pub fn take(&self) -> bool {
        self.state
            .compare_exchange(NEW, TAKEN, SeqCst, SeqCst)
            .is_ok()
    }
}
/// Where the socket is, or on Windows the file that says so.
pub(super) fn place() -> Result<PathBuf> {
    #[cfg(any(target_os = "macos", windows))]
    let folder = surfaces::settings("Script")?;
    #[cfg(not(any(target_os = "macos", windows)))]
    let folder = {
        let own = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let own = own.filter(|p| p.is_absolute() && !p.starts_with("/tmp"));
        own.ok_or("there is no runtime folder of this user (XDG_RUNTIME_DIR)")?
            .join("brotools")
    };
    Ok(folder.join("script"))
}

pub(super) struct Server {
    stop: Arc<AtomicBool>,
    asked: Receiver<Asked>,
    file: PathBuf,
    worker: Option<thread::JoinHandle<()>>,
    /// Whoever holds this answers scripts, and nobody else touches the socket. The
    /// system lets go of it, however the program ends.
    _own: std::fs::File,
}
impl Server {
    /// `wake` has the window look for lines.
    pub fn open(file: &Path, wake: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        let own = claim(file)?;
        let (listener, secret) = listen(file)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let (send, asked) = sync_channel(CALLS);
        let (halt, wake) = (stop.clone(), Arc::new(wake));
        let count = Arc::new(());
        let accept = move || {
            while !halt.load(Relaxed) {
                let Ok((stream, _)) = listener.accept() else {
                    thread::sleep(TURN);
                    continue;
                };
                if Arc::strong_count(&count) > CALLS {
                    let _ = tell(&stream, &refusal(&Value::Null, "too many scripts at once"));
                    continue;
                }
                let one = (count.clone(), halt.clone(), send.clone(), wake.clone());
                let secret = secret.clone();
                let talk = move || {
                    let (_count, halt, send, wake) = one;
                    // Whoever leaves in the middle of a line is not missed.
                    let _ = serve(&stream, secret.as_deref(), &halt, &send, &*wake);
                };
                let _ = thread::Builder::new().name("script".into()).spawn(talk);
            }
        };
        let worker = thread::Builder::new()
            .name("scripts".into())
            .spawn(accept)?;
        Ok(Self {
            stop,
            asked,
            file: file.into(),
            worker: Some(worker),
            _own: own,
        })
    }
    pub fn next(&self) -> Option<Asked> {
        self.asked.try_recv().ok()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = std::fs::remove_file(&self.file);
    }
}
/// Makes this the one Bro Tools of the user that answers. The folder is for the user
/// alone.
fn claim(file: &Path) -> Result<std::fs::File> {
    let folder = file.parent().ok_or("no folder for the socket")?;
    #[cfg(unix)]
    {
        let mut new = std::fs::DirBuilder::new();
        new.recursive(true).mode(0o700).create(folder)?;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    std::fs::create_dir_all(folder)?;
    let lock = file.with_extension("lock");
    let mut open = std::fs::OpenOptions::new();
    let own = open.write(true).create(true).truncate(false).open(lock)?;
    own.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => {
            "another running Bro Tools answers scripts already".into()
        }
        std::fs::TryLockError::Error(e) => Box::<dyn std::error::Error>::from(e),
    })?;
    Ok(own)
}
#[cfg(unix)]
fn listen(file: &Path) -> Result<(Listener, Option<String>)> {
    if let Ok(old) = file.symlink_metadata() {
        if !old.file_type().is_socket() {
            return Err(format!("{} is in the way", file.display()).into());
        }
        match Stream::connect(file) {
            // It knows nothing of the lock.
            Ok(_) => return Err("another running Bro Tools answers scripts already".into()),
            // Left behind by an owner that did not end well.
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => std::fs::remove_file(file)?,
            Err(e) => return Err(format!("{}: {e}", file.display()).into()),
        }
    }
    let listener = Listener::bind(file)?;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, None))
}
#[cfg(unix)]
fn connect(file: &Path) -> Result<Stream> {
    greet(Stream::connect(file)?, Value::Null)
}
/// Any program can call a port, so it has to know what is in a file of this user.
#[cfg(windows)]
fn listen(file: &Path) -> Result<(Listener, Option<String>)> {
    use std::hash::{BuildHasher, RandomState};
    let listener = Listener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let word = || format!("{:016x}", RandomState::new().hash_one(0));
    let secret = [word(), word(), word(), word()].concat();
    let port = listener.local_addr()?.port();
    let line = json!({"port": port, "secret": secret}).to_string();
    surfaces::write(file, line.as_bytes())?;
    Ok((listener, Some(secret)))
}
#[cfg(windows)]
fn connect(file: &Path) -> Result<Stream> {
    let own: Value = serde_json::from_slice(&std::fs::read(file)?)?;
    let port = own["port"].as_u64().and_then(|p| u16::try_from(p).ok());
    let at = (Ipv4Addr::LOCALHOST, port.ok_or("no port")?).into();
    greet(Stream::connect_timeout(&at, HELLO)?, own["secret"].clone())
}
/// Whoever is there has to say in a moment that it is Bro Tools.
fn greet(stream: Stream, secret: Value) -> Result<Stream> {
    tell(&stream, &json!({"hello": secret}))?;
    stream.set_read_timeout(Some(TURN))?;
    let until = Some(Instant::now() + HELLO);
    // Nothing else comes before the first command.
    let said = read(&mut BufReader::new(&stream), &AtomicBool::new(false), until)?;
    let said = said.ok_or("it gave no answer")?;
    let said: Value = serde_json::from_slice(&said).map_err(|_| "it gave no answer")?;
    if said["hello"] != NAME || said["version"] != VERSION {
        return Err("something else answered".into());
    }
    stream.set_read_timeout(None)?;
    Ok(stream)
}
fn tell(mut stream: &Stream, line: &Value) -> Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(format!("{line}\n").as_bytes())?;
    Ok(())
}
fn refusal(id: &Value, why: &str) -> Value {
    json!({"version": VERSION, "id": id, "ok": false, "error": why})
}
/// The next line, or none at the end of the script.
fn read(
    from: &mut BufReader<&Stream>,
    halt: &AtomicBool,
    until: Option<Instant>,
) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let late = || until.is_some_and(|until| Instant::now() > until);
        if late() {
            return Err("no hello came".into());
        }
        if halt.load(Relaxed) {
            return Ok(None);
        }
        if let Some(until) = until {
            let left = until.saturating_duration_since(Instant::now());
            // None at all would mean without an end.
            let left = left.clamp(Duration::from_millis(1), TURN);
            from.get_ref().set_read_timeout(Some(left))?;
        }
        // Piece by piece, so that nobody can hold this up with a byte now and then.
        let more = match from.fill_buf() {
            Ok(more) => more,
            // What has come so far stays in the line.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        // It can have come while this waited.
        if late() {
            return Err("no hello came".into());
        }
        if more.is_empty() {
            return Ok(Some(line).filter(|l| !l.is_empty()));
        }
        let end = more.iter().position(|b| *b == b'\n');
        let count = end.map_or(more.len(), |n| n + 1);
        line.extend_from_slice(&more[..count]);
        from.consume(count);
        if line.len() > LINE {
            return Err("a line is too long".into());
        }
        if end.is_some() {
            if until.is_some() {
                from.get_ref().set_read_timeout(Some(TURN))?;
            }
            return Ok(Some(line));
        }
    }
}
use std::io::ErrorKind;
fn serve(
    stream: &Stream,
    secret: Option<&str>,
    halt: &AtomicBool,
    send: &SyncSender<Asked>,
    wake: &(dyn Fn() + Send + Sync),
) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TURN))?;
    let mut from = BufReader::new(stream);
    // It may come first. On Windows it has to, with the secret.
    let mut first = None;
    if let Some(secret) = secret {
        let said = read(&mut from, halt, Some(Instant::now() + HELLO))?.ok_or("no hello")?;
        if serde_json::from_slice::<Value>(&said)?["hello"] != secret {
            return Err("the wrong secret".into());
        }
        first = Some(said);
    }
    let (mut since, mut count) = (Instant::now(), 0);
    loop {
        let next = match first.take() {
            Some(line) => Ok(Some(line)),
            None => read(&mut from, halt, None),
        };
        let line = match next {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(()),
            Err(e) => return tell(stream, &refusal(&Value::Null, &e.to_string())),
        };
        if line.trim_ascii().is_empty() {
            continue;
        }
        if since.elapsed() >= Duration::from_secs(1) {
            (since, count) = (Instant::now(), 0);
        }
        count += 1;
        if count > RATE {
            thread::sleep(Duration::from_secs(1).saturating_sub(since.elapsed()));
        }
        let line = match serde_json::from_slice::<Value>(&line) {
            Ok(line) if line.is_object() => line,
            Ok(_) => {
                tell(
                    stream,
                    &refusal(&Value::Null, "a line has to be a JSON object"),
                )?;
                continue;
            }
            Err(e) => {
                let why = format!("this is no JSON: {e}");
                tell(stream, &refusal(&Value::Null, &why))?;
                continue;
            }
        };
        if line.get("hello").is_some() {
            tell(stream, &json!({"hello": NAME, "version": VERSION}))?;
            continue;
        }
        let id = line["id"].clone();
        if !(id.is_null() || id.is_string() || id.is_number()) {
            tell(
                stream,
                &refusal(&Value::Null, "an id is a number or a text"),
            )?;
            continue;
        }
        if line.get("version").is_some_and(|v| *v != VERSION) {
            let why = format!("this Bro Tools speaks version {VERSION}");
            tell(stream, &refusal(&id, &why))?;
            continue;
        }
        match ask(line, halt, send, wake) {
            Ok(made) => {
                let done = json!({"version": VERSION, "id": id, "ok": true, "result": made});
                tell(stream, &done)?;
            }
            Err(why) => tell(stream, &refusal(&id, &why))?,
        }
    }
}
/// Has the window do it, and waits for what it says.
fn ask(
    line: Value,
    halt: &AtomicBool,
    send: &SyncSender<Asked>,
    wake: &(dyn Fn() + Send + Sync),
) -> std::result::Result<Value, String> {
    const CLOSED: &str = "Bro Tools does not answer scripts any more";
    let state = Arc::new(AtomicU8::new(NEW));
    // The window never waits for a script: there is room for both replies.
    let (reply, heard) = sync_channel(2);
    let asked = Asked {
        line,
        reply,
        state: state.clone(),
    };
    send.try_send(asked).map_err(|_| "Bro Tools is busy")?;
    let since = Instant::now();
    loop {
        wake();
        match heard.recv_timeout(TURN) {
            Ok(Reply::Done(made)) => return made,
            Ok(Reply::Later) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(CLOSED.into()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let gives_up = halt.load(Relaxed) || since.elapsed() > PATIENCE;
        let waits = || state.compare_exchange(NEW, GONE, SeqCst, SeqCst).is_ok();
        if gives_up && waits() {
            return Err("the window did not answer in time, so nothing was done".into());
        }
        if halt.load(Relaxed) {
            return Err(CLOSED.into());
        }
    }
}
/// Sends lines to the Bro Tools that runs, and gives each answer to `heard`. It ends
/// with the first line that was refused.
pub(super) fn talk(
    file: &Path,
    lines: impl Iterator<Item = Result<String>>,
    mut heard: impl FnMut(&str),
) -> Result<()> {
    let stream = connect(file).map_err(|e| {
        format!(
            "no running Bro Tools answers scripts ({e}). Turn on Preferences > Operation > {} there.",
            scripts::NAME
        )
    })?;
    let mut from = BufReader::new(&stream);
    for line in lines {
        let line = line?;
        let line = line.trim();
        // Notes in a file are not sent.
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.contains('\n') {
            return Err("one line at a time".into());
        }
        (&stream).write_all(format!("{line}\n").as_bytes())?;
        let mut answer = String::new();
        if from.read_line(&mut answer)? == 0 {
            return Err("Bro Tools has closed the connection".into());
        }
        heard(answer.trim_end());
        if serde_json::from_str::<Value>(&answer)?["ok"] != true {
            return Err("this line was refused, and none was sent after it".into());
        }
    }
    Ok(())
}
