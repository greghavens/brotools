//! Playback from a marker of its own.
use super::*;

#[test]
fn dynamic_selection_jump_is_optional() -> Result<()> {
    for jump in [false, true] {
        let mut desk = Desk::new()?;
        desk.studio.span = Some(tools::Span::over(0..=0, &(24000..36000)));
        desk.studio.cursor = 24000;
        desk.studio.preferences.stays = true;
        desk.studio.preferences.jump = jump;
        desk.studio.turn_dynamic();
        desk.studio.run(Action::Play)?;
        desk.step(3);
        desk.studio.set_time(2000..14000, false);
        desk.poll();
        desk.step(3);
        assert_eq!(desk.studio.cycle.active(), Some(2000..14000));
        assert_eq!(desk.studio.dynamic.at, 24000);
        let at = desk.studio.cursor;
        assert!(
            if jump {
                (2000..14000).contains(&at)
            } else {
                at >= 24000
            },
            "{jump}: {at}"
        );
        desk.studio.run(Action::Stop)?;
    }
    Ok(())
}
#[test]
fn playback_starts_from_its_own_marker_and_the_insertion_stays() -> Result<()> {
    let mut desk = Desk::new()?;
    desk.studio.span = Some(tools::Span::over(0..=0, &(24_000..36_000)));
    desk.studio.cursor = 24_000;
    desk.studio.preferences.stays = true;
    desk.studio.turn_dynamic();
    assert_eq!(desk.studio.cycle.active(), Some(24_000..36_000));
    desk.studio.run(Action::Seek(12_000))?;
    assert_eq!(
        (desk.studio.dynamic.at, desk.studio.cursor),
        (12_000, 24_000)
    );
    // From there into the loop, which it does not leave.
    desk.studio.run(Action::Play)?;
    let mut seen = vec![];
    let mut played = |desk: &mut Desk, blocks: usize| {
        seen.clear();
        for _ in 0..blocks {
            desk.step(1);
            seen.push(desk.studio.cursor);
        }
        seen.clone()
    };
    let all = played(&mut desk, 200);
    assert!(all[0] >= 12_000 && all[0] < 14_000, "{all:?}");
    assert!(all.iter().all(|at| *at <= 36_000));
    let turned = all.windows(2).filter(|w| w[1] < w[0]).count();
    assert!(turned > 0, "{all:?}");
    // The insertion goes elsewhere, and playback goes on.
    let before = desk.studio.cursor;
    desk.studio.place_time(5_000)?;
    let all = played(&mut desk, 1);
    assert!(all[0].abs_diff(before) < 12_000 && all[0] >= 24_000);
    // The marker takes it along, also to where the loop is over.
    desk.studio.run(Action::Seek(40_000))?;
    let all = played(&mut desk, 5);
    assert!(
        all.iter().all(|at| (40_000..48_000).contains(at)),
        "{all:?}"
    );
    desk.studio.run(Action::Stop)?;
    assert_eq!(
        (desk.studio.dynamic.at, desk.studio.cursor),
        (40_000, 5_000)
    );
    // With Insertion Follows Playback both are where it stops.
    desk.studio.preferences.follows = true;
    desk.studio.run(Action::Play)?;
    played(&mut desk, 5);
    desk.studio.run(Action::Stop)?;
    desk.step(20);
    let at = desk.studio.cursor;
    assert!(at > 40_000 && desk.studio.dynamic.at == at);
    // A new selection takes the marker along, if that is wanted.
    desk.studio.preferences.stays = false;
    desk.studio.set_time(6_000..18_000, false);
    desk.poll();
    assert_eq!(desk.studio.dynamic.at, 6_000);
    assert_eq!(desk.studio.cycle.active(), Some(6_000..18_000));
    Ok(())
}
