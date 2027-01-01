//! The Timeline selection beside the Edit selection.
use super::*;
use linking::Ends;

#[test]
fn what_plays_and_what_is_edited_go_their_own_ways() -> Result<()> {
    let mut desk = Desk::new()?;
    let span = |range: Range<u64>| tools::Span::over(0..=0, &range);
    desk.studio.mark(span(24_000..30_000))?;
    desk.studio.turn_link();
    assert_eq!(desk.studio.rolled(), 24_000..30_000);
    // Edits and where they are made leave the Timeline alone.
    desk.studio.mark(span(6_000..9_000))?;
    desk.studio.run(Action::Copy(false))?;
    desk.studio.picked();
    desk.studio.span = None;
    desk.studio.paste_target = Some(0);
    desk.studio.run(Action::Place(36_000))?;
    desk.studio.run(Action::Paste)?;
    assert_eq!(desk.studio.time_range(), Some(36_000..39_000));
    assert_eq!(desk.studio.place().1, Some(24_000..30_000));
    assert_eq!(
        (desk.studio.cursor, desk.studio.insertion()),
        (24_000, 36_000)
    );
    // Play goes by the Timeline selection, and the other one plays when it is asked for.
    desk.studio.preferences.follows = false;
    let played = |desk: &mut Desk| {
        let mut all = vec![];
        for _ in 0..200 {
            desk.step(1);
            if desk.studio.playback.is_some() {
                all.push(desk.studio.cursor);
            }
        }
        (all.iter().min().copied(), all.iter().max().copied())
    };
    desk.studio.run(Action::Play)?;
    let (from, to) = played(&mut desk);
    assert!(from >= Some(24_000) && to > Some(26_000) && to <= Some(30_000));
    desk.studio.play_edit();
    let (from, to) = played(&mut desk);
    assert!(from >= Some(36_000) && to > Some(37_000) && to <= Some(39_000));
    assert_eq!(desk.studio.cursor, 24_000, "{}", desk.studio.status);
    assert_eq!(desk.studio.rolled(), 24_000..30_000);
    // One end, and then both.
    desk.studio.time_to_edit(Ends::End);
    assert_eq!(desk.studio.rolled(), 24_000..39_000);
    desk.studio.edit_to_time(Ends::Both);
    assert_eq!(desk.studio.time_range(), Some(24_000..39_000));
    // Linked again, the Edit selection is the one for both.
    desk.studio.mark(span(12_000..15_000))?;
    desk.studio.turn_link();
    assert_eq!(desk.studio.rolled(), 12_000..15_000);
    assert_eq!(
        (desk.studio.cursor, desk.studio.insertion()),
        (12_000, 12_000)
    );
    // It plays no more than that and records nothing, whatever the transport would do.
    desk.studio.cycle.recall(Some(30_000..40_000));
    desk.studio.cycle.enabled = false;
    desk.studio.tape.ready = true;
    desk.studio.play_edit();
    assert!(desk.studio.tape.live.is_none());
    let (from, to) = played(&mut desk);
    assert!(
        from >= Some(12_000) && to <= Some(15_000),
        "{from:?} {to:?}"
    );
    Ok(())
}
