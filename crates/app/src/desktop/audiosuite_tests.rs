//! The real window, driven with the mouse, on real files.
use super::*;
use egui::{Event, Modifiers, PointerButton};

struct Rig {
    studio: Studio,
    ctx: egui::Context,
    time: f64,
    dir: tempfile::TempDir,
}
impl Studio {
    /// Preview into the first window, as its button does.
    pub(in crate::desktop) fn preview_first(&mut self, reverse: bool) -> Result<()> {
        let mut own = self.suites.open.remove(0);
        own.job.reverse = reverse;
        let done = self.begin_audiosuite(&own, true);
        self.suites.open.insert(0, own);
        done
    }
    /// As the button of the wait does.
    pub(in crate::desktop) fn cancel_suite(&self) {
        let work = self.suites.work.iter();
        work.for_each(|w| w.progress.cancel());
    }
    /// A plug-in of others in the first window, at this level.
    pub(in crate::desktop) fn set_first(&mut self, id: u32, value: f64) {
        let own = self.suites.open[0].job.insert.foreign.as_mut();
        own.unwrap().values.insert(id, value);
    }
    pub(in crate::desktop) fn turn_first(&mut self, reverse: bool) {
        self.suites.open[0].job.reverse = reverse;
    }
    /// Render with the first window, and maybe change one's mind.
    pub(in crate::desktop) fn render_first(&mut self, cancel: bool) -> Result<()> {
        let id = self.suites.open[0].id;
        self.render_audiosuite(id)?;
        if let Some(work) = self.suites.work.as_ref().filter(|_| cancel) {
            work.progress.cancel();
        }
        Ok(())
    }
}
fn tone(n: usize) -> f32 {
    (n as f32 * 0.05).sin() * 0.25
}
impl Rig {
    /// One track with two clips and blank time between them.
    fn new(plugin: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let wav = dir.path().join("Voice.wav");
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        (0..48_000).for_each(|n| w.write_sample(tone(n)).unwrap());
        w.finalize().unwrap();
        let path = dir.path().join("Song.brotools");
        let mut doc = Session::stems(&path, &[wav]).unwrap();
        let clips = &mut doc.tracks[0].clips;
        clips[0].frames = 10_000;
        let mut second = clips[0].clone();
        (second.start, second.offset) = (20_000, 20_000);
        clips.push(second);
        let mut studio = Studio::default();
        studio.refresh(doc, path, MediaPool::default()).unwrap();
        let plugin = brotools_engine::plugins::spec(plugin).unwrap();
        studio.open_audiosuite(plugin);
        let mut rig = Self {
            studio,
            ctx: egui::Context::default(),
            time: 0.,
            dir,
        };
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig
    }
    /// As large as the plug-in in the window needs it.
    fn size(&self) -> egui::Vec2 {
        sized(spec(&self.studio.suites.open[0].job.insert.plugin).unwrap()).1
    }
    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        self.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size())),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let studio = &mut self.studio;
        let out = self.ctx.run(input, |ctx| {
            studio.poll_audiosuite(ctx);
            let mut own = studio.suites.open.remove(0);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| studio.audiosuite(ui, &mut own));
            studio.suites.open.insert(0, own);
        });
        let words = out.shapes.into_iter().filter_map(|s| match s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
            _ => None,
        });
        words.collect()
    }
    fn press(&mut self, pos: Pos2, pressed: bool) {
        self.frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    fn click(&mut self, pos: Pos2) {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.time -= 0.45;
        self.press(pos, true);
        self.time -= 0.45;
        self.press(pos, false);
        self.frame(vec![]);
    }
    /// Click these words, wherever they are.
    fn pick(&mut self, words: &str) {
        let shown = self.frame(vec![]);
        let found = shown.iter().rev().find(|w| w.0 == words);
        let place = found.unwrap_or_else(|| panic!("no {words} in {shown:?}")).1;
        self.click(place + vec2(4., 5.));
    }
    /// A button of the footer.
    fn foot(&mut self, left: f32) {
        self.click(pos2(left, self.size().y - 16.));
    }
    fn render(&mut self) {
        self.foot(415.);
        self.wait();
    }
    fn wait(&mut self) {
        let since = Instant::now();
        while self.studio.suites.busy() {
            assert!(since.elapsed() < Duration::from_secs(60));
            thread::sleep(Duration::from_millis(5));
            self.frame(vec![]);
        }
    }
    fn spans(&self) -> Vec<(u64, u64, u64)> {
        let clips = &self.studio.doc.as_ref().unwrap().tracks[0].clips;
        clips
            .iter()
            .map(|c| (c.start, c.offset, c.frames))
            .collect()
    }
    fn files(&self) -> Vec<String> {
        let all = std::fs::read_dir(self.dir.path()).unwrap();
        let names = all.map(|f| f.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }
    fn select(&mut self, range: std::ops::Range<u64>) {
        let mut span = tools::Span::new(0, range.start);
        span.extend(0, range.end);
        self.studio.span = Some(span);
        self.studio.selection = None;
    }
    fn own(&mut self) -> &mut Suite {
        &mut self.studio.suites.open[0]
    }
}

#[test]
fn a_render_is_one_step_and_leaves_the_source() {
    let mut rig = Rig::new("trim");
    let before = rig.studio.doc.clone();
    let source = rig.dir.path().join("Voice.wav");
    let hash = brotools_engine::file_sha256(&source).unwrap();
    rig.studio.selection = Some((0, 1));
    rig.render();
    // Two seconds of handles reach both ends of this recording.
    assert_eq!(rig.spans(), [(0, 0, 10_000), (20_000, 20_000, 10_000)]);
    assert_eq!(rig.files(), ["Voice-BroTrim_01.wav", "Voice.wav"]);
    assert_eq!(rig.studio.history.done(), 1);
    assert_eq!(rig.studio.selection, Some((0, 1)));
    assert_eq!(brotools_engine::file_sha256(&source).unwrap(), hash);
    rig.studio.action(Action::Undo(false));
    assert_eq!(rig.studio.doc, before);
    rig.studio.action(Action::Undo(true));
    let clips = &rig.studio.doc.as_ref().unwrap().tracks[0].clips;
    assert_eq!(clips[1].media, PathBuf::from("Voice-BroTrim_01.wav"));
    let mut rig = Rig::new("trim");
    rig.studio.selection = Some((0, 1));
    let before = rig.studio.doc.clone().unwrap();
    rig.click(pos2(245., 29.));
    assert!(!rig.own().playlist);
    rig.render();
    let next = rig.studio.doc.as_ref().unwrap();
    assert_eq!(next.tracks, before.tracks);
    assert_eq!(next.loose.len(), before.loose.len() + 1);
    assert_eq!(
        next.loose.last().unwrap().media,
        PathBuf::from("Voice-BroTrim_01.wav")
    );
    assert_eq!(rig.studio.selection, Some((0, 1)));
    rig.studio.action(Action::Undo(false));
    assert_eq!(rig.studio.doc.as_ref(), Some(&before));
}
#[test]
fn overwrite_print_keeps_original_and_undo_plays_the_backup() {
    let mut rig = Rig::new("trim");
    rig.own().handle = 0.;
    rig.studio.selection = Some((0, 0));
    rig.own().overwrite = true;
    rig.render();
    assert_eq!(rig.files(), ["Voice.wav"]);
    rig.own().overwrite = false;
    rig.render();
    let file = rig.dir.path().join("Voice-BroTrim_01.wav");
    let first = std::fs::read(&file).unwrap();
    rig.click(pos2(60., 46.));
    rig.pick("overwrite files");
    let p = &spec("trim").unwrap().params[0];
    rig.own().job.insert.set(p, -6.);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Cancel));
    rig.render();
    assert_eq!(std::fs::read(&file).unwrap(), first);
    assert_eq!(rig.files().len(), 2);
    assert_eq!(rig.studio.history.done(), 1);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Yes));
    rig.render();
    let second = std::fs::read(&file).unwrap();
    assert_ne!(
        brotools_engine::sha256(&first),
        brotools_engine::sha256(&second),
        "{}",
        rig.studio.status
    );
    assert_eq!(rig.files().len(), 3);
    assert_eq!(rig.studio.history.done(), 2);
    rig.studio.action(Action::Undo(false));
    let media = |r: &Rig| {
        r.dir
            .path()
            .join(&r.studio.doc.as_ref().unwrap().tracks[0].clips[0].media)
    };
    assert_ne!(media(&rig), file);
    assert_eq!(std::fs::read(media(&rig)).unwrap(), first);
    rig.studio.action(Action::Undo(true));
    assert_eq!(media(&rig), file);
    assert_eq!(std::fs::read(file).unwrap(), second);
}
#[test]
fn overwrite_a_time_range_only_inside_one_print() {
    let mut rig = Rig::new("trim");
    rig.studio.selection = Some((0, 1));
    rig.render();
    let path = rig.dir.path().join("Voice-BroTrim_01.wav");
    let bytes = std::fs::read(&path).unwrap();
    let reader = hound::WavReader::new(std::io::Cursor::new(&bytes)).unwrap();
    let spec = reader.spec();
    let stride = usize::from(spec.channels) * usize::from(spec.bits_per_sample / 8);
    let at = print_samples(std::io::Cursor::new(&bytes), spec, 48000)
        .unwrap()
        .start;
    rig.own().overwrite = true;
    rig.own()
        .job
        .insert
        .set(&super::spec("trim").unwrap().params[0], -6.);
    rig.studio.doc.as_mut().unwrap().tracks[0].clips[1].start = 19000;
    rig.select(21000..25000);
    let prior = rig.studio.doc.clone();
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Cancel));
    rig.render();
    assert_eq!(rig.studio.doc, prior);
    assert_eq!(rig.studio.history.done(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Yes));
    rig.render();
    let changed = std::fs::read(&path).unwrap();
    let (start, end) = (at + 22000 * stride, at + 26000 * stride);
    assert_eq!(&changed[..start], &bytes[..start]);
    assert_ne!(
        &changed[start..end],
        &bytes[start..end],
        "{}",
        rig.studio.status
    );
    assert_eq!(&changed[end..], &bytes[end..]);
    assert_eq!(
        rig.spans(),
        [
            (0, 0, 10000),
            (19000, 20000, 2000),
            (21000, 22000, 4000),
            (25000, 26000, 4000)
        ]
    );
    let latest = rig.studio.doc.clone();
    let digest = brotools_engine::sha256(&changed);
    for clip in &latest.as_ref().unwrap().tracks[0].clips[1..] {
        assert_eq!(clip.sha256.as_ref(), Some(&digest));
        assert_eq!(rig.dir.path().join(&clip.media), path);
    }
    rig.studio.action(Action::Undo(false));
    let tracks = &rig.studio.doc.as_ref().unwrap().tracks;
    assert_eq!(tracks[0].clips.len(), 2);
    assert_eq!(
        std::fs::read(rig.dir.path().join(&tracks[0].clips[1].media)).unwrap(),
        bytes
    );
    rig.studio.action(Action::Undo(true));
    assert_eq!(rig.studio.doc, latest);

    // The first overwrite left three adjacent trims of one recording.
    // Cross both boundaries and leave the two outer handles intact.
    let prior = rig.studio.doc.clone().unwrap();
    let range = 20000..27000;
    let row = &prior.tracks[0].clips;
    assert_eq!(print_run(row, &range), Some(vec![1, 2, 3]));
    for kind in 0..7 {
        let mut bad = row.clone();
        match kind {
            0 => bad[2].start += 1,
            1 => bad[2].start -= 1,
            2 => bad[2].offset += 1,
            3 => bad[2].media = bad[0].media.clone(),
            4 => bad[2].props.lock.edit = true,
            5 => bad[2].sha256 = None,
            _ => bad[2].muted = true,
        }
        assert!(print_run(&bad, &range).is_none());
    }
    let count = rig.files().len();
    rig.select(range.clone());
    let alias = rig.dir.path().join("Alias.wav");
    std::fs::hard_link(&path, &alias).unwrap();
    for media in [row[1].media.clone(), path.clone(), alias.clone()] {
        let mut extra = row[1].clone();
        extra.media = media;
        rig.studio.doc.as_mut().unwrap().loose.push(extra);
        rig.render();
        assert!(
            rig.studio.status.contains("unshared"),
            "{}",
            rig.studio.status
        );
        assert_eq!(rig.files().len(), count + 1);
        assert_eq!(std::fs::read(&path).unwrap(), changed);
        rig.studio.doc.as_mut().unwrap().loose.pop();
    }
    std::fs::remove_file(alias).unwrap();
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Cancel));
    rig.render();
    assert_eq!(rig.studio.doc.as_ref(), Some(&prior));
    assert_eq!(rig.files().len(), count);
    assert_eq!(std::fs::read(&path).unwrap(), changed);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Yes));
    rig.render();
    assert!(
        rig.studio.status.starts_with("Overwrote"),
        "{}",
        rig.studio.status
    );
    assert_eq!(rig.files().len(), count + 1);
    let joined = std::fs::read(&path).unwrap();
    let cuts = [21000, 22000, 26000, 28000].map(|n| at + n * stride);
    assert_eq!(&changed[..cuts[0]], &joined[..cuts[0]]);
    assert_eq!(&changed[cuts[3]..], &joined[cuts[3]..]);
    for edge in cuts.windows(2) {
        assert_ne!(&changed[edge[0]..edge[1]], &joined[edge[0]..edge[1]]);
    }
    assert_eq!(
        rig.spans(),
        [
            (0, 0, 10000),
            (19000, 20000, 1000),
            (20000, 21000, 1000),
            (21000, 22000, 4000),
            (25000, 26000, 2000),
            (27000, 28000, 2000)
        ]
    );
    let next = rig.studio.doc.clone();
    let digest = brotools_engine::sha256(&joined);
    for piece in &next.as_ref().unwrap().tracks[0].clips[1..] {
        assert_eq!(piece.sha256.as_ref(), Some(&digest));
        assert_eq!(rig.dir.path().join(&piece.media), path);
    }
    rig.studio.action(Action::Undo(false));
    let restored = &rig.studio.doc.as_ref().unwrap().tracks[0].clips;
    assert_eq!(restored.len(), row.len());
    for (c, previous) in restored[1..].iter().zip(&row[1..]) {
        assert_eq!(c.media, restored[1].media);
        assert_ne!(c.media, previous.media);
        assert_eq!(c.sha256, previous.sha256);
        assert_eq!(
            (c.start, c.offset, c.frames),
            (previous.start, previous.offset, previous.frames)
        );
    }
    assert_eq!(
        std::fs::read(rig.dir.path().join(&restored[1].media)).unwrap(),
        changed
    );
    rig.studio.action(Action::Undo(true));
    assert_eq!(rig.studio.doc, next);
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn overwrite_adjacent_prints_together_and_relink_pre_edit_autosave() -> Result<()> {
    let mut rig = Rig::new("trim");
    let root = rig.dir.path().canonicalize()?;
    let voice = std::fs::read(root.join("Voice.wav"))?;
    rig.studio.doc.as_mut().unwrap().tracks[0].clips[1].start = 10000;
    rig.own().whole = false;
    rig.own().handle = 0.05;
    rig.select(0..20000);
    rig.studio.render_first(true)?;
    rig.wait();
    assert_eq!(rig.files(), ["Voice.wav"]);
    rig.render();
    let before = rig.studio.doc.clone().unwrap();
    let row = &before.tracks[0].clips;
    assert_eq!(row.len(), 2, "{}", rig.studio.status);
    let paths = [0, 1].map(|i| root.join(&row[i].media));
    let originals = paths.each_ref().map(|p| std::fs::read(p).unwrap());
    assert_ne!(originals[0], originals[1]);
    assert_eq!(paths[0].parent(), paths[1].parent());
    assert_ne!(paths[0].parent(), Some(root.as_path()));
    let snapshot = rig.studio.autosave_into(&root.join("recovery"))?;
    let entries = rig.files();
    rig.own().overwrite = true;
    rig.own()
        .job
        .insert
        .set(&spec("trim").unwrap().params[0], -6.);
    let untouched = |rig: &Rig| {
        assert_eq!(rig.studio.history.done(), 1);
        assert_eq!(rig.files(), entries);
        assert_eq!(
            paths.each_ref().map(|p| std::fs::read(p).unwrap()),
            originals
        );
    };
    // A subset, a second reference to the later file and a saved project
    // are all refused before confirmation.
    rig.select(1000..9000);
    rig.render();
    assert!(
        rig.studio.status.contains("unshared"),
        "{}",
        rig.studio.status
    );
    untouched(&rig);
    rig.select(2000..15000);
    rig.studio.doc.as_mut().unwrap().loose.push(row[1].clone());
    rig.render();
    assert!(
        rig.studio.status.contains("unshared"),
        "{}",
        rig.studio.status
    );
    rig.studio.doc.as_mut().unwrap().loose.pop();
    untouched(&rig);
    rig.studio.saved = Some(before.clone());
    rig.render();
    assert!(
        rig.studio.status.contains("saved session"),
        "{}",
        rig.studio.status
    );
    rig.studio.saved = None;
    untouched(&rig);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Cancel));
    rig.render();
    assert_eq!(rig.studio.doc.as_ref(), Some(&before));
    assert_eq!(rig.studio.status, "Overwrite cancelled");
    untouched(&rig);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Yes));
    rig.render();
    assert!(
        rig.studio.status.starts_with("Overwrote 2"),
        "{}",
        rig.studio.status
    );
    assert_eq!(rig.studio.history.done(), 2);
    assert_eq!(rig.files().len(), entries.len() + 1);
    let next = rig.studio.doc.clone().unwrap();
    assert_eq!(next.tracks[0].clips.len(), 4);
    for i in 0..2 {
        let bytes = &originals[i];
        let reader = hound::WavReader::new(std::io::Cursor::new(bytes))?;
        let spec = reader.spec();
        let stride = usize::from(spec.channels) * usize::from(spec.bits_per_sample / 8);
        let data = print_samples(
            std::io::Cursor::new(bytes),
            spec,
            u64::from(reader.duration()),
        )?;
        let at = data.start + stride * row[i].offset as usize;
        let (lo, hi) = if i == 0 {
            (at + 2000 * stride, at + 10000 * stride)
        } else {
            (at, at + 5000 * stride)
        };
        let changed = std::fs::read(&paths[i])?;
        assert_eq!(&changed[..lo], &bytes[..lo]);
        assert_ne!(&changed[lo..hi], &bytes[lo..hi]);
        assert_eq!(&changed[hi..], &bytes[hi..]);
        let hash = brotools_engine::sha256(&changed);
        for clip in &next.tracks[0].clips[i * 2..i * 2 + 2] {
            assert_eq!(clip.media, row[i].media);
            assert_eq!(clip.sha256.as_ref(), Some(&hash));
        }
    }
    rig.studio.action(Action::Undo(false));
    let undone = &rig.studio.doc.as_ref().unwrap().tracks[0].clips;
    assert_eq!(undone.len(), 2);
    let backup = root.join(&undone[0].media).parent().unwrap().to_owned();
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("-backup-")
    );
    for (i, clip) in undone.iter().enumerate() {
        assert_eq!(root.join(&clip.media).parent(), Some(backup.as_path()));
        assert_eq!(std::fs::read(root.join(&clip.media))?, originals[i]);
        assert_eq!(clip.sha256, row[i].sha256);
    }
    rig.studio.action(Action::Undo(true));
    assert_eq!(rig.studio.doc.as_ref(), Some(&next));
    let project = root.join("Updated.brotools");
    next.save_new(&project)?;
    let loaded = Session::load(&project)?;
    assert_eq!(loaded.tracks[0].clips, next.tracks[0].clips);
    loaded.prepare(&project)?;
    drop(rig.studio);
    // Recovery uses only the disk snapshot and complete sibling backup.
    let autosave = Session::load(&snapshot)?;
    let matches = autosave.media_candidates(&snapshot, &backup)?;
    assert_eq!(matches.len(), 2);
    assert!(matches.iter().all(|m| m.identified && m.exact.len() == 1));
    let copy =
        autosave.collect_with_pool(&snapshot, &root.join("Recovered"), Some(&backup), None)?;
    let restored = Session::load(&copy)?;
    restored.prepare(&copy)?;
    for (i, clip) in restored.tracks[0].clips.iter().enumerate() {
        assert_eq!(clip.sha256, row[i].sha256);
        assert_eq!(
            std::fs::read(copy.parent().unwrap().join(&clip.media))?,
            originals[i]
        );
    }
    assert_eq!(std::fs::read(root.join("Voice.wav"))?, voice);
    Ok(())
}
#[test]
fn overwrite_with_handles_preserves_every_byte_outside_the_clip() {
    let mut rig = Rig::new("trim");
    rig.studio.selection = Some((0, 1));
    rig.render();
    let file = rig.dir.path().join("Voice-BroTrim_01.wav");
    let original = std::fs::read(&file).unwrap();
    let reader = hound::WavReader::new(std::io::Cursor::new(&original)).unwrap();
    assert_eq!(reader.duration(), 48_000);
    let stride =
        usize::from(reader.spec().channels) * usize::from(reader.spec().bits_per_sample / 8);
    let format = reader.spec();
    let mut extended = original.clone();
    extended.extend_from_slice(b"JUNK\x04\0\0\0test");
    let size = u32::try_from(extended.len() - 8).unwrap();
    extended[4..8].copy_from_slice(&size.to_le_bytes());
    let samples = print_samples(std::io::Cursor::new(&extended), format, 48_000).unwrap();
    assert_eq!(samples.end, original.len());
    assert!(
        print_samples(
            std::io::Cursor::new(&original[..samples.end - 1]),
            format,
            48_000
        )
        .is_err()
    );
    let start = reader.into_inner().position() as usize + 20_000 * stride;
    let end = start + 10_000 * stride;
    rig.own().overwrite = true;
    rig.own()
        .job
        .insert
        .set(&spec("trim").unwrap().params[0], -6.);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Cancel));
    rig.render();
    assert_eq!(std::fs::read(&file).unwrap(), original);
    picker::ANSWER.set(Some(rfd::MessageDialogResult::Yes));
    rig.render();
    let changed = std::fs::read(&file).unwrap();
    assert_ne!(changed, original, "{}", rig.studio.status);
    assert_eq!(&changed[..start], &original[..start]);
    assert_eq!(&changed[end..], &original[end..]);
    assert_ne!(&changed[start..end], &original[start..end]);
    let clip = &rig.studio.doc.as_ref().unwrap().tracks[0].clips[1];
    assert_eq!(
        (clip.start, clip.offset, clip.frames),
        (20_000, 20_000, 10_000)
    );
    assert_eq!(clip.sha256, Some(brotools_engine::sha256(&changed)));
    rig.studio.action(Action::Undo(false));
    let backup = &rig.studio.doc.as_ref().unwrap().tracks[0].clips[1];
    assert_eq!(
        std::fs::read(rig.dir.path().join(&backup.media)).unwrap(),
        original
    );
    rig.studio.action(Action::Undo(true));
    assert_eq!(std::fs::read(&file).unwrap(), changed);
    assert_eq!(rig.spans()[1], (20_000, 20_000, 10_000));
}
#[test]
fn peak_and_rms_search_leaves_the_session_alone() -> Result<()> {
    let mut rig = Rig::new("trim");
    rig.select(0..4800);
    let before = rig.studio.doc.clone();
    rig.studio.find_levels()?;
    rig.wait();
    assert!(
        rig.studio.status.contains("peak -12.04 dBFS"),
        "{}",
        rig.studio.status
    );
    assert!(rig.studio.status.contains("RMS"));
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.files(), ["Voice.wav"]);
    assert_eq!(rig.studio.history.done(), 0);
    Ok(())
}
#[test]
fn time_shift_trim_uses_the_clicked_edge_and_preserves_the_other_end() -> Result<()> {
    use tools::Zone::{TrimEnd, TrimStart};
    for (edge, to, at, length) in [
        (TrimStart, 15000, 15000, 15000),
        (TrimEnd, 25000, 20000, 5000),
    ] {
        let mut rig = Rig::new("trim");
        rig.studio.tool = tools::Tool::Trim;
        rig.studio.warps.tce = true;
        rig.studio.preferences.usual.tce_shift = true;
        rig.studio.preferences.usual.tce_mode = brotools_engine::Elastic::Varispeed;
        rig.studio.doc.as_mut().unwrap().tracks[0].clips[1].muted = true;
        rig.select(100..900);
        let before = rig.studio.doc.clone();
        rig.studio.run(Action::Edge(0, 1, edge, to))?;
        rig.wait();
        assert_eq!(
            rig.spans(),
            [(0, 0, 10000), (at, 0, length)],
            "{}",
            rig.studio.status
        );
        let clip = &rig.studio.doc.as_ref().unwrap().tracks[0].clips[1];
        assert!(clip.muted);
        let file = rig.dir.path().join(&clip.media);
        let mut wav = hound::WavReader::open(file)?;
        let signal = wav
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let cycles = signal
            .windows(2)
            .filter(|p| p[0] <= 0. && p[1] > 0.)
            .count();
        assert!(cycles.abs_diff(80) <= 1, "{cycles}");
        rig.studio.action(Action::Undo(false));
        assert_eq!(rig.studio.doc, before);
    }
    let mut rig = Rig::new("trim");
    let before = rig.studio.doc.clone();
    rig.studio.time_trim(0, 1, true, 9000)?;
    rig.wait();
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.files(), ["Voice.wav"]);
    assert!(
        rig.studio.status.contains("Leave space"),
        "{}",
        rig.studio.status
    );
    rig.studio
        .doc
        .as_mut()
        .unwrap()
        .group_clips(&[0].into(), 0..30000, None)?;
    rig.studio.tool = tools::Tool::Trim;
    rig.studio.warps.tce = true;
    rig.studio.preferences.usual.tce_shift = true;
    let before = rig.studio.doc.clone();
    rig.studio.run(Action::Edge(0, 1, TrimEnd, 25000))?;
    rig.wait();
    assert!(
        rig.studio.status.contains("ungrouped"),
        "{}",
        rig.studio.status
    );
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.files(), ["Voice.wav"]);
    Ok(())
}
#[test]
fn offline_placement_is_undoable() -> Result<()> {
    use brotools_engine::audiosuite::Command;
    use brotools_engine::audiosuite::TimeFit;
    for (command, playlist) in [
        (Command::Time(TimeFit::new(653)), true),
        (Command::Time(TimeFit::new(653)), false),
        (Command::Reverse, true),
        (Command::RemoveDc, false),
        (Command::Invert, true),
        (Command::Invert, false),
        (Command::Duplicate, true),
        (Command::Duplicate, false),
    ] {
        let mut rig = Rig::new("trim");
        let before = rig.studio.doc.clone();
        rig.select(100..900);
        rig.studio.print_command(command, playlist)?;
        rig.wait();
        assert_eq!(rig.studio.history.done(), 1, "{}", rig.studio.status);
        let after = rig.studio.doc.as_ref().unwrap();
        assert_eq!(after.tracks != before.as_ref().unwrap().tracks, playlist);
        if !playlist {
            assert_eq!(after.loose.len(), 1);
        }
        rig.studio.action(Action::Undo(false));
        assert_eq!(rig.studio.doc, before);
    }
    Ok(())
}
#[test]
fn the_popups_choose_one_long_file() {
    let mut rig = Rig::new("trim");
    rig.select(0..30_000);
    rig.click(pos2(60., 46.));
    rig.pick("create continuous file");
    rig.click(pos2(200., 46.));
    rig.pick("entire selection");
    assert_eq!(rig.own().job.files, Files::Continuous);
    assert_eq!(rig.own().job.pass, Pass::Selection);
    rig.render();
    // The first clip has nothing ahead of it.
    assert_eq!(rig.spans(), [(0, 0, 30_000)]);
    assert!(rig.studio.span.is_some());
}
#[test]
fn whole_files_and_handles_exclude_each_other() {
    let mut rig = Rig::new("trim");
    rig.own().handle = 0.;
    rig.select(1_000..2_000);
    rig.render();
    assert_eq!(rig.spans()[1], (1_000, 0, 1_000));
    rig.studio.action(Action::Undo(false));
    rig.select(1_000..2_000);
    rig.foot(299.);
    assert!(rig.own().whole);
    rig.render();
    assert_eq!(rig.spans()[1], (1_000, 1_000, 1_000));
    // One pass over the selection has no handles at all.
    rig.own().job.pass = Pass::Selection;
    rig.foot(299.);
    assert!(rig.own().whole, "the button is out of use");
}
#[test]
fn a_render_without_a_selection_says_so() {
    let mut rig = Rig::new("trim");
    let before = rig.studio.doc.clone();
    rig.render();
    let shown = rig.frame(vec![]);
    assert!(shown.iter().any(|w| w.0.contains("Select the audio clips")));
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.studio.history.done(), 0);
}
#[test]
fn a_render_leaves_the_clips_beside_a_lane_alone() {
    let mut rig = Rig::new("trim");
    rig.select(0..20_000);
    rig.studio.span = rig.studio.span.take().map(|s| s.in_lane(Some(1)));
    let (before, files) = (rig.studio.doc.clone(), rig.files());
    rig.render();
    let shown = rig.frame(vec![]);
    assert!(shown.iter().any(|w| w.0.contains(lane_edit::CLIPS)));
    assert_eq!((&rig.studio.doc, rig.files()), (&before, files));
    assert_eq!(rig.studio.history.done(), 0);
    // On the track it renders.
    rig.select(0..20_000);
    rig.render();
    assert_ne!(rig.studio.doc, before);
}
#[test]
fn edits_made_meanwhile_are_not_lost() {
    let mut rig = Rig::new("trim");
    rig.studio.selection = Some((0, 0));
    let own = rig.studio.suites.open.remove(0);
    rig.studio.begin_audiosuite(&own, false).unwrap();
    rig.studio.suites.open.push(own);
    // A fader on a control surface may move, and stays where it is.
    rig.studio.doc.as_mut().unwrap().tracks[0].gain = 0.25;
    rig.wait();
    assert_eq!(rig.studio.doc.as_ref().unwrap().tracks[0].gain, 0.25);
    assert_eq!(rig.studio.history.done(), 1);
    // Counted ahead of the render, which may write its file at once.
    let files = rig.files();
    let own = rig.studio.suites.open.remove(0);
    rig.studio.selection = Some((0, 0));
    rig.studio.begin_audiosuite(&own, false).unwrap();
    rig.studio.suites.open.push(own);
    rig.studio.doc.as_mut().unwrap().tracks[0].clips.pop();
    rig.wait();
    assert!(
        rig.studio.status.contains("changed"),
        "{}",
        rig.studio.status
    );
    assert_eq!(rig.spans().len(), 1);
    assert_eq!(rig.files().len(), files.len());
    for worker_error in [false, true] {
        let mut rig = Rig::new("trim");
        rig.studio.selection = Some((0, 0));
        let mut own = rig.studio.suites.open.remove(0);
        own.playlist = false;
        if worker_error {
            rig.studio.doc.as_mut().unwrap().tracks[0].clips[0].media = "missing.wav".into();
            rig.studio.pool = MediaPool::default();
        }
        let files = rig.files();
        rig.studio.begin_audiosuite(&own, false).unwrap();
        rig.studio.suites.open.push(own);
        if !worker_error {
            rig.studio.doc.as_mut().unwrap().tracks[0].clips.pop();
        }
        let before = rig.studio.doc.clone();
        rig.wait();
        assert!(
            rig.studio.status.starts_with("Error"),
            "{}",
            rig.studio.status
        );
        assert_eq!(rig.files(), files);
        assert_eq!(rig.studio.doc, before);
        assert_eq!(rig.studio.history.done(), 0);
    }
}
#[test]
fn cancelling_changes_nothing() {
    let mut rig = Rig::new("verb");
    let (before, files) = (rig.studio.doc.clone(), rig.files());
    rig.select(0..30_000);
    let own = rig.studio.suites.open.remove(0);
    rig.studio.begin_audiosuite(&own, false).unwrap();
    rig.studio.suites.open.push(own);
    rig.studio.suites.work.as_ref().unwrap().progress.cancel();
    rig.wait();
    assert_eq!(rig.studio.history.done(), 0);
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.files(), files);
    assert!(rig.studio.status.contains("cancelled"));
}
#[test]
fn a_cancel_that_comes_late_still_counts() {
    let mut rig = Rig::new("trim");
    let (before, files) = (rig.studio.doc.clone(), rig.files());
    for preview in [false, true] {
        rig.select(0..30_000);
        rig.studio.action(Action::Stop);
        let mut own = rig.studio.suites.open.remove(0);
        if preview {
            own.load(spec("verb").unwrap().into());
            own.job.reverse = true;
        }
        rig.studio.begin_audiosuite(&own, preview).unwrap();
        rig.studio.suites.open.push(own);
        // All of it is done, and only then the button is pressed.
        let since = Instant::now();
        while !rig
            .studio
            .suites
            .work
            .as_ref()
            .unwrap()
            .thread
            .is_finished()
        {
            assert!(since.elapsed() < Duration::from_secs(60));
            thread::sleep(Duration::from_millis(5));
        }
        rig.studio.suites.work.as_ref().unwrap().progress.cancel();
        rig.wait();
        assert_eq!(rig.studio.history.done(), 0);
        assert_eq!(rig.studio.doc, before);
        assert_eq!(rig.files(), files);
        assert!(rig.studio.suites.preview.is_none());
    }
}
#[test]
fn a_locked_clip_is_asked_about() {
    let mut rig = Rig::new("trim");
    let doc = rig.studio.doc.as_mut().unwrap();
    doc.tracks[0].clips[0].props.lock.edit = true;
    let (before, files) = (rig.studio.doc.clone(), rig.files());
    rig.select(2_000..4_000);
    rig.render();
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.files(), files);
    let Some(edit_dialogs::Dialog::Locked(edit)) = rig.studio.editing.dialog.take() else {
        panic!("{}", rig.studio.status);
    };
    rig.studio.allow(*edit);
    rig.wait();
    assert_eq!(rig.spans().len(), 4, "{}", rig.studio.status);
    assert_eq!(rig.files().len(), files.len() + 1);
    // What is left of it stays locked, and listening needs no leave.
    let clips = &rig.studio.doc.as_ref().unwrap().tracks[0].clips;
    assert!(clips[0].props.lock.edit && clips[1].props.lock.edit);
    rig.foot(28.);
    assert!(rig.studio.suites.preview.is_some(), "{}", rig.studio.status);
}
#[test]
fn the_print_stays_selected_among_clips_of_one_start() {
    let mut rig = Rig::new("trim");
    let doc = rig.studio.doc.as_mut().unwrap();
    let clips = &mut doc.tracks[0].clips;
    clips.truncate(1);
    let mut lower = clips[0].clone();
    lower.offset = 20_000;
    clips[0].props.layer = 1;
    clips.push(lower);
    rig.studio.selection = Some((0, 0));
    for n in 1..=2 {
        rig.render();
        let (_, at) = rig.studio.selection.unwrap();
        let clips = &rig.studio.doc.as_ref().unwrap().tracks[0].clips;
        assert_eq!(clips[at].props.layer, 1, "render {n}");
        assert!(clips[at].media.to_string_lossy().contains("BroTrim"));
        assert_eq!(clips[1 - at].media.file_name().unwrap(), "Voice.wav");
    }
}
#[test]
fn the_print_stays_selected_among_clips_that_are_all_alike() {
    let mut rig = Rig::new("trim");
    let doc = rig.studio.doc.as_mut().unwrap();
    let clips = &mut doc.tracks[0].clips;
    clips.truncate(1);
    clips.push(clips[0].clone());
    rig.studio.selection = Some((0, 1));
    for n in 1..=2 {
        rig.render();
        let (_, at) = rig.studio.selection.unwrap();
        let clips = &rig.studio.doc.as_ref().unwrap().tracks[0].clips;
        assert_eq!(clips.len(), 2);
        let media = clips[at].media.to_string_lossy();
        assert!(media.contains("BroTrim"), "render {n}: {media}");
        assert_eq!(clips[1 - at].media.file_name().unwrap(), "Voice.wav");
    }
}
#[test]
fn bypass_brings_back_the_sound_ahead_of_a_reversed_print() {
    let mut rig = Rig::new("verb");
    rig.studio.selection = Some((0, 0));
    rig.own().job.reverse = true;
    rig.foot(28.);
    rig.wait();
    let doc = rig.studio.suites.preview.as_ref().unwrap().doc.clone();
    assert_eq!(doc.tracks.len(), 3);
    let heard = |bypass| turned(&doc, true, bypass).into_iter().map(|t| t.1.gain);
    assert_eq!(heard(false).collect::<Vec<_>>(), [1., 0.]);
    assert_eq!(heard(true).collect::<Vec<_>>(), [0., 1.]);
    let media = |n: usize| doc.tracks[n].clips[0].media.file_name().unwrap().to_owned();
    assert_eq!(media(1), "Voice.wav");
    assert_ne!(media(0), media(1));
    assert!(turned(&doc, false, true).is_empty());
}
#[test]
fn pitch_preview_leaves_the_reference_out_of_the_session() -> Result<()> {
    use brotools_engine::audiosuite::{Command, TimeFit};
    let mut rig = Rig::new("trim");
    rig.select(0..10000);
    let before = rig.studio.doc.clone();
    rig.studio.open_time_fit(true)?;
    let form = rig.studio.suites.duration.as_mut().unwrap();
    form.fit = TimeFit::new(10000).pitch(10000, 1200, false, 0);
    let id = form.id;
    let mut own = Suite::new(id, Choice::Own(spec("trim").unwrap()));
    own.job = Command::Time(form.fit).job();
    own.handle = 0.;
    rig.studio.begin_audiosuite(&own, true)?;
    rig.wait();
    let preview = rig
        .studio
        .suites
        .preview
        .as_ref()
        .ok_or_else(|| rig.studio.status.clone())?;
    assert_eq!(
        preview.doc.tracks.last().unwrap().inserts[0].plugin,
        "signal"
    );
    assert_eq!(preview.owner, id);
    {
        let mut player = preview
            .doc
            .metered(&rig.studio.path, &mut rig.studio.pool)?;
        assert_eq!(player.end(), 5000);
        let mut print = vec![[0.; 2]; 5000];
        player.play();
        player.render(&mut print);
        let cycles = print
            .windows(2)
            .filter(|p| p[0][0] <= 0. && p[1][0] > 0.)
            .count();
        assert!(cycles.abs_diff(80) <= 1, "{cycles}");
        let mut isolate = preview.doc.clone();
        let (tone, rest) = isolate.tracks.split_last_mut().unwrap();
        for track in rest {
            track.mute = true;
        }
        let mut insert = tone.inserts[0].clone();
        insert.set(&spec("signal").unwrap().params[1], -24.);
        let mut player = isolate.metered(&rig.studio.path, &mut rig.studio.pool)?;
        let controls = player.controls();
        let reference = controls.last().unwrap()[0].as_ref().unwrap();
        reference.update(&insert);
        let mut frames = vec![[0.; 2]; 4800];
        player.play();
        player.render(&mut frames);
        let cycles = frames
            .windows(2)
            .filter(|p| p[0][0] <= 0. && p[1][0] > 0.)
            .count();
        assert!(cycles.abs_diff(44) <= 1, "{cycles}");
    }
    let folder = preview._folder.as_ref().unwrap().path().to_owned();
    assert!(folder.is_dir());
    rig.studio.suites.duration = None;
    rig.frame(vec![]);
    assert!(rig.studio.suites.preview.is_none());
    assert!(!folder.exists());
    assert_eq!(rig.studio.doc, before);
    assert_eq!(rig.files(), ["Voice.wav"]);
    Ok(())
}
#[test]
fn preview_starts_follows_and_stops() {
    let mut rig = Rig::new("verb");
    rig.studio.selection = Some((0, 0));
    rig.foot(28.);
    assert!(rig.studio.suites.preview.is_some(), "{}", rig.studio.status);
    // Controls move the preview without starting it again.
    let p = &brotools_engine::plugins::spec("verb").unwrap().params[0];
    let value = if p.default == p.max { p.min } else { p.max };
    rig.own().job.insert.set(p, value);
    rig.frame(vec![]);
    let now = rig.studio.suites.preview.as_ref().unwrap();
    assert_eq!(now.job.insert.value(p), value);
    rig.foot(28.);
    assert!(rig.studio.suites.preview.is_none());
    // Backwards it is printed first, and never beside the session.
    let files = rig.files();
    rig.foot(234.);
    assert!(rig.own().job.reverse);
    rig.foot(28.);
    rig.wait();
    assert!(rig.studio.suites.preview.is_some(), "{}", rig.studio.status);
    assert_eq!(rig.files(), files);
    // An edit of the session ends it.
    rig.studio.selection = Some((0, 0));
    rig.studio.action(Action::Delete);
    rig.frame(vec![]);
    assert!(rig.studio.suites.preview.is_none());
}
#[test]
fn compare_goes_back_and_forth() {
    let mut rig = Rig::new("trim");
    let p = &brotools_engine::plugins::spec("trim").unwrap().params[0];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trim.bropreset");
    let settings = serde_json::json!({"version":1,"plugin":"trim","params":{(p.id):-6.0}});
    std::fs::write(&path, settings.to_string()).unwrap();
    rig.own().import_settings(&path).unwrap();
    assert_eq!(rig.own().job.insert.value(p), -6.);
    std::fs::write(&path, r#"{"version":1,"plugin":"comp","params":{}}"#).unwrap();
    assert!(rig.own().import_settings(&path).is_err());
    assert_eq!(rig.own().job.insert.value(p), -6.);
    rig.frame(vec![]);
    rig.click(pos2(385., 46.));
    assert_eq!(rig.own().job.insert.value(p), p.default);
    rig.click(pos2(385., 46.));
    assert_eq!(rig.own().job.insert.value(p), -6.);
}
#[test]
fn the_menu_fills_the_targeted_window() {
    let mut rig = Rig::new("trim");
    let find = |id| brotools_engine::plugins::spec(id).unwrap();
    rig.studio.open_audiosuite(find("verb"));
    assert_eq!(rig.studio.suites.open.len(), 1);
    assert_eq!(rig.own().job.insert.plugin, "verb");
    rig.click(pos2(440., 27.));
    assert!(!rig.own().target);
    rig.studio.open_audiosuite(find("eq7"));
    assert_eq!(rig.studio.suites.open.len(), 2);
    assert_eq!(rig.own().job.insert.plugin, "verb");
}
#[test]
fn every_plugin_has_a_category() {
    for s in CATALOG {
        assert!(CATEGORIES.iter().any(|c| c.1 == s.family), "{}", s.id);
    }
}
#[test]
fn a_space_that_is_held_down_counts_once() -> Result<()> {
    let mut w = Rig::new("trim");
    w.ctx.set_embed_viewports(false);
    window::space_once(&w.ctx);
    egui::Context::set_immediate_viewport_renderer(|ctx, window| {
        let id = window.ids.this;
        let mut input = egui::RawInput {
            viewport_id: id,
            events: vec![window::space_event()],
            ..Default::default()
        };
        input.viewports.insert(id, Default::default());
        let mut show = Some(window.viewport_ui_cb);
        let _ = ctx.run(input, |ctx| {
            if let Some(mut show) = show.take() {
                show(ctx);
            }
        });
    });
    for n in 0..3 {
        let mut act = None;
        let mut own = w.studio.suites.open.remove(0);
        let studio = &mut w.studio;
        let _ = w.ctx.run(Default::default(), |ctx| {
            studio.audiosuite_viewport(ctx, &mut own, true, &mut act);
        });
        w.studio.suites.open.insert(0, own);
        assert_eq!(matches!(act, Some(Action::Play)), n == 0);
    }
    Ok(())
}
