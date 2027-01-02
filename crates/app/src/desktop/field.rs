//! Optional external BWF search. Confirm a channel before editing a guide.
use super::*;
use brotools_engine::{Clip, FieldMatches, Watch};
use std::{sync::Arc, thread, time::Duration};

enum Reply {
    Found(Box<FieldMatches>),
    Checked(Box<Clip>),
}
type Job = thread::JoinHandle<std::result::Result<Reply, String>>;

pub(super) struct Search {
    target: (usize, usize),
    original: Clip,
    path: PathBuf,
    revision: u64,
    folder: PathBuf,
    stop: Arc<Watch>,
    job: Option<Job>,
    matches: Option<Box<FieldMatches>>,
    prefix: usize,
    any: bool,
    fields: [bool; 6],
    selected: Option<usize>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Studio {
    pub(super) fn one_guide(&self) -> Result<(usize, usize)> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let target = self.selection.ok_or("select one whole audio clip")?;
        if self.ranged() || self.work()?.clips != [target].into() {
            return Err("select one whole, ungrouped audio clip".into());
        }
        Ok(target)
    }

    pub(super) fn exchange_clip(
        &mut self,
        at: (usize, usize),
        original: &Clip,
        clip: Clip,
        message: &str,
    ) -> Result<()> {
        self.catch_up();
        self.commit_pending_mix();
        if self.one_guide()? != at {
            return Err("the selected clip changed".into());
        }
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let old = next
            .tracks
            .get_mut(at.0)
            .and_then(|t| t.clips.get_mut(at.1))
            .ok_or("missing guide")?;
        if old != original {
            return Err("the clip changed. Search again".into());
        }
        edits::may_change(old, &clip, false)?;
        *old = clip;
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        self.pick_clip(at.0, at.1);
        self.status = message.into();
        Ok(())
    }

    pub(super) fn ask_field(&mut self) {
        if let Err(e) = self.start_field() {
            self.status = format!("Error · {e}");
        }
    }
    fn start_field(&mut self) -> Result<()> {
        self.catch_up();
        self.commit_pending_mix();
        let target = self.one_guide()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let original = doc.tracks[target.0].clips[target.1].clone();
        let Some(folder) = FileDialog::new()
            .set_title("Search for matching field recorder channels")
            .pick_folder()
        else {
            return Ok(());
        };
        let stop = Arc::new(Watch::default());
        let (guide, path, rate, area, watch) = (
            original.clone(),
            self.path.clone(),
            doc.sample_rate,
            folder.clone(),
            stop.clone(),
        );
        let job = thread::Builder::new()
            .name("field-recorder".into())
            .spawn(move || {
                guide
                    .field_matches(&path, rate, &area, &watch)
                    .map(|m| Reply::Found(Box::new(m)))
                    .map_err(|e| e.to_string())
            })?;
        self.field_search = Some(Box::new(Search {
            target,
            original,
            path: self.path.clone(),
            revision: self.edits,
            folder,
            stop,
            job: Some(job),
            matches: None,
            prefix: 0,
            any: false,
            fields: [false; 6],
            selected: None,
        }));
        Ok(())
    }

    pub(super) fn field_window(&mut self, ctx: &egui::Context) {
        let Some(mut search) = self.field_search.take() else {
            return;
        };
        match search.poll(self, ctx) {
            Ok(true) => self.field_search = Some(search),
            Ok(false) => {}
            Err(e) => self.status = format!("Error · {e}"),
        }
    }
}

