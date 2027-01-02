//! One writer on the output stage, one independent analyzer. The stage never
//! reads a UI lock or waits for space. Large queues exist only when requested.
use super::{Feed, Slot, slot};
use brotools_engine::{Result, plugins::master_meter::Meter};
use rtrb::{Consumer, Producer, RingBuffer};
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

#[derive(Clone, Copy, Default)]
struct Reading {
    pass: u64,
    at: u64,
    sample: [f32; 2],
}

struct Writer {
    audio: Producer<Reading>,
    pass: u64,
    at: u64,
    lost: Arc<AtomicU64>,
}

impl Writer {
    fn send(&mut self, frames: &[[f32; 2]]) {
        let first = self.at;
        self.at += frames.len() as u64;
        if let Ok(chunk) = self.audio.write_chunk_uninit(frames.len()) {
            chunk.fill_from_iter(frames.iter().enumerate().map(|(i, &sample)| Reading {
                pass: self.pass,
                at: first + i as u64,
                sample,
            }));
        } else {
            self.lost.fetch_add(frames.len() as u64, Relaxed);
        }
    }
}

pub(super) struct Port {
    control: Slot<Option<Writer>>,
    writer: Option<Writer>,
}

impl Port {
    pub(super) fn begin(&mut self) {
        if !self.control.fresh.is_empty()
            && let Some(update) = self.control.next()
            && let Some(old) = std::mem::replace(&mut self.writer, update)
        {
            self.control.give_back(Some(old));
        }
    }
    pub(super) fn restart(&mut self) {
        if let Some(writer) = &mut self.writer {
            writer.pass += 1;
            writer.at = 0;
            writer.lost.store(0, Relaxed);
        }
    }
    pub(super) fn hear(&mut self, frames: &[[f32; 2]]) {
        if let Some(writer) = &mut self.writer {
            writer.send(frames);
        }
    }
}

pub struct Link {
    control: Feed<Option<Writer>>,
    listener: Option<Weak<AtomicBool>>,
}

pub(super) fn pair() -> (Link, Port) {
    let (control, slot) = slot();
    (
        Link {
            control,
            listener: None,
        },
        Port {
            control: slot,
            writer: None,
        },
    )
}

pub struct Worker {
    quit: Arc<AtomicBool>,
    task: Option<thread::JoinHandle<()>>,
    pub display: Arc<Mutex<Meter>>,
    pub rate: u32,
    pub threshold: f32,
    lost: Arc<AtomicU64>,
}

impl Worker {
    pub fn missed(&self) -> u64 {
        self.lost.load(Relaxed)
    }
    pub fn finished(&self) -> bool {
        self.task.as_ref().is_none_or(|t| t.is_finished())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.quit.store(true, Relaxed);
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

impl Link {
    pub fn close(&mut self) -> Result<()> {
        self.control.sweep();
        if self.listener.is_some() {
            self.control.send(None)?;
            self.listener = None;
        }
        Ok(())
    }
    pub fn watch(&mut self, rate: u32, threshold: f32, current: &mut Option<Worker>) -> Result<()> {
        self.control.sweep();
        if let Some(active) = current
            && self
                .listener
                .as_ref()
                .is_some_and(|w| w.ptr_eq(&Arc::downgrade(&active.quit)))
            && active.rate == rate
            && active.threshold == threshold
            && !active.finished()
        {
            return Ok(());
        }
        let display = Arc::new(Mutex::new(Meter::new(rate, threshold)?));
        let quit = Arc::new(AtomicBool::new(false));
        let lost = Arc::new(AtomicU64::new(0));
        let (audio, read) = RingBuffer::new((rate as usize / 2).clamp(16384, 131072));
        let (stop, view) = (quit.clone(), display.clone());
        let task = thread::Builder::new()
            .name("master-meter".into())
            .spawn(move || analyze(read, stop, view))?;
        let worker = Worker {
            quit,
            task: Some(task),
            display,
            rate,
            threshold,
            lost: lost.clone(),
        };
        self.control.send(Some(Writer {
            audio,
            pass: 0,
            at: 0,
            lost,
        }))?;
        self.listener = Some(Arc::downgrade(&worker.quit));
        *current = Some(worker);
        Ok(())
    }
}

fn analyze(mut read: Consumer<Reading>, quit: Arc<AtomicBool>, view: Arc<Mutex<Meter>>) {
    let mut block = [Reading::default(); 1024];
    let mut pass = 0;
    let mut next = 0;
    while !quit.load(Relaxed) {
        let done = read.is_abandoned();
        let (written, _) = read.pop_partial_slice(&mut block);
        if written.is_empty() {
            if done {
                if let Ok(mut meter) = view.lock() {
                    meter.gap(0);
                }
                return;
            }
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let Ok(mut meter) = view.lock() else { return };
        for item in written.iter() {
            if pass != item.pass {
                meter.clear();
                next = 0;
                pass = item.pass;
            }
            if next != item.at {
                meter.gap(item.at - next);
            }
            meter.push(std::slice::from_ref(&item.sample));
            next = item.at + 1;
        }
    }
}

#[test]
fn capture_resets_on_play_and_reports_lost_frames() -> Result<()> {
    let (mut link, mut port) = pair();
    let mut active = None;
    link.watch(48_000, 0., &mut active)?;
    let worker = active.unwrap();
    port.begin();
    port.hear(&[[2., 0.]; 32]);
    port.restart();
    port.hear(&[[0., 1.5]; 48]);
    port.hear(&vec![[0., 0.]; 24_001]);
    assert_eq!(worker.missed(), 24_001);
    port.hear(&[[0., 1.25]; 16]);
    link.close()?;
    port.begin();
    assert!(port.writer.is_none());
    link.close()?;
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while !worker.finished() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(Duration::from_millis(2));
    }
    let view = worker.display.lock().unwrap();
    assert_eq!(view.sample.peak, [0., 1.5]);
    assert_eq!(view.sample.events().len(), 2);
    assert_eq!(view.sample.events()[1].start, 24_049);
    assert!(view.reconstructed.peak[1] >= 1.5);
    Ok(())
}
