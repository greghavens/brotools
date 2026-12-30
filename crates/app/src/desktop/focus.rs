//! Keyboard Focus: which part of the window takes the letters. With it on the
//! commands, single keys edit. Only one of the three has it at a time.
use super::*;
use brotools_engine::Snap;
use edits::{Command, Cut, Select};
use egui::{Key, Modifiers};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Focus {
    /// Letters keep the meaning they have in the menus.
    #[default]
    Off,
    Commands,
    Clips,
    Groups,
}

/// The place of a clip on the tracks, or the file of one that is on none.
type Listed = std::result::Result<(usize, usize), tracks::Row>;

/// What a single key does.
#[derive(Clone, Copy, Debug)]
pub(super) enum Press {
    Trim(Cut),
    /// Fade from the cursor to the start of the clip, or to its end.
    Fade(bool),
    Crossfade,
    /// Snap the start, the sync point or the end of the clips to the cursor.
    Snap(fn(u64) -> Snap),
    /// The same to incoming timecode.
    Code,
    Zoom(f32),
    Preset(usize),
    ZoomToggle,
    /// Whether the cursor stays where playback stops.
    Follow,
    /// Show the start of the selection, or its end.
    Show(bool),
    Track(Select),
    /// Go to the edit ahead of the cursor, or to the one behind it.
    Edit(bool),
    Undo(bool),
    Copy(bool),
    Paste,
    Separate,
    /// By the Nudge value, or by the next larger one.
    Nudge {
        later: bool,
        far: bool,
    },
    /// A key of this mode that has no command yet. It does nothing, rather
    /// than what it does without the focus.
    None,
}
/// The command of a key, with Shift or without.
fn press(key: Key, shift: bool) -> Option<Press> {
    Some(match (key, shift) {
        (Key::A, false) => Press::Trim(Cut::StartToInsertion),
        (Key::S, false) => Press::Trim(Cut::EndToInsertion),
        (Key::D, false) => Press::Fade(true),
        (Key::G, false) => Press::Fade(false),
        (Key::F, false) => Press::Crossfade,
        (Key::H, false) => Press::Snap(Snap::Start),
        (Key::J, false) => Press::Snap(Snap::Sync),
        (Key::K, false) => Press::Snap(Snap::End),
        (Key::Y | Key::U | Key::I, false) => Press::Code,
        (Key::R, false) => Press::Zoom(0.5),
        (Key::T, false) => Press::Zoom(2.),
        (Key::Num1, false) => Press::Preset(0),
        (Key::Num2, false) => Press::Preset(1),
        (Key::Num3, false) => Press::Preset(2),
        (Key::Num4, false) => Press::Preset(3),
        (Key::Num5, false) => Press::Preset(4),
        (Key::Q, false) => Press::Show(true),
        (Key::W, false) => Press::Show(false),
        (Key::P, false) => Press::Track(Select::Up),
        (Key::P, true) => Press::Track(Select::ExtendUp),
        (Key::Semicolon, false) => Press::Track(Select::Down),
        (Key::Semicolon, true) => Press::Track(Select::ExtendDown),
        (Key::L, false) => Press::Edit(true),
        (Key::Quote, false) => Press::Edit(false),
        (Key::Z, again) => Press::Undo(again),
        (Key::X, false) => Press::Copy(true),
        (Key::C, false) => Press::Copy(false),
        (Key::V, false) => Press::Paste,
        (Key::B, false) => Press::Separate,
        (Key::Comma | Key::Backslash, false) => Press::Nudge {
            later: false,
            far: false,
        },
        (Key::Period, false) => Press::Nudge {
            later: true,
            far: false,
        },
        (Key::M, false) => Press::Nudge {
            later: false,
            far: true,
        },
        (Key::Slash, false) => Press::Nudge {
            later: true,
            far: true,
        },
        (Key::E, false) => Press::ZoomToggle,
        (Key::N, false) => Press::Follow,
        (Key::O, false) => Press::None,
        _ => return None,
    })
}

/// Whether a key writes something, unlike the arrows.
fn types(key: Key) -> bool {
    use Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    !matches!(key, ArrowDown | ArrowLeft | ArrowRight | ArrowUp)
}

