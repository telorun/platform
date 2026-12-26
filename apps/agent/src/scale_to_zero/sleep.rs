//! Whether one environment runs, goes to sleep, sleeps or is started, decided from how it stands. In memory
//! alone but for that it is asleep, which its run record keeps: an agent that comes again finds what sleeps
//! asleep, a start cut short included, and begins every quiet period anew. No Node twin.

use std::cell::RefCell;
use std::time::Duration;

use tokio::time::Instant;

use super::Timing;
use crate::bounds::{FIRST_RESTART, LONGEST_RESTART};

/// How an environment stands, as its driver's step found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// It scales to zero here (`in_force`).
    pub in_force: bool,
    /// A connection can start what serves, by the version's declarations.
    pub wakeable: bool,
    /// It is to run nothing: suspended.
    pub suspended: bool,
    /// Its record says it is asleep.
    pub asleep: bool,
    /// A version is being made to serve.
    pub rolling: bool,
    /// Instances of it are there, whether or not they run.
    pub remains: bool,
    /// The activator took a connection since it was last led away from it.
    pub asked: bool,
}

/// What an environment's step is to make true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// It runs as its item says, and is asleep no more where its record says so.
    Runs,
    /// Nobody uses it: its connections are led to the activator, then its instances are stopped, then its record
    /// says it is asleep.
    Stops,
    /// It runs nothing, whatever is there of it is stopped, and its connections are held. Where one is, it is
    /// started after so long.
    Sleeps(Option<Duration>),
    /// What serves is started for the connections held.
    Starts,
    /// The version being made to serve is what the connections held wait for: no other is started, and what was
    /// is stopped.
    Deploys,
    /// It is suspended: there is no activator, and it sleeps no more.
    Suspended,
}

#[derive(Debug, Default)]
struct State {
    /// Since when nobody was seen to use it, while it may go to sleep; `None` while it may not.
    quiet: Option<Instant>,
    /// It was quiet for long enough.
    stopping: bool,
    /// Since when it is being started for connections.
    starting: Option<Instant>,
    /// Starts that failed in a row, and until when the next waits.
    failures: u32,
    again: Option<Instant>,
}

/// One environment's sleep.
#[derive(Debug)]
pub struct Sleep {
    idle_after: Duration,
    state: RefCell<State>,
}

impl Sleep {
    pub fn new(timing: Timing) -> Self {
        Self { idle_after: timing.idle_after, state: RefCell::default() }
    }

    /// Whose turn it is. The quiet period begins whenever it comes to run and may sleep: after a deployment, a
    /// restart, a resume or a start, when scale to zero comes into force, and when the agent begins.
    pub fn turn(&self, standing: Standing, now: Instant) -> Turn {
        let state = &mut *self.state.borrow_mut();
        let Standing { in_force, wakeable, suspended, asleep, rolling, remains, asked } = standing;
        let may_sleep = in_force && wakeable && !suspended && !rolling && !asleep;
        if !may_sleep {
            (state.quiet, state.stopping) = (None, false);
        }
        if !(asleep && in_force) || suspended || rolling {
            state.starting = None;
        }
        if suspended {
            return Turn::Suspended;
        }
        if asleep && in_force {
            return match (rolling, state.starting) {
                (true, _) => Turn::Deploys,
                (false, Some(_)) => Turn::Starts,
                // What a start cut short left is stopped before another begins.
                (false, None) if remains || !asked => Turn::Sleeps(None),
                (false, None) => match state.again.map(|at| at.saturating_duration_since(now)) {
                    Some(left) if !left.is_zero() => Turn::Sleeps(Some(left)),
                    _ => {
                        state.starting = Some(now);
                        Turn::Starts
                    }
                },
            };
        }
        if may_sleep {
            if state.stopping && asked {
                // Somebody came before it slept.
                (state.quiet, state.stopping) = (Some(now), false);
            }
            state.quiet.get_or_insert(now);
            if state.stopping {
                return Turn::Stops;
            }
        }
        Turn::Runs
    }

    /// Whether anybody has to look whether it is used.
    pub fn watched(&self) -> bool {
        let state = self.state.borrow();
        state.quiet.is_some() && !state.stopping
    }

    /// For how long nobody was seen to use it, by the looks so far; `None` while it may not go to sleep.
    pub fn quiet_for(&self, now: Instant) -> Option<Duration> {
        self.state.borrow().quiet.map(|quiet| now.saturating_duration_since(quiet))
    }

    /// Notes whether it was used since it was looked at last, as whoever looked found it; whether its next turn is
    /// another for it.
    pub fn looked(&self, used: bool, now: Instant) -> bool {
        let state = &mut *self.state.borrow_mut();
        let Some(quiet) = state.quiet else { return false };
        if used {
            state.quiet = Some(now);
            return std::mem::take(&mut state.stopping);
        }
        if state.stopping || now.saturating_duration_since(quiet) < self.idle_after {
            return false;
        }
        state.stopping = true;
        true
    }

    /// How long the start under way has taken; `None` where none is.
    pub fn starting_for(&self, now: Instant) -> Option<Duration> {
        self.state.borrow().starting.map(|since| now.saturating_duration_since(since))
    }

    /// An instance is ready: a start succeeded, or a deployment.
    pub fn started(&self) {
        let state = &mut *self.state.borrow_mut();
        (state.starting, state.failures, state.again) = (None, 0, None);
    }

