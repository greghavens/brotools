use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
enum Route {
    Master,
    Output,
    Bus,
    OutputSpeaker,
    BusSpeaker,
}
fn route((from, name): &Source) -> (Route, String) {
    (
        match from {
            MixSource::Master => Route::Master,
            MixSource::Output(_) => Route::Output,
            MixSource::Bus(_) => Route::Bus,
            MixSource::BusSpeaker(..) => Route::BusSpeaker,
            MixSource::OutputSpeaker(..) => Route::OutputSpeaker,
        },
        name.clone(),
    )
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::desktop) struct Preset {
    sources: Vec<(Route, String)>,
    format: String,
    depth: Depth,
    flac: bool,
    stems: bool,
    rate: Option<(u32, Quality)>,
    import: bool,
    offline: bool,
    place: Place,
    inside: String,
    folder: PathBuf,
}

impl Freezer {
    fn preset(&self) -> Preset {
        let mix = &self.mix;
        let format = match mix.format {
            Format::Interleaved => "interleaved",
            Format::MultipleMono => "split",
            Format::Mono => "mono",
        };
        Preset {
            sources: self.sources.iter().map(route).collect(),
            format: format.into(),
            depth: mix.depth,
            flac: mix.flac,
            stems: mix.stems,
            rate: mix.rate,
            import: self.import,
            offline: self.offline,
            place: self.place,
            inside: self.inside.clone(),
            folder: if self.place == Place::Folder {
                self.folder.clone()
            } else {
                PathBuf::new()
            },
        }
    }
    fn recall(&mut self, p: &Preset) -> Result<bool> {
        let format = match p.format.as_str() {
            "interleaved" => Format::Interleaved,
            "split" => Format::MultipleMono,
            "mono" => Format::Mono,
            _ => return Err("Unknown bounce format".into()),
        };
        if p.flac && p.depth == Depth::Float
            || p.rate.is_some_and(|(hz, _)| !audio_io::RATES.contains(&hz))
            || !(1..=MOST_SOURCES).contains(&p.sources.len())
        {
            return Err("Invalid bounce preset".into());
        }
        let mut sources = vec![];
        for saved in &p.sources {
            let mut matches = self.offered.iter().filter(|s| route(s) == *saved);
            let Some(source) = matches.next() else { break };
            if matches.next().is_some() || sources.contains(source) {
                break;
            }
            sources.push(source.clone());
        }
        let all = sources.len() == p.sources.len();
        if all {
            self.sources = sources;
        }
        let available = match p.place {
            Place::Folder => p.folder.is_absolute() && p.folder.is_dir(),
            Place::Session => std::path::Path::new(p.inside.trim())
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            Place::Prompt => true,
        };
        if available {
            self.place = p.place;
            match p.place {
                Place::Folder => self.folder.clone_from(&p.folder),
                Place::Session => self.inside.clone_from(&p.inside),
                Place::Prompt => {}
            }
        }
        let m = &mut self.mix;
        m.format = format;
        m.depth = p.depth;
        m.flac = p.flac;
        m.stems = p.stems;
        m.rate = p.rate;
        self.import = p.import && !p.flac && p.rate.is_none();
        self.offline = p.offline;
        Ok(all && available)
    }
}
impl Studio {
    pub(super) fn mix_presets(&mut self, ui: &mut egui::Ui) {
        if let Some(p) =
            preferences::preset_files(ui, "Bounce Mix", || self.freezer.preset(), &mut self.status)
        {
            match self.freezer.recall(&p) {
                Ok(true) => {}
                Ok(false) => self
                    .status
                    .push_str(" · unavailable sources or location kept unchanged"),
                Err(e) => self.status = format!("Error · {e}"),
            }
        }
        let occupied = self.preferences.bounce.each_ref().map(Option::is_some);
        let Some((i, store)) = preferences::preset_buttons(ui, occupied) else {
            return;
        };
        let n = (i + 1).to_string();
        if store {
            let p = self.freezer.preset();
            match serde_json::to_value(&p) {
                Ok(value) => {
                    self.keep_preference("bounce", &n, value);
                    self.preferences.bounce[i] = Some(p);
                }
                Err(e) => self.status = format!("Cannot save bounce preset · {e}"),
            }
        } else if let Some(p) = &self.preferences.bounce[i] {
            self.status = match self.freezer.recall(p) {
                Ok(true) => format!("Bounce preset {n}"),
                Ok(false) => {
                    format!("Bounce preset {n} · unavailable sources or location kept unchanged")
                }
                Err(e) => format!("Error · {e}"),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounce_settings_follow_names_and_leave_missing_choices_alone() -> Result<()> {
        let mut f = Freezer::default();
        f.sources.push((MixSource::Bus(1), "Main".into()));
        f.mix.name = "old".into();
        f.mix.stems = true;
        f.place = Place::Folder;
        let dir = tempfile::tempdir()?;
        f.folder = dir.path().into();
        let path = dir.path().join("Main.json");
        preferences::save_preset(&path, &f.preset())?;
        let fade = (brotools_engine::FadeShape::Fast, true);
        assert!(preferences::save_preset(&path, &fade).is_err());
        let mut p: Preset = preferences::load_preset(&path)?;
        let wrong = dir.path().join("Fade.wav");
        assert!(preferences::save_preset(&wrong, &fade).is_err());
        assert!(!wrong.exists());
        let other = dir.path().join("Fade.JSON");
        preferences::save_preset(&other, &fade)?;
        assert!(preferences::load_preset::<Preset>(&other).is_err());
        assert_eq!(
            preferences::load_preset::<(brotools_engine::FadeShape, bool)>(&other)?,
            fade
        );
        std::fs::write(&other, vec![b' '; 300_000])?;
        assert!(preferences::load_preset::<Preset>(&other).is_err());
        f.offered = vec![
            (MixSource::Output(2), "Main".into()),
            (MixSource::Bus(4), "Main".into()),
        ];
        f.mix.name = "new".into();
        f.mix.stems = false;
        assert!(f.recall(&p)?);
        assert_eq!(f.sources, [f.offered[1].clone()]);
        assert_eq!(f.mix.name, "new");
        assert!(f.mix.stems);
        p.sources.push((Route::Bus, "Missing".into()));
        f.sources = vec![f.offered[0].clone()];
        assert!(!f.recall(&p)?);
        assert_eq!(f.sources, [f.offered[0].clone()]);
        drop(dir);
        f.place = Place::Prompt;
        let mut paths = Freezer::default();
        let name = "Bed · 7.1 · LFE".to_owned();
        paths
            .sources
            .push((MixSource::BusSpeaker(2, "LFE"), name.clone()));
        let preset = paths.preset();
        paths.offered = vec![
            (MixSource::OutputSpeaker(1, "LFE"), name.clone()),
            (MixSource::Bus(1), name.clone()),
        ];
        assert!(!paths.recall(&preset)?);
        paths.offered.push((MixSource::BusSpeaker(5, "LFE"), name));
        assert!(paths.recall(&preset)?);
        assert_eq!(paths.sources, [paths.offered[2].clone()]);
        paths.offered[2].1 = "Bed · 5.1 · LFE".into();
        assert!(!paths.recall(&preset)?);
        f.offered.pop();
        f.sources = f.offered.clone();
        assert!(!f.recall(&p)?);
        assert!(f.place == Place::Prompt);
        assert_eq!(f.sources, f.offered);
        Ok(())
    }
}