impl Search {
    fn poll(&mut self, studio: &mut Studio, ctx: &egui::Context) -> Result<bool> {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Ok(false);
        }
        if self.path != studio.path
            || self.revision != studio.edits
            || studio.one_guide()? != self.target
        {
            return Err("the guide changed. Search again".into());
        }
        if let Some(job) = self.job.take_if(|j| j.is_finished()) {
            match job.join().map_err(|_| "field recorder search stopped")?? {
                Reply::Found(matches) => self.matches = Some(matches),
                Reply::Checked(clip) => {
                    studio.exchange_clip(
                        self.target,
                        &self.original,
                        *clip,
                        "Replaced field recorder channel",
                    )?;
                    return Ok(false);
                }
            }
        }
        let (mut cancel, mut choose) = (false, false);
        egui::Modal::new("field-recorder".into()).show(ctx,|ui|{
            ui.set_width(440.);
            ui.heading("Matching Field Recorder Channels");
            ui.label(format!("Guide · {}",self.original.media.display()));
            ui.label(self.folder.display().to_string());
            ui.separator();
            if let Some(found)=self.matches.as_ref(){
                ui.label("Mono broadcast WAVs covering the guide at its original time. Verify the take before replacing the whole clip.");
                ui.horizontal(|ui|{
                    ui.label("Match first characters of filename");
                    if ui.add(egui::DragValue::new(&mut self.prefix).range(0..=255)).changed(){
                        self.selected=None;
                    }
                });
                ui.horizontal_wrapped(|ui|{
                    ui.label("Timecode plus");
                    if ui.selectable_value(&mut self.any,false,"All").changed(){self.selected=None;}
                    if ui.selectable_value(&mut self.any,true,"Any").changed(){self.selected=None;}
                    for (i,label) in FieldMatches::FIELDS.iter().enumerate(){
                        if let Some(value)=found.guide_tags()[i].as_ref().filter(|v|!v.is_empty())
                            && ui.checkbox(&mut self.fields[i],format!("{label} · {value}")).changed(){
                            self.selected=None;
                        }
                    }
                });
                let rows=found.filtered(self.prefix,self.fields,self.any).collect::<Vec<_>>();
                ui.label(format!("{} matching · {} unreadable",rows.len(),found.unreadable));
                let height=ui.spacing().interact_size.y;
                egui::ScrollArea::vertical().max_height(260.).show_rows(ui,height,rows.len(),|ui,range|{
                    for &(index,file,offset) in &rows[range] {
                        let name=file.file_name().unwrap_or_default().to_string_lossy();
                        let side=match found.side(index){Some(0)=>" · Left",Some(1)=>" · Right",_=>""};
                        ui.selectable_value(&mut self.selected,Some(index),format!("{name}{side} · offset {offset} samples"));
                    }
                });
            }else{
                ui.spinner();
                ui.label(if self.selected.is_some(){"Verifying recordings…"}else{"Searching recordings…"});
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            ui.separator();
            ui.horizontal(|ui|{
                cancel=ui.button("Cancel").clicked();
                choose=ui.add_enabled(self.selected.is_some() && self.matches.is_some(),egui::Button::new("Replace Channel")).clicked();
            });
        });
        if cancel {
            return Ok(false);
        }
        if choose && let (Some(found), Some(index)) = (self.matches.take(), self.selected) {
            let mut doc = studio.doc.clone().ok_or("open a session")?;
            let (path, at, watch) = (self.path.clone(), self.target, self.stop.clone());
            self.job = Some(
                thread::Builder::new()
                    .name("check-field-channel".into())
                    .spawn(move || {
                        found
                            .replace(&mut doc, &path, at, index, &watch)
                            .map_err(|e| e.to_string())?;
                        Ok(Reply::Checked(Box::new(
                            doc.tracks[at.0].clips[at.1].clone(),
                        )))
                    })?,
            );
            ctx.request_repaint();
        }
        Ok(true)
    }
}

#[test]
fn channel_exchange_rechecks_selection_and_undoes_once() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    let studio = &mut w.studio;
    let doc = studio.doc.as_ref().unwrap();
    let before = doc.tracks[0].clips[0].clone();
    let other = doc.tracks[1].clips[0].clone();
    let steps = studio.history.done();
    studio.pick_clip(1, 0);
    assert!(
        studio
            .exchange_clip((0, 0), &before, other.clone(), "Channel")
            .is_err()
    );
    studio.pick_clip(0, 0);
    studio.exchange_clip((0, 0), &before, other.clone(), "Channel")?;
    assert_eq!(
        studio.doc.as_ref().unwrap().tracks[0].clips[0].media,
        other.media
    );
    assert_eq!(studio.history.done(), steps + 1);
    assert!(
        studio
            .exchange_clip((0, 0), &before, other, "Channel")
            .is_err()
    );
    studio.run(Action::Undo(false))?;
    assert_eq!(studio.doc.as_ref().unwrap().tracks[0].clips[0], before);
    Ok(())
}
