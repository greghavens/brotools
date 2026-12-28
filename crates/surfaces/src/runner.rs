use crate::{Command, Result, State, Surface, surface::Status};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel, sync_channel},
    },
    thread::{Builder, JoinHandle},
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_millis(5);
const QUEUE: usize = 256;
const BACKLOG: usize = 4096;

enum Order {
    Bank(usize),
}

#[derive(Default)]
struct Shared {
    state: Arc<State>,
    status: Vec<Status>,
}

/// A running surface. For the interface thread, never the audio callback. Dropping it
/// asks the thread to stop without waiting for a slow device.
pub struct Handle {
    commands: Receiver<Command>,
    orders: Option<Sender<Order>>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs the surface on its own thread. `wake` is called after new commands arrive, for
/// example to repaint a window.
pub fn spawn(mut surface: Surface, wake: impl Fn() + Send + 'static) -> Result<Handle> {
    let (tx, commands) = sync_channel(QUEUE);
    let (orders, inbox) = channel();
    let shared = Arc::new(Mutex::new(Shared::default()));
    let theirs = shared.clone();
    let thread = Builder::new().name("surfaces".into()).spawn(move || {
        let start = Instant::now();
        let mut waiting = VecDeque::new();
        loop {
            match inbox.recv_timeout(PERIOD) {
                Ok(Order::Bank(first)) => surface.set_bank(first),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let state = lock(&theirs).state.clone();
            for command in surface.poll(start.elapsed(), &state) {
                queue(&mut waiting, command);
            }
            if deliver(&tx, &mut waiting) {
                wake();
            }
            let status = surface.status();
            let mut shared = lock(&theirs);
            if shared.status != status {
                shared.status = status;
            }
        }
        waiting.extend(surface.close());
        deliver(&tx, &mut waiting);
    })?;
    Ok(Handle {
        commands,
        orders: Some(orders),
        shared,
        thread: Some(thread),
    })
}

/// A busy host gets the latest move, and every press and release.
fn queue(waiting: &mut VecDeque<Command>, command: Command) {
    if let Command::Fader { target: new, .. } = command
        && let Some(last @ Command::Fader { .. }) = waiting.back_mut()
        && matches!(*last, Command::Fader { target, .. } if target == new)
    {
        *last = command;
        return;
    }
    if waiting.len() >= BACKLOG {
        // Movement can be lost. Releases cannot.
        waiting.retain(|c| {
            !matches!(
                c,
                Command::Fader { .. }
                    | Command::Encoder { .. }
                    | Command::Knob { .. }
                    | Command::Jog { .. }
            )
        });
        if waiting.len() >= BACKLOG {
            waiting.pop_front();
        }
    }
    waiting.push_back(command);
}

fn deliver(tx: &SyncSender<Command>, waiting: &mut VecDeque<Command>) -> bool {
    let mut any = false;
    while let Some(command) = waiting.pop_front() {
        match tx.try_send(command) {
            Ok(()) => any = true,
            Err(TrySendError::Full(command)) => {
                waiting.push_front(command);
                break;
            }
            Err(TrySendError::Disconnected(_)) => {
                waiting.clear();
                break;
            }
        }
    }
    any
}

impl Handle {
    /// Commands since the last call.
    pub fn commands(&self) -> impl Iterator<Item = Command> + '_ {
        self.commands.try_iter()
    }

    /// Replaces what the surface shows. Cheap when nothing changed.
    pub fn show(&self, state: State) {
        let state = Arc::new(state);
        let old = std::mem::replace(&mut lock(&self.shared).state, state);
        // Freed outside the lock.
        drop(old);
    }

    pub fn set_bank(&self, first: usize) {
        if let Some(orders) = &self.orders {
            drop(orders.send(Order::Bank(first)));
        }
    }

    pub fn status(&self) -> Vec<Status> {
        lock(&self.shared).status.clone()
    }

    /// Stops, waits, and returns the last commands, with every release.
    pub fn stop(mut self) -> Vec<Command> {
        self.orders = None;
        let mut last: Vec<Command> = self.commands.try_iter().collect();
        if let Some(thread) = self.thread.take() {
            // The queue is drained above, so the thread can finish.
            drop(thread.join());
        }
        last.extend(self.commands.try_iter());
        last
    }
}