    /// The start under way failed: the next waits, longer each time.
    pub fn failed(&self, now: Instant) {
        let state = &mut *self.state.borrow_mut();
        let pause = FIRST_RESTART.saturating_mul(1 << state.failures.min(10)).min(LONGEST_RESTART);
        state.starting = None;
        state.failures = state.failures.saturating_add(1);
        state.again = Some(now + pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNS: Standing = Standing {
        in_force: true,
        wakeable: true,
        suspended: false,
        asleep: false,
        rolling: false,
        remains: true,
        asked: false,
    };
    const ASLEEP: Standing = Standing { asleep: true, remains: false, ..RUNS };

    fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn sleep() -> Sleep {
        Sleep::new(Timing::default())
    }

    #[test]
    fn it_stops_600_seconds_after_it_was_last_used_or_came_to_run() {
        let (sleep, began) = (sleep(), Instant::now());
        // Not before it may.
        assert_eq!(sleep.turn(Standing { rolling: true, ..RUNS }, began), Turn::Runs);
        assert!(!sleep.watched() && !sleep.looked(false, began + seconds(6000)));
        let began = began + seconds(6000);
        assert_eq!(sleep.turn(RUNS, began), Turn::Runs);
        assert!(!sleep.looked(false, began + seconds(599)));
        // Used at a look, it begins anew from there.
        assert!(!sleep.looked(true, began + seconds(600)));
        assert!(!sleep.looked(false, began + seconds(1199)));
        assert!(sleep.looked(false, began + seconds(1200)));
        assert_eq!(sleep.turn(RUNS, began + seconds(1200)), Turn::Stops);
        // Somebody who comes before the last instance stopped keeps it running, for another period.
        let came = began + seconds(1205);
        assert_eq!(sleep.turn(Standing { asked: true, ..RUNS }, came), Turn::Runs);
        assert!(!sleep.looked(false, came + seconds(599)) && sleep.looked(false, came + seconds(600)));
    }

    #[test]
    fn every_way_to_come_to_run_begins_the_period_anew() {
        let others = [
            ("a deployment", Standing { rolling: true, ..RUNS }),
            ("a resume", Standing { suspended: true, ..RUNS }),
            ("a start", ASLEEP),
            ("coming into force", Standing { in_force: false, ..RUNS }),
        ];
        for (what, other) in others {
            let (sleep, began) = (sleep(), Instant::now());
            sleep.turn(RUNS, began);
            sleep.turn(other, began + seconds(500));
            sleep.turn(RUNS, began + seconds(501));
            assert!(!sleep.looked(false, began + seconds(1100)), "{what}");
            assert!(sleep.looked(false, began + seconds(1101)), "{what}");
        }
    }

    #[test]
    fn what_nothing_can_start_is_never_stopped() {
        let (sleep, began) = (sleep(), Instant::now());
        let not_wakeable = Standing { wakeable: false, ..RUNS };
        assert_eq!(sleep.turn(not_wakeable, began), Turn::Runs);
        assert!(!sleep.watched() && !sleep.looked(false, began + seconds(100_000)));
    }

    #[test]
    fn a_connection_starts_it_and_a_failed_start_makes_the_next_wait_longer() {
        let (sleep, mut now) = (sleep(), Instant::now());
        assert_eq!(sleep.turn(ASLEEP, now), Turn::Sleeps(None));
        // What a start cut short left goes first.
        assert_eq!(sleep.turn(Standing { asked: true, remains: true, ..ASLEEP }, now), Turn::Sleeps(None));
        let asked = Standing { asked: true, ..ASLEEP };
        for pause in [1, 2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(sleep.turn(asked, now), Turn::Starts);
            // Whatever became of who asked for it, it is finished.
            assert_eq!(sleep.turn(Standing { remains: true, ..ASLEEP }, now), Turn::Starts);
            sleep.failed(now);
            assert_eq!(sleep.turn(ASLEEP, now), Turn::Sleeps(None));
            assert_eq!(sleep.turn(asked, now), Turn::Sleeps(Some(seconds(pause))));
            now += seconds(pause);
        }
        assert_eq!(sleep.turn(asked, now), Turn::Starts);
        sleep.started();
        sleep.turn(RUNS, now);
        assert_eq!(sleep.turn(asked, now), Turn::Starts, "a start that succeeded clears the pause");
    }

    #[test]
    fn a_deployment_takes_the_place_of_a_start_and_leaves_the_pause_as_it_was() {
        let (sleep, now) = (sleep(), Instant::now());
        let asked = Standing { asked: true, ..ASLEEP };
        assert_eq!(sleep.turn(asked, now), Turn::Starts);
        assert_eq!(sleep.turn(Standing { rolling: true, ..asked }, now), Turn::Deploys);
        assert_eq!(sleep.starting_for(now), None);
        // It failed: the next connection starts what serves, at once.
        assert_eq!(sleep.turn(Standing { asked: false, ..asked }, now), Turn::Sleeps(None));
        assert_eq!(sleep.turn(asked, now), Turn::Starts);
    }

    #[test]
    fn a_suspension_and_the_setting_turned_off_end_its_sleep() {
        let (sleep, now) = (sleep(), Instant::now());
        assert_eq!(sleep.turn(Standing { suspended: true, ..ASLEEP }, now), Turn::Suspended);
        assert_eq!(sleep.turn(Standing { in_force: false, ..ASLEEP }, now), Turn::Runs);
    }
}
