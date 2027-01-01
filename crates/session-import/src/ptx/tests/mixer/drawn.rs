//! Drawn moves that go back into the lanes of the session.
use super::super::super::{
    Position, mixer,
    tree::{Document as Tree, Node},
};
use super::*;
use brotools_engine::{GainPoint, MutePoint, PanPoint, Part};

pub(super) struct Desk {
    pub raw: Vec<u8>,
    dir: tempfile::TempDir,
    pub now: Session,
}
impl Desk {
    fn new(strips: &[Strip]) -> Self {
        Self::of(converted(tables(strips), check::matches))
    }
    pub fn of((raw, dir): (Vec<u8>, tempfile::TempDir)) -> Self {
        let project = dir.path().join("Song.brotools");
        let (now, _) = super::super::super::open(&raw, dir.path(), true, &project).unwrap();
        Self { raw, dir, now }
    }
    /// Opens another file instead.
    fn put(&mut self, tree: &mut Tree) {
        self.raw = tree.write().unwrap();
        let project = self.dir.path().join("Song.brotools");
        let opened = super::super::super::open(&self.raw, self.dir.path(), true, &project);
        self.now = opened.unwrap().0;
    }
    pub fn track(&mut self, name: &str) -> &mut Track {
        let mut tracks = self.now.tracks.iter_mut();
        tracks.find(|t| t.name == name).unwrap()
    }
    pub fn save(&self) -> (Vec<u8>, Vec<String>) {
        let project = self.dir.path().join("Song.brotools");
        saved(&self.raw, self.dir.path(), &project, &self.now)
    }
    /// Saves everything, has the separate reading confirm it, and opens it.
    pub fn kept(&self) -> (Vec<u8>, Session) {
        let (saved, lost) = self.save();
        assert_eq!(lost, Vec::<String>::new());
        let song = self.dir.path().join("Again.ptx");
        fs::write(&song, &saved).unwrap();
        let out = tempfile::tempdir().unwrap();
        let folder = out.path().join("New");
        convert(&song, self.dir.path(), &folder).unwrap();
        check::matches(&saved, &folder, self.dir.path());
        let again = Session::load(&folder.join("Session.brotools")).unwrap();
        (saved, again)
    }
}
pub(super) fn feed(raw: &[u8], name: &str) -> mixer::Feed {
    let mixer = Document::decode(raw).unwrap().mixer.unwrap().unwrap();
    let mut strips = mixer.strips.into_iter();
    strips.find(|s| s.name == name).unwrap().main.unwrap()
}
fn up(frame: u64, gain: f32, step: bool) -> GainPoint {
    GainPoint { frame, gain, step }
}
fn over(frame: u64, left: f32, right: Option<f32>, step: bool) -> PanPoint {
    PanPoint {
        frame,
        left,
        right,
        step,
    }
}
/// What a listener hears of a fader at one sample.
fn heard(track: &Track, at: u64) -> f32 {
    let points = &track.gain_points;
    let after = points.partition_point(|p| p.frame <= at);
    let gain = match (after.checked_sub(1).map(|n| points[n]), points.get(after)) {
        (Some(a), Some(b)) if !a.step => {
            a.gain + (b.gain - a.gain) * ((at - a.frame) as f32 / (b.frame - a.frame) as f32)
        }
        (Some(a), _) => a.gain,
        (None, b) => b.map_or(1., |b| b.gain),
    };
    gain * track.gain
}

#[test]
fn moves_drawn_on_resting_controls_are_saved() {
    let mut desk = Desk::new(&sources(
        vec![Feed {
            pans: &[50],
            ..PLAIN_FEED
        }],
        vec![PLAIN_FEED],
    ));
    // A long ramp, a jump, a fade to silence and a rise from it.
    let mono = desk.track("Mono");
    mono.gain_points = vec![
        up(0, 1., false),
        up(48_000, 0.1, true),
        up(60_000, 0.5, false),
        up(70_000, 0., false),
        up(80_000, 1., false),
    ]
    .into();
    mono.pan_points = vec![over(10, -1., None, false), over(9_000, 0.5, None, true)].into();
    let wide = desk.track("Wide");
    wide.pan_points = vec![
        over(0, -1., Some(1.), true),
        over(500, 0.25, Some(0.), false),
        over(700, 0., Some(-1.), false),
    ]
    .into();
    let (raw, again) = desk.kept();
    let (a, b) = (find(&desk.now, "Mono"), find(&again, "Mono"));
    for at in (0..90_000)
        .step_by(37)
        .chain([47_999, 48_000, 59_999, 60_000])
    {
        let (x, y) = (heard(a, at), heard(b, at));
        assert!((x - y).abs() <= 0.012 * x.max(y) + 1.5e-4, "{at}: {x} {y}");
    }
    assert!(feed(&raw, "Wide").rights.moves());
    // The other strips did not change.
    let keys = |raw: &[u8]| feed(raw, "Keys").volumes.points;
    assert_eq!(keys(&raw), keys(&desk.raw));
}

/// As the commands in an automation lane do it.
#[test]
fn stretches_that_were_cut_pasted_and_deleted_are_saved() {
    use brotools_engine::{Control, CurveOf, PanSide};
    let volumes: &[(u64, i32)] = &[(0, 0), (20_000, -200), (40_000, -20), (70_000, -100)];
    let mut desk = Desk::new(&sources(
        vec![Feed {
            volumes,
            pans: &[0],
            drift: &[(0, -100), (40_000, 50), (60_000, 7)],
            ..PLAIN_FEED
        }],
        vec![PLAIN_FEED],
    ));
    desk.track("Mono").mute_points = [off(0, false), off(5_000, true), off(9_000, false)].into();
    let place = |doc: &Session, name: &str| doc.tracks.iter().position(|t| t.name == name);
    let mono = place(&desk.now, "Mono").unwrap();
    let wide = place(&desk.now, "Wide").unwrap();
    let one = [mono].into();
    let (volume, left) = (Control::Volume.into(), Control::Left.into());
    let doc = &mut desk.now;
    let range = 10_000..30_000;
    let level = doc.copy_curve(mono, volume, &range).unwrap().unwrap();
    let mute = doc.copy_curve(mono, CurveOf::Mute, &(3_000..7_000));
    let mute = mute.unwrap().unwrap();
    doc.clear_curve(&one, volume, &range, true).unwrap();
    doc.clear_curve(&one, left, &(30_000..50_000), false)
        .unwrap();
    let rows = [(mono, volume, &level), (wide, volume, &level)];
    doc.paste_curves(&rows, &(80_000..120_000)).unwrap();
    doc.paste_curves(&[(mono, CurveOf::Mute, &mute)], &(20_000..24_000))
        .unwrap();
    let (_, again) = desk.kept();
    for name in ["Mono", "Wide"] {
        let (a, b) = (find(&desk.now, name), find(&again, name));
        let edges = [9_999, 10_000, 29_999, 30_000, 79_999, 80_000, 99_999];
        let edges = edges.into_iter().chain([100_000, 119_999, 120_000]);
        for at in (0..130_000).step_by(37).chain(edges) {
            let (x, y) = (heard(a, at), heard(b, at));
            assert!((x - y).abs() <= 0.012 * x.max(y) + 1.5e-4, "{at}: {x} {y}");
            assert_eq!(a.mute_at(at), b.mute_at(at), "{name} {at}");
            let side = |t: &Track| t.place_at(at).and_then(|p| PanSide::Left.of(p));
            let (x, y) = (side(a).unwrap_or(0.), side(b).unwrap_or(0.));
            assert!((x - y).abs() <= 0.011, "{name} {at}: {x} {y}");
        }
    }
}

