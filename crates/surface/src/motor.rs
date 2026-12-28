//! Tells a hand from a motor, and a hand from a leftover position.
use crate::Target;
use std::time::Duration;

/// A little over half a step of a seven-bit control.
pub(crate) const NEAR: f32 = 0.6 / 127.;
/// How long an echo of a sent position can take.
const ECHO: Duration = Duration::from_millis(300);
/// How long a motor takes from end to end.
const TRAVEL: Duration = Duration::from_millis(500);
/// How long a motor follows an order after the next one was sent.
const TURN: Duration = Duration::from_millis(100);
/// A fader this much further from where it was sent is in a hand.
const PULL: f32 = 0.02;
const MOST_ORDERS: usize = 64;

#[derive(Clone, Copy)]
struct Order {
    goal: f32,
    /// How much a repetition can differ.
    same: f32,
    at: Duration,
    /// Where it can be on the way, the goal included. Unknown before the first
    /// report.
    way: Option<(f32, f32)>,
}

/// What a control was told, and where it says it is.
#[derive(Clone, Default)]
pub(crate) struct Motor {
    /// Where it can be: from the last report to every goal since. Unknown
    /// before the first report.
    range: Option<(f32, f32)>,
    orders: Vec<Order>,
    /// A hand has moved it since the last order.
    moved: bool,
}
fn wider((low, high): (f32, f32), to: f32) -> (f32, f32) {
    (low.min(to), high.max(to))
}
impl Motor {
    /// Call it for positions that were really sent.
    pub fn order(&mut self, (goal, same): (f32, f32), at: Duration) {
        self.moved = false;
        let recent = |o: &Order| at.saturating_sub(o.at) < TRAVEL;
        self.orders.retain(recent);
        if self.orders.len() == MOST_ORDERS {
            self.orders.remove(0);
        }
        self.range = self.range.map(|r| wider(r, goal));
        self.orders.push(Order {
            goal,
            same,
            at,
            way: self.range,
        });
    }
    /// Whether a report only repeats an order or shows the way there.
    /// `travels` is set for motors, which report where they are.
    pub fn echo(&mut self, position: f32, travels: bool, now: Duration) -> bool {
        self.range = Some((position, position));
        let since = |at: Duration| now.saturating_sub(at);
        let away = |o: &Order| (position - o.goal).abs();
        let on_way = |o: &Order| {
            let inside = |(low, high)| (low - PULL..=high + PULL).contains(&position);
            o.way.is_none_or(inside)
        };
        // It only comes closer, however far it drifts within PULL.
        let rest = |o: &Order| {
            let at = o
                .way
                .map_or(position, |(low, high)| position.clamp(low, high));
            Some(wider((at, at), o.goal))
        };
        let moved = self.moved;
        let Some((order, older)) = self.orders.split_last_mut() else {
            return false;
        };
        // The control stands where the newest order put it, however old that
        // is, until a hand moves it.
        let stands = away(order) <= order.same && (!moved || since(order.at) < ECHO);
        if !travels {
            // Echoes of a moving value arrive late.
            let late = |o: &Order| since(o.at) < ECHO && away(o) <= o.same;
            return stands || older.iter().any(late);
        }
        // A motor that had not arrived needs a moment to turn round. While it
        // may still head for an older goal, every later order starts from
        // anywhere on that way.
        let mut turning = false;
        let mut ahead = (position, position);
        for i in 0..older.len() {
            let replaced = older.get(i + 1).map_or(order.at, |next| next.at);
            let old = &mut older[i];
            let near = |(low, high): (f32, f32)| old.goal - low <= PULL && high - old.goal <= PULL;
            let arrived = old.way.is_some_and(near);
            let heading = since(replaced) < TURN && !arrived && on_way(old);
            let way = wider(ahead, old.goal);
            old.way = if turning { Some(way) } else { rest(old) };
            if heading {
                turning = true;
                ahead = way;
            }
        }
        let echo = turning || stands || (since(order.at) < TRAVEL && on_way(order));
        ahead = wider(ahead, order.goal);
        order.way = if turning { Some(ahead) } else { rest(order) };
        self.range = Some(ahead);
        echo
    }
    /// A hand moved it. A motor's earlier orders say nothing any more.
    pub fn hand(&mut self, position: f32, travels: bool) {
        self.range = Some((position, position));
        self.moved = true;
        if travels {
            self.orders.clear();
        }
    }
}

