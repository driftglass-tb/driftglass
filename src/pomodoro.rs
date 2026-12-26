//! What a timer is counting. Knows nothing about windows, and is told the time.

/// A longer break comes after this many rounds.
pub const ROUNDS: u32 = 4;

/// Milliseconds since 1970, so that timers stay right when the PC sleeps.
pub type Millis = u64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// A plain timer rather than a Pomodoro one.
    Countdown,
    Focus,
    ShortBreak,
    LongBreak,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plan {
    /// Seconds.
    Countdown(u32),
    /// Seconds, and whether each part starts by itself after the last.
    Pomodoro { focus: u32, short: u32, long: u32, auto: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Running { ends_at: Millis },
    Paused { left: Millis },
    /// A plain timer that has finished.
    Done,
}

pub struct Clock {
    plan: Plan,
    phase: Phase,
    round: u32,
    /// How long this part is, including any time that was added.
    length: Millis,
    state: State,
}

impl Plan {
    /// Reads `timer 600` or `pomodoro 1500 300 900 0`.
    pub fn parse(args: &[&str]) -> Option<Self> {
        let seconds = |text: &str| text.parse().ok().filter(|s| (1..=86_400).contains(s));
        match *args {
            ["timer", length] => Some(Self::Countdown(seconds(length)?)),
            ["pomodoro", focus, short, long, auto] => Some(Self::Pomodoro {
                focus: seconds(focus)?,
                short: seconds(short)?,
                long: seconds(long)?,
                auto: auto == "1",
            }),
            _ => None,
        }
    }

    fn length(&self, phase: Phase) -> Millis {
        let seconds = match (*self, phase) {
            (Self::Countdown(seconds), _) => seconds,
            (Self::Pomodoro { short, .. }, Phase::ShortBreak) => short,
            (Self::Pomodoro { long, .. }, Phase::LongBreak) => long,
            (Self::Pomodoro { focus, .. }, _) => focus,
        };
        seconds as Millis * 1000
    }
}

impl Clock {
    /// Starts straight away.
    pub fn new(plan: Plan, now: Millis) -> Self {
        let phase = match plan {
            Plan::Countdown(_) => Phase::Countdown,
            Plan::Pomodoro { .. } => Phase::Focus,
        };
        let length = plan.length(phase);
        Self { plan, phase, round: 1, length, state: State::Running { ends_at: now + length } }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }
    /// From 1 to `ROUNDS`.
    pub fn round(&self) -> u32 {
        self.round
    }
    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    pub fn left(&self, now: Millis) -> Millis {
        match self.state {
            State::Running { ends_at } => ends_at.saturating_sub(now),
            State::Paused { left } => left,
            State::Done => 0,
        }
    }

    pub fn length(&self) -> Millis {
        self.length
    }

    /// From 1 at the start to 0 at the end.
    pub fn part_left(&self, now: Millis) -> f32 {
        self.left(now) as f32 / self.length.max(1) as f32
    }

    /// Call often. True when a part has just finished.
    pub fn tick(&mut self, now: Millis) -> bool {
        if !self.is_running() || self.left(now) > 0 {
            return false;
        }
        match self.plan {
            Plan::Countdown(_) => self.state = State::Done,
            Plan::Pomodoro { auto, .. } => self.advance(auto, now),
        }
        true
    }

    /// Pauses or carries on. Starts a finished timer again.
    pub fn toggle(&mut self, now: Millis) {
        self.state = match self.state {
            State::Running { .. } => State::Paused { left: self.left(now) },
            State::Paused { left } => State::Running { ends_at: now + left },
            State::Done => {
                self.length = self.plan.length(self.phase);
                State::Running { ends_at: now + self.length }
            }
        };
    }

    /// Back to the start of this part.
    pub fn restart(&mut self, now: Millis) {
        self.begin(self.phase, self.is_running(), now);
    }

    /// On to the next part of a Pomodoro. A plain timer gets another minute.
    pub fn skip(&mut self, now: Millis) {
        const MINUTE: Millis = 60_000;
        if let Plan::Pomodoro { .. } = self.plan {
            return self.advance(self.is_running(), now);
        }
        self.state = match self.state {
            State::Running { ends_at } => State::Running { ends_at: ends_at + MINUTE },
            State::Paused { left } => State::Paused { left: left + MINUTE },
            State::Done => State::Running { ends_at: now + MINUTE },
        };
        self.length = self.length.max(self.left(now));
    }

    fn advance(&mut self, run: bool, now: Millis) {
        let next = match self.phase {
            Phase::Focus if self.round >= ROUNDS => Phase::LongBreak,
            Phase::Focus => Phase::ShortBreak,
            Phase::LongBreak => {
                self.round = 1;
                Phase::Focus
            }
            _ => {
                self.round += 1;
                Phase::Focus
            }
        };
        self.begin(next, run, now);
    }

    fn begin(&mut self, phase: Phase, run: bool, now: Millis) {
        self.phase = phase;
        self.length = self.plan.length(phase);
        self.state = if run {
            State::Running { ends_at: now + self.length }
        } else {
            State::Paused { left: self.length }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Millis = 60_000;
    fn pomodoro(auto: &str) -> Clock {
        Clock::new(Plan::parse(&["pomodoro", "1500", "300", "900", auto]).unwrap(), 0)
    }

    #[test]
    fn a_full_cycle_has_a_long_break_after_four_rounds() {
        let (mut clock, mut now) = (pomodoro("1"), 0);
        let mut seen = Vec::new();
        for _ in 0..9 {
            seen.push((clock.phase(), clock.round(), clock.left(now) / MIN));
            now += clock.left(now);
            assert!(clock.tick(now));
        }
        use Phase::*;
        assert_eq!(seen[..3], [(Focus, 1, 25), (ShortBreak, 1, 5), (Focus, 2, 25)]);
        assert_eq!(seen[6..], [(Focus, 4, 25), (LongBreak, 4, 15), (Focus, 1, 25)]);
    }

    #[test]
    fn waits_between_parts_unless_told_otherwise() {
        let mut clock = pomodoro("0");
        assert!(!clock.tick(25 * MIN - 1));
        assert!(clock.tick(25 * MIN));
        assert!(!clock.is_running());
        assert!(!clock.tick(500 * MIN), "only reported once");
        clock.toggle(500 * MIN);
        assert_eq!(clock.left(501 * MIN), 4 * MIN);
    }

    #[test]
    fn pausing_keeps_the_time_left() {
        let mut clock = pomodoro("0");
        clock.toggle(10 * MIN);
        assert_eq!(clock.left(99 * MIN), 15 * MIN);
        clock.toggle(100 * MIN);
        assert_eq!(clock.left(101 * MIN), 14 * MIN);
        clock.restart(101 * MIN);
        assert_eq!(clock.left(101 * MIN), 25 * MIN);
    }

    #[test]
    fn plain_timers_finish_and_can_be_extended() {
        let mut clock = Clock::new(Plan::parse(&["timer", "600"]).unwrap(), 0);
        clock.skip(0);
        assert_eq!((clock.left(0), clock.part_left(0)), (11 * MIN, 1.0));
        assert!(clock.tick(11 * MIN) && clock.is_done());
        clock.toggle(20 * MIN);
        assert_eq!(clock.left(20 * MIN), 10 * MIN);
    }

    #[test]
    fn rejects_nonsense() {
        for args in [&["timer", "0"][..], &["timer", "x"], &["timer"], &["pomodoro", "25"]] {
            assert_eq!(Plan::parse(args), None);
        }
    }
}