#[test]
fn only_the_part_that_changed_is_drawn_again() {
    let volumes: &[(u64, i32)] = &[
        (0, 0),
        (10_000, -333),
        (10_000, -20),
        (30_000, -20),
        (30_000, 60),
        (50_000, -1440),
        (70_000, -37),
        (70_000, 5),
        (90_000, 0),
    ];
    let mut desk = Desk::new(&sources(
        vec![Feed {
            volumes,
            pans: &[0],
            drift: &[(0, -100), (40_000, 50), (40_000, 0), (60_000, 7)],
            ..PLAIN_FEED
        }],
        vec![PLAIN_FEED],
    ));
    let track = desk.track("Mono");
    let mut points = track.gain_points.to_vec();
    let flat = points.iter().position(|p| p.frame == 10_000).unwrap();
    points.insert(flat + 1, up(20_000, 0.25, false));
    track.gain_points = points.into();
    let (raw, _) = desk.kept();
    let (old, new) = (feed(&desk.raw, "Mono"), feed(&raw, "Mono"));
    let at = |n: u64| Position::Samples(n);
    let split = |points: &[(Position, i32)]| {
        let head = points.iter().take(3).copied().collect::<Vec<_>>();
        let tail = points.iter().rev().take(5).copied().collect::<Vec<_>>();
        (head, tail)
    };
    assert_eq!(split(&old.volumes.points), split(&new.volumes.points));
    assert!(new.volumes.points.contains(&(at(20_000), -120)));
    assert_eq!(old.lefts.points, new.lefts.points);

    // Moving the last pan point leaves the jump ahead of it alone.
    let track = desk.track("Mono");
    let mut points = track.pan_points.to_vec();
    points.last_mut().unwrap().left = -0.5;
    track.pan_points = points.into();
    let (raw, _) = desk.kept();
    let new = feed(&raw, "Mono").lefts.points;
    assert_eq!(new[..3], old.lefts.points[..3]);
    assert_eq!(new[3..], [(at(60_000), -50)]);
}

#[test]
fn a_fader_shifts_the_moves_below_it_and_clearing_them_rests_it() {
    let volumes: &[(u64, i32)] = &[(0, -100), (10_000, 0), (20_000, -1440)];
    let moving = Feed {
        volumes,
        pans: &[0],
        drift: &[(0, -100), (40_000, 50)],
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![moving], vec![PLAIN_FEED]));
    desk.track("Mono").gain = 10f32.powf(-0.3);
    let (raw, _) = desk.kept();
    let values = |raw: &[u8]| {
        let points = feed(raw, "Mono").volumes.points;
        points.into_iter().map(|p| p.1).collect::<Vec<_>>()
    };
    // Silence is reached a little sooner on the same slope.
    assert_eq!(values(&raw), [-160, -60, -1440, -1440]);
    desk.track("Mono").gain = 10f32.powf(0.3);
    let (raw, _) = desk.kept();
    assert_eq!(values(&raw), [-40, 60, -1380, -1440]);

    let track = desk.track("Mono");
    track.gain_points = vec![].into();
    track.pan_points = vec![].into();
    track.gain = 0.5;
    track.pan.as_mut().unwrap().left = 0.25;
    let (raw, again) = desk.kept();
    assert_eq!(values(&raw), [-60]);
    let mono = find(&again, "Mono");
    assert!(mono.gain_points.is_empty() && mono.pan_points.is_empty());
    near(mono.pan.unwrap().left, 0.25);
}

#[test]
fn moves_the_lanes_cannot_hold_are_named() {
    let mut desk = Desk::new(&sources(
        vec![Feed {
            mutes: &[(0, 0), (5_000, 1), (6_000, 0)],
            ..PLAIN_FEED
        }],
        vec![PLAIN_FEED],
    ));
    // Louder than the fader goes.
    desk.track("Wide").gain_points = vec![up(0, 1., false), up(100, 4.5, false)].into();
    let (saved, lost) = desk.save();
    assert_eq!(
        (saved, lost),
        (desk.raw.clone(), vec!["Wide: volume automation".into()])
    );
    desk.track("Wide").gain_points = vec![].into();
}

fn off(frame: u64, mute: bool) -> MutePoint {
    MutePoint { frame, mute }
}
const SWITCHED: Feed = Feed {
    mutes: &[(0, 0), (5_000, 1), (5_500, 1), (6_000, 0), (90_000, 0)],
    ..PLAIN_FEED
};
fn at(points: &[(u64, i32)]) -> Vec<(Position, i32)> {
    let at = |&(n, v): &(u64, i32)| (Position::Samples(n), v);
    points.iter().map(at).collect()
}

#[test]
fn volume_and_mute_moves_are_saved_apart() {
    let feeds = Feed {
        volumes: &[(0, -100), (48_000, -60)],
        ..SWITCHED
    };
    let mut desk = Desk::new(&sources(vec![feeds], vec![PLAIN_FEED]));
    let mono = desk.track("Mono");
    let mut points = mono.gain_points.to_vec();
    points[0].gain *= 0.5;
    mono.gain_points = points.into();
    let (raw, _) = desk.kept();
    assert_eq!(feed(&raw, "Mono").volumes.points[0].1, -160);
    assert_eq!(feed(&raw, "Mono").mutes.points, at(SWITCHED.mutes));
    // A fader that rests while the mute moves.
    let mut desk = Desk::new(&sources(vec![SWITCHED], vec![PLAIN_FEED]));
    desk.track("Mono").gain = 0.5;
    let (raw, _) = desk.kept();
    assert_eq!(feed(&raw, "Mono").volumes.points, at(&[(0, -60)]));
    assert_eq!(feed(&raw, "Mono").mutes.points, at(SWITCHED.mutes));
}