/// Soft takeover. A control without a motor waits until it meets the value.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pickup {
    last: Option<f32>,
    caught: Option<Target>,
}
impl Pickup {
    pub fn accept(&mut self, on: Target, at: f32, goal: f32) -> bool {
        let met = self.caught == Some(on)
            || (at - goal).abs() <= 2. * NEAR
            || self.last.is_some_and(|l| (l - goal) * (at - goal) <= 0.);
        self.last = Some(at);
        self.caught = met.then_some(on);
        met
    }
    /// Lets go when the value is no longer where the control left it. The
    /// session has applied every accepted move by now.
    pub fn review(&mut self, on: Option<Target>, goal: f32) {
        let there = self.last.is_some_and(|l| (l - goal).abs() <= 2. * NEAR);
        self.caught = self.caught.filter(|c| there && Some(*c) == on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    #[test]
    fn travel_from_overlapping_orders_is_not_a_hand() {
        let mut m = Motor::default();
        for (goal, at) in [(0., 0), (0.6, 10), (1., 20)] {
            m.order((goal, NEAR), ms(at));
        }
        for (position, at) in [(0.2, 25), (0.5, 100), (0.9, 200), (1., 300), (1., 5000)] {
            assert!(m.echo(position, true, ms(at)), "{position}");
        }
        // Sent back while still on the way up.
        m.order((0., NEAR), ms(6000));
        m.order((1., NEAR), ms(6100));
        assert!(m.echo(0.6, true, ms(6120)));
        assert!(m.echo(0.5, true, ms(6150)));
        assert!(m.echo(0.8, true, ms(6300)));
    }
    #[test]
    fn a_reversal_is_a_hand_even_when_it_is_slow() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((1., NEAR), ms(0));
        assert!(m.echo(0.4, true, ms(100)));
        assert!(!m.echo(0.3, true, ms(150)));
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((1., NEAR), ms(0));
        assert!(m.echo(0.4, true, ms(100)));
        let slow = (1..10).map(|n| m.echo(0.4 - n as f32 * 0.005, true, ms(100 + n)));
        assert!(slow.collect::<Vec<_>>().contains(&false));
    }
    #[test]
    fn a_motor_can_turn_round_past_where_it_was_told_to() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((1., NEAR), ms(0));
        assert!(m.echo(0.4, true, ms(100)));
        m.order((0., NEAR), ms(110));
        for (position, at) in [(0.5, 150), (0.6, 180), (0.55, 220), (0.2, 300), (0., 400)] {
            assert!(m.echo(position, true, ms(at)), "{position}");
        }
    }
    #[test]
    fn an_order_without_reports_is_not_forgotten_on_the_way() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((1., NEAR), ms(1000));
        m.order((0., NEAR), ms(1350));
        assert!(m.echo(0.7, true, ms(1360)));
        assert!(m.echo(0.3, true, ms(1600)));
        // Nor when only a part of its way was reported.
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((1., NEAR), ms(1000));
        assert!(m.echo(0.2, true, ms(1100)));
        m.order((0., NEAR), ms(1510));
        assert!(m.echo(0.7, true, ms(1550)));
        assert!(!m.echo(0.8, true, ms(1600)), "now it is a hand");
        // Also when the first order is long done.
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((1., NEAR), ms(1000));
        m.order((0., NEAR), ms(1510));
        assert!(m.echo(0.7, true, ms(1550)));
    }
    #[test]
    fn every_goal_not_turned_from_explains_the_way() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((0.8, NEAR), ms(1000));
        assert!(m.echo(0.4, true, ms(1100)));
        m.order((0.1, NEAR), ms(1110));
        m.order((0., NEAR), ms(1120));
        assert!(m.echo(0.45, true, ms(1130)));
        m.order((0.05, NEAR), ms(1140));
        assert!(m.echo(0.55, true, ms(1230)));
    }
    #[test]
    fn a_motor_that_turned_late_is_no_hand() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((0.8, NEAR), ms(1000));
        assert!(m.echo(0.4, true, ms(1100)));
        m.order((0., NEAR), ms(1110));
        assert!(m.echo(0.45, true, ms(1130)));
        assert!(m.echo(0.5, true, ms(1230)));
        assert!(m.echo(0.3, true, ms(1260)));
        assert!(!m.echo(0.4, true, ms(1290)));
    }
    #[test]
    fn a_pull_past_the_newest_goal_is_a_hand() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((0.8, NEAR), ms(1000));
        assert!(m.echo(0.4, true, ms(1100)));
        m.order((0.6, NEAR), ms(1110));
        m.order((0.5, NEAR), ms(1120));
        assert!(m.echo(0.45, true, ms(1130)));
        m.order((0.46, NEAR), ms(1140));
        assert!(!m.echo(0.25, true, ms(1260)));
    }
    #[test]
    fn a_goal_passed_on_the_way_to_an_older_one_is_not_reached() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((0.8, NEAR), ms(1000));
        assert!(m.echo(0.4, true, ms(1100)));
        m.order((0.5, NEAR), ms(1110));
        m.order((0.9, NEAR), ms(1150));
        assert!(m.echo(0.45, true, ms(1155)));
        assert!(m.echo(0.54, true, ms(1215)));
        assert!(m.echo(0.5, true, ms(1240)));
    }
    #[test]
    fn a_pull_away_from_two_goals_ahead_is_a_hand() {
        let mut m = Motor::default();
        m.hand(0., true);
        m.order((0.8, NEAR), ms(1000));
        assert!(m.echo(0.4, true, ms(1100)));
        m.order((1., NEAR), ms(1110));
        assert!(!m.echo(0.3, true, ms(1150)));
    }
    #[test]
    fn a_pull_back_to_the_last_goal_is_a_hand() {
        let mut m = Motor::default();
        m.order((0.3, NEAR), ms(0));
        assert!(m.echo(0.3, true, ms(300)));
        for (at, pull) in [(600, 800), (2000, 2050)] {
            m.order((1., NEAR), ms(at));
            assert!(m.echo(0.4, true, ms(at + 30)));
            assert!(!m.echo(0.3, true, ms(pull)));
            m.hand(0.3, true);
            m.order((0.3, NEAR), ms(at + 500));
            assert!(m.echo(0.3, true, ms(at + 600)));
        }
    }
    #[test]
    fn late_echoes_of_a_moving_value_are_recognised() {
        let mut m = Motor::default();
        for n in 0..10u8 {
            m.order((f32::from(n) / 10., NEAR), ms(u64::from(n) * 30));
        }
        assert!(m.echo(0.3, false, ms(300)));
        assert!(!m.echo(0.35, false, ms(300)));
        assert!(!m.echo(0.3, false, ms(2000)));
        // A knob brought back to where it was sent long ago is a hand.
        m.hand(0.8, false);
        assert!(!m.echo(0.9, false, ms(2100)));
        for n in 0..10_000 {
            m.order((0.5, NEAR), ms(2100 + n / 100));
        }
        assert!(m.orders.len() <= MOST_ORDERS);
    }
}
