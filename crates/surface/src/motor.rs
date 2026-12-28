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
    /// Whether a report only repeats an order or shows the way there.
    /// `travels` is set for motors, which report where they are.
    pub fn echo(&mut self, position: f32, travels: bool, now: Duration) -> bool {
        let same = if travels { NEAR } else { 0.001 };
        let mut echo = false;
        let mut replaced: Option<Duration> = None;
        for (age, order) in self.orders.iter_mut().rev().enumerate() {
            let since = |at: Duration| now.saturating_sub(at);
            let away = (position - order.goal).abs();
            // The newest order is where the control stands, however old it is.
            echo |= away <= same && (age == 0 || since(order.at) < ECHO);
            let active = match replaced {
                None => since(order.at) < TRAVEL,
                Some(at) => since(at) < TURN,
            };
            echo |= travels && active && order.nearest.is_none_or(|n| away <= n + PULL);
            order.nearest = Some(order.nearest.map_or(away, |n| n.min(away)));
            replaced = Some(order.at);
        }
        self.last = Some((position, now));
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
            assert!(m.echo(position, true, ms(at)), "{position}");
        }
        // Sent back while still on the way up.
        m.order(0., ms(6000));
        m.order(1., ms(6100));
        assert!(m.echo(0.6, true, ms(6120)));
        assert!(m.echo(0.5, true, ms(6150)));
        assert!(m.echo(0.8, true, ms(6300)));
    }
    #[test]
    fn a_reversal_is_a_hand_even_when_it_is_slow() {
        let mut m = Motor::default();
        m.held(0., ms(0));
        m.order(1., ms(0));
        assert!(m.echo(0.4, true, ms(100)));
        assert!(!m.echo(0.3, true, ms(150)));
        let mut m = Motor::default();
        m.held(0., ms(0));
        m.order(1., ms(0));
        assert!(m.echo(0.4, true, ms(100)));
        let slow = (1..10).map(|n| m.echo(0.4 - n as f32 * 0.005, true, ms(100 + n)));
        assert!(slow.collect::<Vec<_>>().contains(&false));
    }
    #[test]
    fn late_echoes_of_a_moving_value_are_recognised() {
        let mut m = Motor::default();
        for n in 0..10u8 {
            m.order(f32::from(n) / 10., ms(u64::from(n) * 30));
        }
        assert!(m.echo(0.3, false, ms(400)));
        assert!(!m.echo(0.35, false, ms(400)));
        assert!(!m.echo(0.3, false, ms(2000)));
        for n in 0..10_000 {
            m.order(0.5, ms(400 + n / 100));
        }
        assert!(m.orders.len() <= MOST_ORDERS);
    }
}