#[test]
fn mute_moves_are_drawn_changed_and_cleared() {
    let mut desk = Desk::new(&sources(vec![SWITCHED], vec![PLAIN_FEED]));
    let old = [off(0, false), off(5_000, true), off(6_000, false)];
    assert_eq!(*desk.track("Mono").mute_points, old);
    let mut now = old.to_vec();
    now.insert(1, off(2_000, true));
    now.insert(2, off(3_000, false));
    // One that changes nothing is no loss.
    now.push(off(7_000, false));
    desk.track("Mono").mute_points = now.into();
    let fresh = vec![off(100, true), off(200, false)];
    desk.track("Wide").mute_points = fresh.clone().into();
    let (raw, again) = desk.kept();
    let new = feed(&raw, "Mono").mutes.points;
    // The point in the middle of the mute that stayed is still there.
    let first = [
        (0, 0),
        (2_000, 1),
        (3_000, 0),
        (5_000, 1),
        (5_500, 1),
        (6_000, 0),
    ];
    assert!(new.starts_with(&at(&first)), "{new:?}");
    assert_eq!(*find(&again, "Wide").mute_points, *fresh);
    assert!(!feed(&raw, "Wide").mute, "the button stays as it is");
    // Clearing them leaves the button.
    let mono = desk.track("Mono");
    (mono.mute, mono.mute_points) = (true, vec![].into());
    let (raw, again) = desk.kept();
    assert_eq!(feed(&raw, "Mono").mutes.points, at(&[(0, 1)]));
    assert!(find(&again, "Mono").mute);
    // A line that never changes is kept, but leaves no room for another button.
    let mono = desk.track("Mono");
    (mono.mute, mono.mute_points) = (false, vec![off(50, true)].into());
    let (raw, lost) = desk.save();
    assert_eq!(feed(&raw, "Mono").mutes.points, at(&[(0, 1)]));
    assert_eq!(lost, ["Mono: mute"]);
}

#[test]
fn mute_moves_find_their_place_in_musical_time() {
    const FIRST: u64 = 1_000_000_000_000;
    let musical = Feed {
        volumes: &[(FIRST, -100), (FIRST + 960_000, 0)],
        mutes: &[(FIRST, 0), (FIRST + 960_000, 1), (FIRST + 1_920_000, 0)],
        base: Base::Musical,
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![musical], vec![PLAIN_FEED]));
    let mut points = desk.track("Mono").mute_points.to_vec();
    assert_eq!(
        points,
        [off(0, false), off(24_000, true), off(48_000, false)]
    );
    points[1].frame += 1_234;
    desk.track("Mono").mute_points = points.clone().into();
    assert_eq!(*find(&desk.kept().1, "Mono").mute_points, *points);
}

#[test]
fn mute_moves_without_a_place_are_named() {
    let bare = Feed {
        base: Base::Missing,
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![bare], vec![PLAIN_FEED]));
    desk.track("Mono").mute_points = vec![off(0, false), off(9, true)].into();
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Mono: mute automation"]);
}

#[test]
fn a_closed_fader_does_not_wipe_out_the_curve_below_it() {
    let drawn = [up(0, 0.25, false), up(9_000, 1., false)];
    let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    let track = desk.track("Mono");
    (track.gain, track.gain_points) = (0., drawn.to_vec().into());
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert_eq!(lost, ["Mono: fader", "Mono: volume automation"]);
    // The same with a curve the session came with.
    let moving = Feed {
        volumes: &[(0, -100), (10_000, 0)],
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![moving], vec![PLAIN_FEED]));
    desk.track("Mono").gain = 0.;
    let (saved, lost) = desk.save();
    assert_eq!(saved, desk.raw);
    assert!(lost.contains(&"Mono: volume automation".into()), "{lost:?}");
}

#[test]
fn edits_on_both_sides_of_a_jump_leave_it_alone() {
    const DRIFT: &[(u64, i32)] = &[(0, -100), (1_000, 50), (1_000, 0), (3_000, 20)];
    let mut desk = Desk::new(&sources(
        vec![Feed {
            pans: &[0],
            drift: DRIFT,
            ..PLAIN_FEED
        }],
        vec![Feed {
            drift: DRIFT,
            ..PLAIN_FEED
        }],
    ));
    let track = desk.track("Mono");
    let mut points = track.pan_points.to_vec();
    points[0].left = -0.5;
    points.last_mut().unwrap().left = 0.4;
    track.pan_points = points.into();
    // Two moves of the right side do not touch the left one.
    let track = desk.track("Wide");
    let mut points = track.pan_points.to_vec();
    points[0].right = Some(0.5);
    points.last_mut().unwrap().right = Some(-0.5);
    track.pan_points = points.into();
    let (raw, _) = desk.kept();
    let at = |frame, v| (Position::Samples(frame), v);
    let mono = feed(&raw, "Mono").lefts.points;
    assert_eq!(
        mono[mono.len() - 3..],
        [at(1_000, 50), at(1_000, 0), at(3_000, 40)]
    );
    assert_eq!(mono[0], at(0, -50));
    let (old, new) = (feed(&desk.raw, "Wide"), feed(&raw, "Wide"));
    assert_eq!(old.lefts.points, new.lefts.points);
    assert!(new.rights.moves());
}

#[test]
fn a_strip_without_a_lane_does_not_stop_the_others() {
    let bare = Feed {
        base: Base::Missing,
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![bare], vec![PLAIN_FEED]));
    desk.track("Mono").gain_points = vec![up(0, 1., false), up(100, 0.5, false)].into();
    desk.track("Wide").gain = 0.5;
    let (saved, lost) = desk.save();
    assert_eq!(lost, ["Mono: volume automation"]);
    assert_eq!(feed(&saved, "Wide").volume, -60);
}

#[test]
fn musical_lanes_stay_musical() {
    let points = |n: u64| (ORIGIN + n * BEAT, -(n as i32) * 10);
    let moving = [points(0), points(1), points(2)];
    for volumes in [&moving[..], &[]] {
        let musical = Feed {
            volumes,
            base: Base::Musical,
            ..PLAIN_FEED
        };
        let mut desk = Desk::new(&sources(vec![musical], vec![PLAIN_FEED]));
        let track = desk.track("Mono");
        let mut points = track.gain_points.to_vec();
        points.push(up(200_000, 0.5, false));
        points.push(up(200_100, 0.25, true));
        track.gain_points = points.into();
        let (raw, _) = desk.kept();
        let lane = feed(&raw, "Mono").volumes;
        assert!(lane.musical);
        assert!(
            lane.points
                .iter()
                .all(|p| matches!(p.0, Position::Ticks(_)))
        );
        let old = feed(&desk.raw, "Mono").volumes.points;
        assert_eq!(lane.points[..old.len()], old);

        desk.track("Mono").gain_points = vec![].into();
        desk.track("Mono").gain = 0.5;
        assert!(feed(&desk.kept().0, "Mono").volumes.musical);
    }
}