impl Studio {
    /// Takes the keys of the part that has the focus out of the input, which
    /// leaves the others to the rest. Returns whether the focus has moved.
    pub(super) fn focus_keys(&mut self, ctx: &egui::Context) -> bool {
        let ask = Modifiers::COMMAND | Modifiers::ALT;
        for (key, to) in [
            (Key::Num1, Focus::Commands),
            (Key::Num2, Focus::Clips),
            (Key::Num3, Focus::Groups),
        ] {
            let held = ctx.input(|i| window::struck(i, key));
            if held.is_some_and(|m| m.matches_exact(ask)) {
                self.board.focus_on(to);
                return true;
            }
        }
        match self.board.focus {
            Focus::Off => self.command_keys(ctx, edit_menus::START),
            Focus::Commands => {
                self.command_keys(ctx, Some(Modifiers::NONE));
                self.command_keys(ctx, edit_menus::START);
            }
            Focus::Clips => self.clip_keys(ctx),
            Focus::Groups => self.group_keys(ctx),
        }
        false
    }
    /// The single keys, while this is held with them. A Mac also has them on
    /// Control without the focus.
    fn command_keys(&mut self, ctx: &egui::Context, held: Option<Modifiers>) {
        let Some(held) = held else { return };
        let struck = ctx.input_mut(|i| {
            let find = |e: &egui::Event| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } => {
                    let shift = modifiers.shift;
                    let with = match shift {
                        true => held | Modifiers::SHIFT,
                        false => held,
                    };
                    let what = press(*key, shift).filter(|_| modifiers.matches_exact(with))?;
                    Some((what, *repeat))
                }
                _ => None,
            };
            let all = i.events.iter().filter_map(find).collect::<Vec<_>>();
            i.events.retain(|e| find(e).is_none());
            all
        });
        for (what, repeat) in struck {
            // Held down, only a key that goes somewhere keeps going.
            let moves = matches!(
                what,
                Press::Zoom(_) | Press::Track(_) | Press::Edit(_) | Press::Nudge { .. }
            );
            if self.doc.is_some() && (moves || !repeat) {
                self.strike(what);
            }
        }
    }
    fn strike(&mut self, what: Press) {
        let action = match what {
            Press::Trim(cut) => Command::Trim(cut).into(),
            Press::Fade(ahead) => Command::Fade(ahead).into(),
            Press::Crossfade => Command::Crossfade.into(),
            Press::Snap(to) => Command::Snap(to(self.cursor)).into(),
            Press::Track(how) => Action::Select(how),
            Press::Undo(again) => Action::Undo(again),
            Press::Copy(cut) => Action::Copy(cut),
            Press::Paste => Action::Paste,
            Press::Separate => self.separation(),
            Press::Zoom(factor) => return self.look(zooming::Look::Closer(factor)),
            Press::Preset(n) => return self.look(zooming::Look::Preset(n)),
            Press::ZoomToggle => return self.look(zooming::Look::Toggle),
            Press::Follow => return self.follow_playback(!self.preferences.follows),
            Press::Show(start) => {
                let range = self.span.as_ref().map(tools::Span::range);
                let range = range.or_else(|| Some(self.area().ok()?.span().range()));
                let range = range.unwrap_or(self.cursor..self.cursor);
                return self.magnify(if start { range.start } else { range.end }, 1.);
            }
            Press::Nudge { later, far } => {
                let code = self.doc.as_ref().map(|d| d.timecode).unwrap_or_default();
                let by = self.nudge_value();
                let by = if far { by.larger(code) } else { by };
                return self.nudge_selection(nudge::What::Clips, later, by);
            }
            Press::Edit(back) => {
                if let Err(e) = self.next_edit(back) {
                    self.status = format!("Error · {e}");
                }
                return;
            }
            Press::Code => {
                self.status = "No timecode is coming in".into();
                return;
            }
            Press::None => return,
        };
        self.action(action);
    }
    /// Typing the first letters of a name selects that clip.
    fn clip_keys(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.board.forget_typed(now);
        let (word, last) = &mut self.board.typed;
        let before = word.len();
        ctx.input_mut(|i| {
            i.events.retain(|e| match e {
                // Space plays, unless it is part of a name.
                egui::Event::Text(text) if text == " " && word.is_empty() => true,
                egui::Event::Text(text) => {
                    word.push_str(&text.to_lowercase());
                    false
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let plain = modifiers.is_none() || modifiers.matches_exact(Modifiers::SHIFT);
                    let part = match key {
                        Key::Space => !word.is_empty(),
                        key => key.symbol_or_name().chars().count() == 1 && types(*key),
                    };
                    !(plain && part)
                }
                _ => true,
            });
        });
        if word.len() == before {
            return;
        }
        *last = now;
        let word = word.clone();
        let Some(doc) = &self.doc else { return };
        let mut found: Option<(String, Listed)> = None;
        for (t, track) in doc.tracks.iter().enumerate() {
            for (c, clip) in track.clips.iter().enumerate() {
                let name = tracks::title(clip).to_lowercase();
                let first = found.as_ref().is_none_or(|f| name < f.0);
                if name.starts_with(&word) && first && board::seen(doc, t) {
                    found = Some((name, Ok((t, c))));
                }
            }
        }
        for clip in &doc.loose {
            let name = tracks::title(clip).to_lowercase();
            if name.starts_with(&word) && found.as_ref().is_none_or(|f| name < f.0) {
                found = Some((name, Err(tracks::row_of(clip))));
            }
        }
        if let Some((_, Err(row))) = found {
            self.picked();
            self.selection = None;
            self.board.sought = Some((row, true));
            self.status = tracks::LOOSE.into();
        } else if let Some((_, Ok((t, c)))) = found {
            let start = doc.tracks[t].clips[c].start;
            self.picked();
            self.pick_clip(t, c);
            self.reveal = Some(t);
            self.action(Action::Seek(start));
        }
    }
    /// Move the insertion point to the nearest start, end or sync point of a
    /// clip on its tracks.
    fn next_edit(&mut self, back: bool) -> Result<()> {
        let rows = self.under_cursor()?;
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let own = match &self.span {
            Some(span) => span.tracks(),
            None => {
                let one = self.selection.map(|s| s.0).or(self.paste_target);
                let one = one.ok_or("click in an audio track first")?;
                one..=one
            }
        };
        let range = self.span.as_ref().map(tools::Span::range);
        let from = match range.filter(|r| !r.is_empty()) {
            Some(range) if !back => range.end,
            Some(range) => range.start,
            None => self.cursor,
        };
        let clips = rows.iter().flat_map(|&t| &doc.tracks[t].clips);
        let marks = clips.flat_map(|c| [Some(c.start), Some(c.start + c.frames), c.sync_point()]);
        let marks = marks.flatten();
        let to = match back {
            true => marks.filter(|&m| m < from).max().unwrap_or(0),
            false => marks.filter(|&m| m > from).min().unwrap_or(from),
        };
        self.mark(tools::Span::over(own, &(to..to)))?;
        self.picked();
        Ok(())
    }
}

#[cfg(test)]
#[path = "focus_tests.rs"]
mod tests;
