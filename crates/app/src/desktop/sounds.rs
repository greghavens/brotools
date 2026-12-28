//! The sound file that a convolution plays through, in its plug-in window.
use super::*;
use brotools_engine::plugins::Impulse;
use skin::*;

pub(super) const HIGH: f32 = 44.;
/// How often a file that is in use is looked at again.
const AGAIN: Duration = Duration::from_secs(2);

/// What a window knows about its file.
#[derive(Clone, Default)]
pub(super) struct Sound {
    checked: Option<Checked>,
    /// Why the last choice was not taken.
    pub refused: Option<String>,
}
#[cfg(test)]
impl Sound {
    pub fn look_again(&mut self) {
        self.checked = None;
    }
}
#[derive(Clone)]
struct Checked {
    media: PathBuf,
    project: PathBuf,
    at: Instant,
    trouble: Option<String>,
}
pub(super) enum Ask {
    Choose,
    Clear,
}
fn trouble<'a>(
    known: &'a mut Option<Checked>,
    sound: &Impulse,
    project: &Path,
    rate: u32,
) -> Option<&'a str> {
    let fresh = known
        .as_ref()
        .is_some_and(|k| k.media == sound.media && k.project == project && k.at.elapsed() < AGAIN);
    if !fresh {
        *known = Some(Checked {
            media: sound.media.clone(),
            project: project.into(),
            at: Instant::now(),
            trouble: sound.check(project, rate).err().map(|e| e.to_string()),
        });
    }
    known.as_ref()?.trouble.as_deref()
}
/// The row with the name of the file and its buttons, and what is wrong.
pub(super) fn row(
    ui: &mut egui::Ui,
    sound: Option<&Impulse>,
    known: &mut Sound,
    project: &Path,
    rate: u32,
) -> Option<Ask> {
    let wide = ui.available_width();
    let (all, _) = ui.allocate_exact_size(vec2(wide, HIGH), egui::Sense::hover());
    ui.painter().rect_filled(all, 0., BAR);
    let row = |left: f32, right: f32| {
        Rect::from_min_max(pos2(left, all.top() + 4.), pos2(right, all.top() + 21.))
    };
    let title = pos2(all.left() + 9., all.top() + 12.);
    text(ui, title, Align2::LEFT_CENTER, 10., LABEL, "Sound File");
    let clear = row(all.right() - 58., all.right() - 8.);
    let choose = row(clear.left() - 62., clear.left() - 4.);
    let name = row(all.left() + 63., choose.left() - 4.);
    ui.painter().rect_filled(name, 2., WELL);
    let shown = sound.map(|s| s.media.file_name().unwrap_or_default().to_string_lossy());
    let ink = if shown.is_some() { NUMBER } else { LABEL };
    let words = shown.as_deref().unwrap_or("no file");
    tracks::fitted(ui, name.shrink2(vec2(4., 1.)), 10., ink, words);
    if let Some(sound) = sound {
        let place = ui.interact(name, ui.id().with("sound file"), egui::Sense::hover());
        place.on_hover_text(sound.media.display().to_string());
    }
    let mut ask = None;
    let face = Key::new("Choose Sound File", "Choose a WAV file");
    if window::plate(ui, choose, face, "Choose…").clicked() {
        ask = Some(Ask::Choose);
    }
    let face = Key::new("Clear Sound File", "Play without a file").enabled(sound.is_some());
    if window::plate(ui, clear, face, "Clear").clicked() {
        ask = Some(Ask::Clear);
    }
    let wrong = sound.and_then(|s| trouble(&mut known.checked, s, project, rate));
    // What is wrong with the file in use comes first.
    let (ink, words) = match (wrong, &known.refused, sound) {
        (Some(why), ..) => {
            let why = faces::capital(why);
            (RED, format!("{why}. Choose another or clear it."))
        }
        (_, Some(why), _) => (RED, why.clone()),
        (.., None) => (LABEL, "Choose the sound of a space to hear it.".to_owned()),
        _ => (LABEL, String::new()),
    };
    let line = Rect::from_min_max(
        pos2(all.left() + 63., all.top() + 24.),
        pos2(all.right() - 8., all.bottom() - 2.),
    );
    tracks::fitted(ui, line, 10., ink, &words);
    if sound.is_some() {
        ui.ctx().request_repaint_after(AGAIN);
    }
    ask
}

impl Studio {
    /// A sound file for this project that can be used here. The one in use
    /// keeps its identity as long as it holds the same sound.
    pub(super) fn sound(&self, now: Option<&Impulse>, file: &Path) -> Result<Impulse> {
        let rate = self.doc.as_ref().ok_or("open a session")?.sample_rate;
        let sound = Impulse::new(&self.path, file)?;
        sound.check(&self.path, rate)?;
        if let Some(now) = now {
            let old = self.path.parent().unwrap_or(Path::new("")).join(&now.media);
            let there = old.canonicalize().is_ok_and(|old| {
                let file = file.canonicalize();
                file.is_ok_and(|file| file == old)
            });
            let same = match &now.sha256 {
                Some(sum) if there => *sum == brotools_engine::file_sha256(file)?,
                _ => there,
            };
            if same {
                return Ok(now.clone());
            }
        }
        Ok(sound)
    }
}