#[test]
fn short_fades_use_every_sample_they_need() {
    for length in [1, 2, 3, 10, 40, 300] {
        let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
        desk.track("Mono").gain_points = vec![
            up(500, 1., false),
            up(500 + length, 0., false),
            up(2_000, 0., true),
            up(3_000, 0., false),
            up(3_000 + length, 1., false),
        ]
        .into();
        desk.kept();
    }
}

#[test]
fn comparing_goes_up_to_the_last_sample() {
    let end = |gain| Track {
        gain_points: vec![up(0, 1., false), up(u64::MAX, gain, false)].into(),
        ..Track::auxiliary("End".into())
    };
    use super::super::super::lanes;
    assert!(lanes::alike(&end(0.5), &end(0.5)));
    assert!(!lanes::alike(&end(0.5), &end(0.8)));
    let pans = |left| Track {
        pan_points: vec![over(0, 0., None, false), over(u64::MAX, left, None, false)].into(),
        ..Track::auxiliary("End".into())
    };
    assert!(lanes::alike_pans(&pans(1.), &pans(1.)));
    assert!(!lanes::alike_pans(&pans(1.), &pans(0.5)));
}

/// Both volumes of a strip, and the points of its lane.
pub(super) fn volumes(raw: &[u8], name: &str) -> (i32, Option<i32>, Vec<i32>) {
    let feed = feed(raw, name);
    let points = feed.volumes.points.iter().map(|p| p.1);
    (feed.volume, feed.own, points.collect())
}
#[test]
fn a_fader_below_a_vca_master_keeps_what_the_master_adds() {
    let level = |tenths: f32| 10f32.powf(tenths / 200.);
    let below = |volumes| Feed {
        volume: -60,
        vca: -20,
        volumes,
        pans: &[0],
        ..PLAIN_FEED
    };
    // At rest the strip shows the volume with the master.
    let mut desk = Desk::new(&sources(vec![below(&[(0, 0)])], vec![PLAIN_FEED]));
    assert_eq!(volumes(&desk.raw, "Mono"), (-60, Some(-40), vec![-40]));
    desk.track("Mono").gain = level(-120.);
    let (raw, again) = desk.kept();
    assert_eq!(volumes(&raw, "Mono"), (-120, Some(-100), vec![-100]));
    near(find(&again, "Mono").gain, level(-120.));
    // Silence would hide what the master adds, and a later save could not tell.
    desk.track("Mono").gain = 0.;
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Mono: fader"]);
    assert!(raw == desk.raw);
    // The volume without the master would be above the range of the fader.
    desk.track("Mono").gain = level(110.);
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Mono: fader"]);
    assert!(raw == desk.raw);
    // Its lane has no place for a master, so new moves would sound different.
    desk.track("Mono").gain = level(-60.);
    desk.track("Mono").gain_points = vec![up(0, 1., false), up(9_000, 0.5, false)].into();
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Mono: volume automation"]);
    assert!(raw == desk.raw);

    // Moves are shown without the master, and stay so.
    let moves: &[(u64, i32)] = &[(0, -40), (10_000, -100)];
    let mut desk = Desk::new(&sources(vec![below(moves)], vec![PLAIN_FEED]));
    desk.track("Mono").gain *= level(-30.);
    let (raw, _) = desk.kept();
    assert_eq!(volumes(&raw, "Mono"), (-90, Some(-70), vec![-70, -130]));
    // Without them it rests at the level that is heard.
    desk.track("Mono").gain_points = vec![].into();
    desk.track("Mono").gain = level(-120.);
    let (raw, _) = desk.kept();
    assert_eq!(volumes(&raw, "Mono"), (-120, Some(-100), vec![-100]));
}
/// The values of every main output and send below a block.
pub(super) fn each_values(node: &mut Node, edit: &mut dyn FnMut(&mut Vec<u8>)) {
    if node.kind == 0x1029 {
        edit(node.head(172).unwrap());
    }
    node.nodes().for_each(|n| each_values(n, edit));
}
#[test]
fn a_strip_without_a_second_value_keeps_its_controls() {
    let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    let mut tree = Tree::read(&desk.raw).unwrap();
    for table in &mut tree.tables {
        each_values(table, &mut |values| values.truncate(79));
    }
    desk.raw = tree.write().unwrap();
    let wide = desk.track("Wide");
    wide.gain = 0.5;
    wide.mute = true;
    wide.pan.as_mut().unwrap().left = -0.5;
    let mono = desk.track("Mono");
    mono.gain_points = vec![up(0, 1., false), up(9_000, 0.5, false)].into();
    mono.pan_points = vec![
        over(0, -1., Some(1.), false),
        over(900, 0., Some(1.), false),
    ]
    .into();
    let (raw, lost) = desk.save();
    let told = lost.join("\n");
    for part in ["Mono: volume automation", "Mono: pan automation", "Wide: "] {
        assert!(told.contains(part), "{told}");
    }
    assert!(raw == desk.raw, "{told}");
}
#[test]
fn both_values_of_a_control_are_written() {
    let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    let wide = desk.track("Wide");
    wide.mute = true;
    wide.gain = 0.5;
    wide.pan = Some(Pan {
        left: -0.5,
        right: Some(0.25),
        ..wide.pan.unwrap()
    });
    // The separate reader compares the two copies.
    desk.kept();
}
#[test]
fn volumes_that_do_not_fit_together_are_told_apart() {
    let with = |first: i32, second: i32| {
        let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
        let mut tree = Tree::read(&desk.raw).unwrap();
        for table in &mut tree.tables {
            each_values(table, &mut |values| {
                values[1..5].copy_from_slice(&first.to_le_bytes());
                values[87..91].copy_from_slice(&second.to_le_bytes());
            });
        }
        desk.raw = tree.write().unwrap();
        desk.track("Mono").gain = 10f32.powf(-0.5);
        desk
    };
    // An earlier version wrote the first volume and the lane, not the second.
    let desk = with(0, -70);
    let (raw, lost) = desk.save();
    assert!(
        !lost.iter().any(|l| l.starts_with("Mono: fader")),
        "{lost:?}"
    );
    assert_eq!(volumes(&raw, "Mono"), (-100, Some(-100), vec![-100]));
    // The lane holds neither of them.
    let desk = with(-30, -70);
    let (raw, lost) = desk.save();
    assert!(lost.iter().any(|l| l == "Mono: fader"), "{lost:?}");
    assert_eq!(volumes(&raw, "Mono"), (-30, Some(-70), vec![0]));
}
/// Changes the values of all outputs of one strip.
fn with_values(desk: &mut Desk, strip: usize, edit: &dyn Fn(&mut Vec<u8>)) {
    let mut tree = Tree::read(&desk.raw).unwrap();
    let table = tree.tables.iter_mut().find(|t| t.kind == 0x2624).unwrap();
    each_values(table.nodes().nth(strip).unwrap(), &mut |v| edit(v));
    desk.put(&mut tree);
}
fn put_volumes(first: i32, second: i32) -> impl Fn(&mut Vec<u8>) {
    move |values| {
        values[1..5].copy_from_slice(&first.to_le_bytes());
        values[87..91].copy_from_slice(&second.to_le_bytes());
    }
}
#[test]
fn moves_that_start_silent_do_not_hide_a_master() {
    let below = Feed {
        volume: -60,
        vca: -20,
        volumes: &[(0, -40), (10_000, -100)],
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![below], vec![PLAIN_FEED]));
    desk.track("Mono").gain_points =
        vec![up(0, 0., false), up(5_000, 0., true), up(9_000, 1., false)].into();
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Mono: volume automation"]);
    assert!(raw == desk.raw);
}
#[test]
fn volumes_that_differ_without_a_lane_are_left_alone() {
    for (second, gone) in [(0, false), (-60, true)] {
        let bare = Feed {
            base: Base::Missing,
            ..PLAIN_FEED
        };
        let mut desk = Desk::new(&sources(vec![bare], vec![PLAIN_FEED]));
        with_values(&mut desk, 0, &put_volumes(0, second));
        desk.track("Mono").gain = 0.25;
        desk.track("Wide").gain = 0.5;
        let (raw, lost) = desk.save();
        assert_eq!(lost.contains(&"Mono: fader".to_owned()), gone, "{lost:?}");
        let old = volumes(&desk.raw, "Mono");
        let new = (-120, Some(-120), vec![]);
        assert_eq!(volumes(&raw, "Mono"), if gone { old } else { new });
        assert_eq!(volumes(&raw, "Wide").0, -60);
    }
}
#[test]
fn part_of_a_second_copy_stops_no_other_strip() {
    for size in [79, 90, 91, 131, 171, 172] {
        let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
        with_values(&mut desk, 0, &|values| values.truncate(size));
        let old = feed(&desk.raw, "Mono");
        // All of these are too small to see once they are rounded.
        let mono = desk.track("Mono");
        mono.gain = 0.999;
        mono.pan.as_mut().unwrap().left += 0.001;
        desk.track("Wide").gain = 0.5;
        let (raw, lost) = desk.save();
        let named = ["Mono: fader", "Mono: pan"];
        let named = if size < 172 { &named[..] } else { &[] };
        assert_eq!(lost, named, "{size}");
        assert_eq!(feed(&raw, "Mono").volume, old.volume);
        assert_eq!(volumes(&raw, "Wide").0, -60);
        desk.track("Mono").mute = true;
        let (raw, lost) = desk.save();
        assert_eq!(lost.contains(&"Mono: mute".to_owned()), size < 172);
        assert_eq!(feed(&raw, "Mono").mute, size == 172);
    }
}
#[test]
fn a_pan_beyond_its_range_is_named() {
    let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    desk.track("Mono").pan.as_mut().unwrap().left = 1.0001;
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Mono: pan"]);
    assert!(raw == desk.raw);
}
#[test]
fn damaged_volumes_hold_only_the_fader_back() {
    let moves = [(0, 0), (10_000, -60)];
    for (first, second) in [
        (-5, i32::MIN),
        (i32::MAX, -1),
        (-5, i32::MAX),
        (i32::MIN, 1),
    ] {
        for (volumes, gain) in [
            (&[][..], None),
            (&[], Some(0.5)),
            (&moves, None),
            (&moves, Some(0.5)),
        ] {
            let mono = Feed {
                volumes,
                ..PLAIN_FEED
            };
            let mut desk = Desk::new(&sources(vec![mono], vec![PLAIN_FEED]));
            with_values(&mut desk, 0, &put_volumes(first, second));
            let mono = desk.track("Mono");
            mono.mute = true;
            if let Some(gain) = gain {
                mono.gain *= gain;
                mono.gain += 0.01;
            }
            let (raw, lost) = desk.save();
            let named = ["Mono: fader", "Mono: volume automation"];
            let named = lost.iter().any(|l| named.contains(&l.as_str()));
            assert_eq!(named, gain.is_some(), "{lost:?}");
            assert!(feed(&raw, "Mono").mute);
            let feed = feed(&raw, "Mono");
            assert_eq!((feed.volume, feed.own), (first, Some(second)));
        }
    }
}
#[test]
fn a_silent_strip_below_a_vca_master_does_not_tell_its_share() {
    let mut blocks = names::with(&[("Hall", 1), ("Mono", 2), ("Wide", 3), ("Keys", 4)]);
    let one = [&1u32.to_le_bytes()[..], &order::group("Two", &[1, 3])].concat();
    blocks.push(block(0x202b, 1, &[&one[..], &one, &[0, 0]].concat()));
    let mut desk = Desk::of(converted(blocks, check::matches));
    desk.track("Mono").gain = 0.;
    desk.track("Wide").gain = 0.;
    let silent = desk.kept().0;
    let mixed = (-1440, Some(-1440), vec![-1440]);
    assert_eq!(volumes(&silent, "Mono"), mixed);
    for master in [false, true] {
        let mut tree = Tree::read(&silent).unwrap();
        let list = tree.tables.iter_mut().find(|t| t.kind == 0x202b).unwrap();
        for two in list.nodes().filter(|_| master) {
            let bytes = two.head(12).unwrap();
            let end = bytes.len() - 2;
            assert_eq!(bytes[end..], [0xff; 2]);
            bytes[end..].copy_from_slice(&0u16.to_le_bytes());
        }
        desk.put(&mut tree);
        desk.track("Mono").gain = 0.5;
        desk.track("Wide").gain = 0.5;
        let (raw, lost) = desk.save();
        let named = ["Mono: fader"];
        assert_eq!(lost, if master { &named[..] } else { &[] });
        assert_eq!(feed(&raw, "Mono").volume, if master { -1440 } else { -60 });
        assert_eq!(volumes(&raw, "Wide"), (-60, Some(-60), vec![-60]));
    }
}
#[test]
fn damaged_lane_levels_hold_only_the_fader_back() {
    for (moves, sound) in [
        ([(0, i32::MIN), (10_000, -1440)], false),
        ([(0, -1440), (10_000, i32::MIN)], false),
        ([(0, i32::MIN), (10_000, -60)], false),
        ([(0, -60), (10_000, i32::MIN)], false),
        ([(0, i32::MAX), (10_000, -1440)], false),
        ([(0, -1441), (10_000, -60)], false),
        ([(0, -60), (10_000, 121)], false),
        ([(0, -1440), (10_000, -60)], true),
    ] {
        for gain in [0., 0.25, 0.5] {
            let mono = Feed {
                volume: -60,
                volumes: &moves,
                ..PLAIN_FEED
            };
            let mut desk = Desk::new(&sources(vec![mono], vec![PLAIN_FEED]));
            let old = volumes(&desk.raw, "Mono");
            assert_eq!(old.2, moves.map(|m| m.1), "the lane is not wide");
            let mono = desk.track("Mono");
            mono.mute = true;
            mono.gain *= gain;
            let (raw, lost) = desk.save();
            assert!(feed(&raw, "Mono").mute);
            if !sound {
                let named = ["Mono: fader", "Mono: volume automation"];
                let named = lost.iter().any(|l| named.contains(&l.as_str()));
                assert!(named, "{moves:?} {gain}: {lost:?}");
                assert_eq!(volumes(&raw, "Mono"), old);
            }
        }
    }
}
#[test]
fn a_level_hidden_by_a_jump_holds_only_the_fader_back() {
    for moves in [
        [(0, -1440), (1, 0), (1, -1440)],
        [(0, -1440), (1, 120), (1, -1440)],
    ] {
        let mono = Feed {
            volume: -60,
            volumes: &moves,
            ..PLAIN_FEED
        };
        let mut desk = Desk::new(&sources(vec![mono], vec![PLAIN_FEED]));
        let old = volumes(&desk.raw, "Mono");
        let mono = desk.track("Mono");
        assert!(mono.gain > 0. && !mono.gain_points.is_empty());
        assert!(mono.gain_points.iter().all(|p| p.gain == 0.));
        mono.mute = true;
        mono.gain = 0.;
        let (raw, lost) = desk.save();
        assert!(feed(&raw, "Mono").mute);
        let named = ["Mono: fader", "Mono: volume automation"];
        assert!(lost.iter().any(|l| named.contains(&l.as_str())), "{lost:?}");
        assert_eq!(volumes(&raw, "Mono"), old);
    }
}

