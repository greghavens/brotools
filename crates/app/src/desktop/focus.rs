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
    AlternatePreset(usize),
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
    /// The last view of the tracks in use, or of all.
    Views(bool),
    /// Make the Edit selection that of the Timeline, or the other way round.
    Match(bool),
    /// Play the Edit selection, or that of the Timeline.
    Play(bool),
}
/// The command of a key, with Shift or without.
pub(super) fn press(key: Key, shift: bool) -> Option<Press> {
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
        (Key::O, false) => Press::Match(false),
        (Key::Num0, false) => Press::Match(true),
        (Key::OpenBracket, false) => Press::Play(true),
        (Key::CloseBracket, false) => Press::Play(false),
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
            if held.is_some_and(|m| start::exact(m, ask)) {
                self.board.focus_on(to);
                return true;
            }
        }
        if self.board.focus == Focus::Commands {
            self.command_keys(ctx, Modifiers::NONE);
        }
        self.command_keys(ctx, start::START);
        match self.board.focus {
            Focus::Clips => self.clip_keys(ctx),
            Focus::Groups => self.group_keys(ctx),
            _ => {}
        }
        false
    }
    /// The single keys, while this is held with them. With the Start key they need no
    /// focus.
    fn command_keys(&mut self, ctx: &egui::Context, held: Modifiers) {
        let struck = ctx.input_mut(|i| {
            let find = |e: &egui::Event| match e {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat,
                    modifiers,
                } => {
                    // A list keeps its plain number keys and other commands.
                    if matches!(self.board.focus, Focus::Clips | Focus::Groups)
                        && !matches!(press(*key, false), Some(Press::Preset(_)))
                    {
                        return None;
                    }
                    // That of the keypad nudges.
                    if *key == Key::Minus && *physical_key == Some(Key::Minus) {
                        let all = start::exact(*modifiers, held | Modifiers::ALT);
                        let hit = all || start::exact(*modifiers, held);
                        return hit.then_some((Press::Views(all), *repeat));
                    }
                    let shift = modifiers.shift;
                    let with = match shift {
                        true => held | Modifiers::SHIFT,
                        false => held,
                    };
                    // With Start it makes a playlist.
                    let taken = *key == Key::Backslash && !held.is_none();
                    let what = press(*key, shift).filter(|_| !taken)?;
                    if let Press::Preset(n) = what
                        && start::exact(*modifiers, with | Modifiers::COMMAND)
                    {
                        return Some((Press::AlternatePreset(n), *repeat));
                    }
                    let what = start::exact(*modifiers, with).then_some(what)?;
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
                self.strike(what, start::is_held(held));
            }
        }
    }
    /// With Start, Cut and Copy take all automation.
    fn strike(&mut self, what: Press, start: bool) {
        let action = match what {
            Press::Trim(cut) => Command::Trim(cut).into(),
            Press::Fade(ahead) => Command::Fade(ahead).into(),
            Press::Crossfade => Command::Crossfade.into(),
            Press::Snap(to) => Command::Snap(to(self.insertion())).into(),
            Press::Track(how) => Action::Select(how),
            Press::Undo(again) => Action::Undo(again),
            Press::Copy(cut) if start => return self.copy_whole(cut),
            Press::Copy(cut) => Action::Copy(cut),
            Press::Paste => Action::Paste,
            Press::Separate => self.separation(),
            Press::Zoom(factor) => return self.look(zooming::Look::Closer(factor)),
            Press::Preset(n) | Press::AlternatePreset(n) => {
                let alternate = matches!(what, Press::AlternatePreset(_));
                if self.preferences.usual.effects_keys == alternate {
                    return self.look(zooming::Look::Preset(n));
                }
                return self.apply_effects_slot(n);
            }
            Press::Views(all) => {
                let count = self.doc.as_ref().map_or(0, |d| d.tracks.len());
                let tracks = match all {
                    true => (0..count).collect(),
                    false => self
                        .doc
                        .as_ref()
                        .map(|doc| doc.edit_tracks(&self.chosen()))
                        .unwrap_or_default(),
                };
                let turn = |i| self.do_lanes(i, auto_lanes::Do::LastView);
                return tracks.into_iter().for_each(turn);
            }
            Press::Match(true) => return self.edit_to_time(linking::Ends::Both),
            Press::Match(false) => return self.time_to_edit(linking::Ends::Both),
            Press::Play(true) => return self.play_edit(),
            Press::Play(false) => return self.play_timeline(),
            Press::ZoomToggle => return self.look(zooming::Look::Toggle),
            Press::Follow => return self.follow_playback(!self.preferences.follows),
            Press::Show(ahead) => {
                // That of the Timeline, which a clip is as well while they are linked.
                let clip = || Some(self.area().ok()?.span().range());
                let clip = || clip().filter(|_| self.split.is_none());
                let range = self.timeline_range().or_else(clip);
                let range = range.unwrap_or(self.cursor..self.cursor);
                return self.magnify(if ahead { range.start } else { range.end }, 1.);
            }
            Press::Nudge { later, far } => {
                let code = self.doc.as_ref().map(|d| d.timecode).unwrap_or_default();
                let by = self.nudge_value();
                let by = if far { by.larger(code) } else { by };
                return self.nudge_selection(nudge::What::Clips, later, by);
            }
            Press::Edit(back) => {
                let step = tabbing::Step {
                    back,
                    extend: false,
                };
                if let Err(e) = self.edits().and_then(|at| self.go_to(&[step], at)) {
                    self.status = format!("Error · {e}");
                }
                return;
            }
            Press::Code => {
                self.status = "No timecode is coming in".into();
                return;
            }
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
                    let plain = modifiers.is_none() || start::exact(*modifiers, Modifiers::SHIFT);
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
        // Only what the list shows can be found in it, as if it was clicked.
        self.sync_list();
        if let Some(row) = self.clip_list.begins(&word) {
            self.click_listed(&row);
            self.board.sought = Some((row, true));
        }
    }
}

#[cfg(test)]
#[path = "focus_tests.rs"]
mod tests;
