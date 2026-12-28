//! The agent's own calls of an environment: they start one that sleeps and are a use of it, as a connection of
//! somebody else is, though none of them passes its address. No Node twin.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Told of an environment, by its id, that a call begins.
type Begun = Rc<dyn Fn(&str)>;

pub struct Callers {
    begun: Begun,
    environments: RefCell<BTreeMap<String, Calls>>,
}

#[derive(Default)]
struct Calls {
    under_way: usize,
    /// One was under way since it was asked last ([`Callers::used`]).
    since: bool,
}

/// One call, for as long as it is held: from before it can be made until it is over.
pub struct Calling {
    callers: Rc<Callers>,
    environment: String,
}

impl Drop for Calling {
    fn drop(&mut self) {
        if let Some(calls) = self.callers.environments.borrow_mut().get_mut(&self.environment) {
            calls.under_way = calls.under_way.saturating_sub(1);
        }
    }
}

impl Callers {
    pub fn new(begun: impl Fn(&str) + 'static) -> Rc<Self> {
        Rc::new(Self { begun: Rc::new(begun), environments: RefCell::default() })
    }

    pub fn begin(self: &Rc<Self>, environment: &str) -> Calling {
        {
            let mut environments = self.environments.borrow_mut();
            let calls = environments.entry(environment.to_owned()).or_default();
            calls.under_way += 1;
            calls.since = true;
        }
        (self.begun)(environment);
        Calling { callers: Rc::clone(self), environment: environment.to_owned() }
    }

    /// Whether a call is under way, which a sleeping environment is started for.
    pub fn calls(&self, environment: &str) -> bool {
        self.environments.borrow().get(environment).is_some_and(|calls| calls.under_way > 0)
    }

    /// Keeps nothing of an environment that is gone.
    pub fn forget(&self, environment: &str) {
        self.environments.borrow_mut().remove(environment);
    }

    /// Whether a call was under way since this was asked last, however short.
    pub fn used(&self, environment: &str) -> bool {
        let mut environments = self.environments.borrow_mut();
        let Some(calls) = environments.get_mut(environment) else { return false };
        let used = calls.since;
        if calls.under_way == 0 {
            environments.remove(environment);
        }
        used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_a_use_while_it_lasts_and_once_after_it() {
        let callers = Callers::new(|_| {});
        let call = callers.begin("env_a");
        assert!(callers.used("env_a") && callers.used("env_a") && callers.calls("env_a"));
        assert!(!callers.used("env_b"));
        drop(call);
        assert!(!callers.calls("env_a"));
        assert!(callers.used("env_a"));
        assert!(!callers.used("env_a"));
        // One that came and went between two looks counts, too.
        drop(callers.begin("env_a"));
        assert!(callers.used("env_a"));
    }
}