#[test]
fn a_fader_written_during_playback_is_saved() {
    use brotools_engine::{Ride, write};
    let mut desk = Desk::new(&sources(vec![PLAIN_FEED], vec![PLAIN_FEED]));
    // Onto a resting fader, over what that left, and louder than before, for
    // which the fader makes room.
    let rides: [&[(u64, f32)]; 3] = [
        &[(1_000, 1.), (9_000, 0.4), (20_000, 0.8)],
        &[(5_000, 0.2), (7_000, 0.), (12_000, 0.6)],
        &[(30_000, 0.5), (40_000, 3.9), (60_000, 1.)],
    ];
    for levels in rides {
        let mut ride = Ride::default();
        levels.iter().for_each(|&(at, to)| ride.note(at, to));
        let mono = desk.track("Mono");
        (mono.gain, mono.gain_points) = write(&mono.volume(), &ride, 480).unwrap();
        let (_, again) = desk.kept();
        let (a, b) = (find(&desk.now, "Mono"), find(&again, "Mono"));
        for at in (0..90_000).step_by(37) {
            let (x, y) = (heard(a, at), heard(b, at));
            assert!((x - y).abs() <= 0.012 * x.max(y) + 1.5e-4, "{at}: {x} {y}");
        }
    }
    // Automation that is off has no place in the file, on a track or a send.
    let modes = [
        brotools_engine::AutomationMode::Off,
        brotools_engine::AutomationMode::Touch,
    ];
    for mode in modes {
        let at = desk.now.tracks.iter().position(|t| t.name == "Mono");
        desk.now.set_automation(at.unwrap(), mode, 0).unwrap();
        assert_eq!(desk.save().1, ["Mono: automation mode"]);
    }
}
#[test]
fn what_is_safe_has_no_place_in_the_file_and_leaves_the_rest_alone() {
    let send = Feed {
        to: ("Hall", 103),
        ..PLAIN_FEED
    };
    let mut hall = strip(0x261e, "Hall", vec![PLAIN_FEED]);
    hall.input = Some(("Hall", 103));
    let [mono, wide, keys] = sources(vec![SWITCHED, send], vec![PLAIN_FEED]);
    let mut desk = Desk::new(&[mono, wide, keys, hall]);
    let at = desk.now.tracks.iter().position(|t| t.name == "Mono");
    let at = at.unwrap();
    assert!(!desk.now.tracks[at].routing.sends.is_empty());
    for part in [Part::Output, Part::Send(0)] {
        desk.now.set_safe(at, part, true).unwrap();
        assert_eq!(desk.save().1, ["Mono: Automation Safe"]);
    }
    // Another edit of the track is written along with it.
    desk.track("Mono").gain = 0.5;
    let (raw, lost) = desk.save();
    assert_eq!(lost, ["Mono: Automation Safe"]);
    desk.track("Mono").unguard();
    assert_eq!(desk.save(), (raw, vec![]));
}

