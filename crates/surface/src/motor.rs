//! Tells a hand from a motor, and a hand from a leftover position.
use crate::Target;
use std::time::Duration;

/// A little over half a step of a seven-bit control.
pub(crate) const NEAR: f32 = 0.6 / 127.;
/// How long an echo of a sent position can take.
const ECHO: Duration = Duration::from_secs(1);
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
    at: Duration,
    /// Closest reported so far. Unknown before the first report.
    nearest: Option<f32>,
}

/// What a control was told, and where it says it is.
#[derive(Clone, Default)]
pub(crate) struct Motor {
    last: Option<(f32, Duration)>,
    orders: Vec<Order>,
}
impl Motor {
    /// Call it for positions that were really sent.
    pub fn order(&mut self, goal: f32, at: Duration) {
        let recent = |o: &Order| at.saturating_sub(o.at) < ECHO;
        self.orders.retain(recent);
        if self.orders.len() == MOST_ORDERS {
            self.orders.remove(0);
        }
        // A motor already on its way can be anywhere until it reports.
        let quiet = |o: &Order| at.saturating_sub(o.at) >= TRAVEL;
        let known = |l: &(f32, Duration)| self.orders.iter().all(|o| quiet(o) || o.at <= l.1);
        let last = self.last.filter(known);
        self.orders.push(Order {
            goal,
            at,
            nearest: last.map(|l| (l.0 - goal).abs()),
        });
    }
    /// Whether a report only repeats an order or shows the way there. `same`
    /// is how exactly the control repeats, and `travels` is set for motors,
    /// which report where they are.
    pub fn echo(&mut self, position: f32, same: f32, travels: bool, now: Duration) -> bool {
        self.last = Some((position, now));
        let since = |at: Duration| now.saturating_sub(at);
        let away = |o: &Order| (position - o.goal).abs();
        let on_way = |o: &Order| o.nearest.is_none_or(|n| away(o) <= n + PULL);
        let Some((order, older)) = self.orders.split_last_mut() else {
            return false;
        };
        if !travels {
            // Echoes of a moving value arrive late. The newest order is where
            // the control stands, however old it is.
            let late = |o: &Order| since(o.at) < ECHO && away(o) <= same;
            return away(order) <= same || older.iter().any(late);
        }
        // A motor needs a moment to turn round, and starts back from there.
        let mut turning = false;
        let mut replaced = order.at;
        for old in older.iter_mut().rev() {
            if since(replaced) < TURN && on_way(old) {
                turning = true;
            }
            old.nearest = Some(old.nearest.map_or(away(old), |n| n.min(away(old))));
            replaced = old.at;
        }
        let echo = turning || away(order) <= same || (since(order.at) < TRAVEL && on_way(order));
        let nearest = order.nearest.filter(|_| !turning);
        order.nearest = Some(nearest.map_or(away(order), |n| n.min(away(order))));
        echo
    }
    /// A hand has it, so earlier orders say nothing any more.
    pub fn held(&mut self, position: f32, now: Duration) {
        self.last = Some((position, now));
        self.orders.clear();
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
            m.order(goal, ms(at));
        }
        for (position, at) in [(0.2, 25), (0.5, 100), (0.9, 200), (1., 300), (1., 5000)] {
            assert!(m.echo(position, NEAR, true, ms(at)), "{position}");
        }
        // Sent back while still on the way up.
        m.order(0., ms(6000));
        m.order(1., ms(6100));
        assert!(m.echo(0.6, NEAR, true, ms(6120)));
        assert!(m.echo(0.5, NEAR, true, ms(6150)));
        assert!(m.echo(0.8, NEAR, true, ms(6300)));
    }
    #[test]
    fn a_reversal_is_a_hand_even_when_it_is_slow() {
        let mut m = Motor::default();
        m.held(0., ms(0));
        m.order(1., ms(0));
        assert!(m.echo(0.4, NEAR, true, ms(100)));
        assert!(!m.echo(0.3, NEAR, true, ms(150)));
        let mut m = Motor::default();
        m.held(0., ms(0));
        m.order(1., ms(0));
        assert!(m.echo(0.4, NEAR, true, ms(100)));
        let slow = (1..10).map(|n| m.echo(0.4 - n as f32 * 0.005, NEAR, true, ms(100 + n)));
        assert!(slow.collect::<Vec<_>>().contains(&false));
    }
    #[test]
    fn a_motor_can_turn_round_past_where_it_was_told_to() {
        let mut m = Motor::default();
        m.held(0., ms(0));
        m.order(1., ms(0));
        assert!(m.echo(0.4, NEAR, true, ms(100)));
        m.order(0., ms(110));
        for (position, at) in [(0.5, 150), (0.6, 180), (0.55, 220), (0.2, 300), (0., 400)] {
            assert!(m.echo(position, NEAR, true, ms(at)), "{position}");
        }
    }
    #[test]
    fn a_pull_back_to_the_last_goal_is_a_hand() {
        let mut m = Motor::default();
        m.order(0.3, ms(0));
        assert!(m.echo(0.3, NEAR, true, ms(300)));
        m.order(1., ms(600));
        assert!(m.echo(0.4, NEAR, true, ms(750)));
        assert!(!m.echo(0.3, NEAR, true, ms(800)));
    }
    #[test]
    fn late_echoes_of_a_moving_value_are_recognised() {
        let mut m = Motor::default();
        for n in 0..10u8 {
            m.order(f32::from(n) / 10., ms(u64::from(n) * 30));
        }
        assert!(m.echo(0.3, 0.001, false, ms(400)));
        assert!(!m.echo(0.35, 0.001, false, ms(400)));
        assert!(!m.echo(0.3, 0.001, false, ms(2000)));
        for n in 0..10_000 {
            m.order(0.5, ms(400 + n / 100));
        }
        assert!(m.orders.len() <= MOST_ORDERS);
    }
}