#[test]
fn the_button_of_a_mute_that_moves_is_kept() {
    let held = || Feed {
        mute: true,
        ..SWITCHED
    };
    let mut desk = Desk::new(&sources(vec![held()], vec![PLAIN_FEED]));
    assert!(desk.track("Mono").mute);
    // Other moves leave it.
    let mut points = desk.track("Mono").mute_points.to_vec();
    points[1].frame = 4_000;
    desk.track("Mono").mute_points = points.clone().into();
    let (raw, again) = desk.kept();
    assert!(feed(&raw, "Mono").mute && find(&again, "Mono").mute);
    // It can be pressed on its own, and the moves stay.
    let mut desk = Desk::new(&sources(vec![held()], vec![PLAIN_FEED]));
    desk.track("Mono").mute = false;
    let (raw, again) = desk.kept();
    assert!(!feed(&raw, "Mono").mute && !find(&again, "Mono").mute);
    assert_eq!(feed(&raw, "Mono").mutes.points, at(SWITCHED.mutes));
    // It is not lost without a word where it cannot be written.
    let mut strips = sources(vec![SWITCHED], vec![PLAIN_FEED]);
    strips[0].active = false;
    let mut desk = Desk::new(&strips);
    desk.track("Mono").mute = true;
    assert_eq!(desk.save().1, ["Mono: mute"]);
}

#[test]
fn a_mute_lane_of_an_unknown_width_stops_no_other_edit() {
    let bare = Feed {
        mutes: &[],
        ..PLAIN_FEED
    };
    let (mut raw, dir) = converted(
        tables(&sources(vec![bare], vec![PLAIN_FEED])),
        check::matches,
    );
    let mut tree = Tree::read(&raw).unwrap();
    let row = tree.table(0x2624).unwrap().nodes().next().unwrap();
    let body = match row.kind {
        0x2621 => row,
        _ => row.child(0x261b).unwrap(),
    };
    let feed_of = body.child(0x260d).unwrap();
    let lane = feed_of.nodes().filter(|n| n.kind == 0x260a).nth(1).unwrap();
    lane.flat().unwrap()[14..16].copy_from_slice(&[0, 0]);
    raw = tree.write().unwrap();
    let open = |raw: &[u8]| {
        let project = dir.path().join("Song.brotools");
        let opened = super::super::super::open(raw, dir.path(), true, &project);
        (opened.unwrap().0, project)
    };
    type Edit = fn(&mut Track);
    let edits: [(&str, Edit); 2] = [
        ("mute", |t| t.mute = true),
        ("mute automation", |t| {
            t.mute_points = vec![off(0, false), off(9, true)].into();
        }),
    ];
    for (what, edit) in edits {
        let (mut now, project) = open(&raw);
        let mut tracks = now.tracks.iter_mut();
        edit(tracks.find(|t| t.name == "Mono").unwrap());
        tracks.find(|t| t.name == "Wide").unwrap().gain = 0.5;
        let (new, lost) = saved(&raw, dir.path(), &project, &now);
        assert_eq!(lost, [format!("Mono: {what}")]);
        assert_eq!(feed(&new, "Wide").volume, -60);
    }
}

/// As an earlier version showed a volume of 1 or `gain` with the moves of `SWITCHED`.
fn mixed(gain: f32) -> Vec<GainPoint> {
    vec![
        up(0, gain, false),
        up(4_999, gain, false),
        up(5_000, 0., true),
        up(6_000, gain, false),
    ]
}
#[test]
fn an_autosave_of_an_earlier_version_keeps_the_mute_moves_of_its_file() {
    let send = Feed {
        to: ("Hall", 103),
        volume: -60,
        volumes: &[(0, -60)],
        ..SWITCHED
    };
    let mut hall = strip(0x261e, "Hall", vec![PLAIN_FEED]);
    hall.input = Some(("Hall", 103));
    let quiet = Feed {
        volume: -60,
        volumes: &[(0, -60)],
        ..SWITCHED
    };
    let [mono, wide, keys] = sources(vec![quiet, send], vec![PLAIN_FEED]);
    let strips = [mono, wide, keys, hall];
    let older = || {
        let mut desk = Desk::new(&strips);
        let mono = desk.track("Mono");
        let gain = mono.gain;
        (mono.gain, mono.gain_points) = (1., mixed(gain).into());
        mono.mute_points = Default::default();
        let send = &mut mono.routing.sends[0];
        let gain = send.gain;
        (send.gain, send.gain_points) = (1., mixed(gain).into());
        send.mute_points = Default::default();
        desk
    };
    let lanes = |raw: &[u8]| {
        let feed = feed(raw, "Mono");
        (feed.volumes.points, feed.mutes.points)
    };
    let write = |desk: &Desk, now: &Session, last: Option<&Session>, folded: bool| {
        use super::super::super::{Before, Earlier, save};
        let project = desk.dir.path().join("Song.brotools");
        let last = last.map_or(Before::Nothing, Before::Known);
        let earlier = Earlier {
            folded,
            ..last.into()
        };
        save(&desk.raw, desk.dir.path(), false, &project, now, earlier).unwrap()
    };
    let both = ["Mono: volume automation", "Mono: mute automation"];
    let stays = (at(&[(0, -60)]), at(SWITCHED.mutes));
    // Whatever became of the curve since, both lanes stay and are named.
    let edits: [fn(&mut Vec<GainPoint>); 5] = [
        |_| {},
        |all| all[0].gain = 1.,
        |all| all[2].gain = 0.5,
        |all| {
            all.remove(2);
        },
        Vec::clear,
    ];
    for (n, edit) in edits.into_iter().enumerate() {
        let mut desk = older();
        let mut points = desk.track("Mono").gain_points.to_vec();
        edit(&mut points);
        desk.track("Mono").gain_points = points.into();
        desk.track("Wide").gain = 0.5;
        let last = older().now;
        for last in [None, Some(&last)] {
            let out = write(&desk, &desk.now, last, true);
            assert_eq!(lanes(&out.bytes), stays, "{n}");
            assert_ne!(out.bytes, desk.raw, "the other edit is saved");
            let lost = out.missing.iter().map(ToString::to_string);
            let lost = lost.collect::<Vec<_>>();
            for what in both {
                let named = lost.iter().any(|l| l.starts_with(what));
                assert!(named, "{n}: {lost:?}");
            }
        }
    }
    // The autosave says which kind it is, and so do all that are made of it.
    let desk = older();
    let project = desk.dir.path().join("Song.brotools");
    let file = desk.dir.path().join("Song.ptx");
    std::fs::write(&file, &desk.raw).unwrap();
    let original = crate::Original::new(&file, desk.raw.clone(), None, &project);
    let snapshot = desk.dir.path().join("1-Song.autosave.brotools");
    let made = original.keep_beside(&snapshot).unwrap();
    let again = || crate::Original::of_snapshot(&snapshot);
    let current = again().unwrap().unwrap();
    assert!(
        !lanes(&current.rewrite(&desk.now).unwrap().bytes)
            .0
            .eq(&stays.0)
    );
    let mut note: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&made[1]).unwrap()).unwrap();
    note.as_object_mut().unwrap().remove("mutes_apart").unwrap();
    std::fs::write(&made[1], note.to_string()).unwrap();
    let mut old = again().unwrap().unwrap();
    let out = old.rewrite(&desk.now).unwrap();
    assert_eq!(lanes(&out.bytes), stays);
    old.replace(out).unwrap();
    assert_eq!(lanes(&old.rewrite(&desk.now).unwrap().bytes), stays);
    let snapshot = desk.dir.path().join("2-Song.autosave.brotools");
    old.keep_beside(&snapshot).unwrap();
    let next = crate::Original::of_snapshot(&snapshot);
    let next = next.unwrap().unwrap();
    assert_eq!(lanes(&next.rewrite(&desk.now).unwrap().bytes), stays);
}
/// A curve that looks like a mute of an earlier version is a curve like any other.
#[test]
fn a_silent_point_on_an_unmuted_track_is_saved_as_volume() {
    let muted = Feed {
        mute: true,
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![muted], vec![PLAIN_FEED]));
    let mono = desk.track("Mono");
    assert!(mono.mute);
    mono.mute = false;
    mono.gain_points = vec![up(0, 0., true)].into();
    let (_, again) = desk.kept();
    let mono = find(&again, "Mono");
    assert!(!mono.mute && mono.gain * mono.gain_points.first().map_or(1., |p| p.gain) == 0.);
}
/// Both sends go to one bus, so only their other settings tell them apart.
#[test]
fn mute_moves_that_change_places_between_sends_are_named() {
    let send = Feed {
        to: ("Room", 104),
        ..SWITCHED
    };
    let other = Feed {
        post: false,
        mutes: &[(0, 0), (20_000, 1), (30_000, 0)],
        ..send
    };
    let [mono, wide, keys] = sources(vec![PLAIN_FEED, send, other], vec![PLAIN_FEED]);
    let mut room = strip(0x261e, "Room", vec![PLAIN_FEED]);
    room.input = Some(("Room", 104));
    let mut desk = Desk::new(&[mono, wide, keys, room]);
    assert!(desk.save().1.is_empty());
    let sends = &mut desk.track("Mono").routing.sends;
    let first = sends[0].mute_points.clone();
    assert!(first.len() > 1 && first != sends[1].mute_points);
    sends[0].mute_points = std::mem::replace(&mut sends[1].mute_points, first);
    assert_eq!(desk.save().1, ["Mono: mute automation of sends"]);
}
#[test]
fn a_mute_that_never_changes_keeps_the_button_for_inputs() {
    // The later point at one place counts, and the button is open.
    let turned = Feed {
        mutes: &[(0, 0), (0, 1)],
        ..PLAIN_FEED
    };
    let mut desk = Desk::new(&sources(vec![turned], vec![PLAIN_FEED]));
    let mono = desk.track("Mono");
    assert!(!mono.mute);
    let points = mono.mute_points.iter().map(|p| (p.frame, p.mute));
    assert_eq!(points.collect::<Vec<_>>(), [(0, true)]);
    assert!(desk.save().1.is_empty());
    // The button is kept by itself, and the lane as it was.
    desk.track("Mono").mute = true;
    let (raw, again) = desk.kept();
    let mono = feed(&raw, "Mono");
    assert!(mono.mute && mono.mutes.points == at(&[(0, 0), (0, 1)]));
    assert!(find(&again, "Mono").mute);
    // A lane that rests has no room for a button of its own.
    let mut desk = Desk::new(&sources(vec![SWITCHED], vec![PLAIN_FEED]));
    let point = MutePoint {
        frame: 0,
        mute: true,
    };
    desk.track("Mono").mute_points = vec![point].into();
    assert_eq!(desk.save().1, ["Mono: mute"]);
}

#[test]
fn a_send_that_goes_takes_no_moves_of_others_along() {
    let hall = Feed {
        to: ("Hall", 103),
        ..PLAIN_FEED
    };
    let room = Feed {
        to: ("Room", 104),
        ..SWITCHED
    };
    let [mono, wide, keys] = sources(vec![PLAIN_FEED, hall, room], vec![PLAIN_FEED]);
    let returns = [("Hall", 103), ("Room", 104)].map(|input| {
        let mut strip = strip(0x261e, input.0, vec![PLAIN_FEED]);
        strip.input = Some(input);
        strip
    });
    let [hall, room] = returns;
    let mut desk = Desk::new(&[mono, wide, keys, hall, room]);
    desk.track("Mono").routing.sends.remove(0);
    let (_, lost) = desk.save();
    assert_eq!(lost, ["Mono: output and sends"]);
    desk.track("Mono").routing.sends[0].mute_points = Default::default();
    let (_, lost) = desk.save();
    assert!(
        lost.contains(&"Mono: mute automation of sends".to_string()),
        "{lost:?}"
    );
}

#[test]
fn mapped_and_unknown_insert_controls_survive_together() {
    let [mut mono, wide, keys] = sources(vec![PLAIN_FEED], vec![PLAIN_FEED]);
    mono.inserts = vec![insert(
        0,
        None,
        &[("Unknown", 111), ("sldC", 0), ("MasterBypassID", 0)],
    )];
    let mut desk = Desk::new(&[mono, wide, keys]);
    fn slot(tree: &mut Tree) -> &mut Node {
        let row = tree.table(0x2624).unwrap().nodes().next().unwrap();
        row.child(0x261b)
            .unwrap()
            .child(0x2627)
            .unwrap()
            .child(0x2616)
            .unwrap()
    }
    let mut tree = Tree::read(&desk.raw).unwrap();
    let state = b"opaque settings, not interpreted here";
    let core = slot(&mut tree)
        .child(0x2615)
        .unwrap()
        .child(0x2613)
        .unwrap();
    core.parts
        .push(super::super::super::tree::Part::Node(Node::new(
            0x1038,
            1,
            state.to_vec(),
        )));
    let unknown = |tree: &mut Tree| {
        slot(tree)
            .child(0x2614)
            .unwrap()
            .nodes()
            .next()
            .unwrap()
            .clone()
    };
    let original = unknown(&mut tree);
    desk.put(&mut tree);

    // The last point needs another run, as its distance will not fit in u32.
    let far = u64::from(u32::MAX) + 2;
    let threshold = [
        up(0, 0., false),
        up(1, 0.25, false),
        up(48_000, 0.75, false),
        up(far, 1., false),
    ];
    let bypass = [up(0, 0., true), up(24_000, 1., true)];
    let plug = &mut desk.track("Mono").inserts[0];
    plug.moves
        .insert("threshold".into(), threshold.to_vec().into());
    plug.moves.insert("bypass".into(), bypass.to_vec().into());
    let (saved, again) = desk.kept();
    let new = &find(&again, "Mono").inserts[0];
    assert_eq!(&*new.moves["threshold"], &threshold);
    assert_eq!(&*new.moves["bypass"], &bypass);
    let mixer = Document::decode(&saved).unwrap().mixer.unwrap().unwrap();
    let insert = &mixer.strips[0].inserts[0];
    assert_eq!(insert.control("Unknown"), Some(111));
    assert_eq!(insert.state, state);
    let line = &insert.controls["sldC"].points;
    assert_eq!(line[0], (Position::Samples(0), -(1 << 30)));
    assert_eq!(line[3], (Position::Samples(far), (1 << 30) - 1));
    let mut tree = Tree::read(&saved).unwrap();
    assert!(unknown(&mut tree) == original);

    // Neither a stepped threshold nor a gliding or partly engaged
    // bypass can replace an existing lane. The original bytes survive.
    for (name, point) in [
        ("threshold", up(0, 0.5, true)),
        ("bypass", up(0, 0., false)),
        ("bypass", up(0, 0.5, true)),
    ] {
        desk.put(&mut tree);
        let plug = &mut desk.track("Mono").inserts[0];
        let points = plug.moves.get_mut(name).unwrap();
        std::sync::Arc::make_mut(points)[0] = point;
        let (after, lost) = desk.save();
        assert_eq!(lost, ["Mono: plug-ins"]);
        assert!(after == saved);
    }
}
