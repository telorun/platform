//! What of the machine's packets this agent decides: where each environment's one address leads, and what no
//! instance may reach. One owner of all of it, over a port that puts it in force. No Node twin.
//!
//! A service address is the machine's own programs' alone: it is on no interface and is translated where the
//! machine sends, so what an instance or another machine sends there leads nowhere.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::rc::Rc;

use tokio::sync::Mutex;

use super::instances::Closed;
use crate::Work;

/// One environment's address, for its life, and where each port of it leads now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub address: Ipv4Addr,
    /// A port that leads nowhere refuses. An endpoint on the machine's loopback is the agent's own activator's,
    /// which nothing else of the machine reaches but through this address.
    pub ports: BTreeMap<u16, Vec<SocketAddrV4>>,
}

/// How many connections each port of a service address took, by the address and the port, since where it leads was
/// put in force; a port of which that cannot be read is left out.
pub type Opened = BTreeMap<(Ipv4Addr, u16), u64>;

/// All of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filtered {
    pub closed: Closed,
    /// By their environments.
    pub services: BTreeMap<String, Service>,
}

/// What an implementation promises: each change is in force at once and whole, for connections opened from
/// then on; one that is open keeps where it leads. A failure changes nothing.
pub trait PacketFilter {
    fn put<'a>(&'a self, filtered: &'a Filtered) -> Work<'a, Result<(), String>>;

    /// Puts one service in place of another, and touches nothing else.
    fn switch<'a>(&'a self, before: Option<&'a Service>, after: Option<&'a Service>) -> Work<'a, Result<(), String>>;

    /// Whether exactly this is in force.
    fn holds<'a>(&'a self, filtered: &'a Filtered) -> Work<'a, Result<bool, String>>;

    /// Resolves once somebody else changed it.
    fn touched(&self) -> Work<'_, Result<(), String>>;

    fn remove(&self) -> Work<'_, Result<(), String>>;

    /// What each port of these took. Reading it changes nothing, and what moved is never another table.
    fn opened<'a>(&'a self, services: &'a [Service]) -> Work<'a, Result<Opened, String>>;

    /// Which of these addresses have a connection that is open, or was asked for and led on: one that ended,
    /// whichever way, is none, nor is one from where the address leads nowhere.
    fn connected<'a>(&'a self, addresses: &'a BTreeSet<Ipv4Addr>) -> Work<'a, Result<BTreeSet<Ipv4Addr>, String>>;
}

/// None at all: a test that has no right to the machine's network, and a host that has no packet filter to program
/// (a machine where only this program's own children listen).
pub struct Unfiltered;

impl PacketFilter for Unfiltered {
    fn put<'a>(&'a self, _: &'a Filtered) -> Work<'a, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn switch<'a>(&'a self, _: Option<&'a Service>, _: Option<&'a Service>) -> Work<'a, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn holds<'a>(&'a self, _: &'a Filtered) -> Work<'a, Result<bool, String>> {
        Box::pin(std::future::ready(Ok(true)))
    }

    fn touched(&self) -> Work<'_, Result<(), String>> {
        Box::pin(std::future::pending())
    }

    fn remove(&self) -> Work<'_, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn opened<'a>(&'a self, _: &'a [Service]) -> Work<'a, Result<Opened, String>> {
        Box::pin(std::future::ready(Ok(Opened::new())))
    }

    fn connected<'a>(&'a self, _: &'a BTreeSet<Ipv4Addr>) -> Work<'a, Result<BTreeSet<Ipv4Addr>, String>> {
        Box::pin(std::future::ready(Ok(BTreeSet::new())))
    }
}

/// What is known of the connections one environment's address took.
#[derive(Debug, Default)]
struct Taken {
    /// What each port's counter showed last, which one that is written anew begins at 0.
    counted: BTreeMap<u16, u64>,
    /// One was opened since it was asked last ([`Filtering::used`]), or may have been: a counter that was known
    /// could not be read before it was written over.
    since: bool,
}

impl Taken {
    /// Takes what the counters show now; `false` where one of a port cannot be read.
    fn note(&mut self, service: &Service, opened: &Opened) -> bool {
        let mut read = true;
        for port in service.ports.keys() {
            let now = opened.get(&(service.address, *port)).copied();
            let before = match now {
                Some(now) => self.counted.insert(*port, now),
                None => self.counted.remove(port),
            };
            read &= now.is_some();
            self.since |= before.is_some() && before != now;
        }
        read
    }

    /// Of `service`, the ports `anew` says so of were written: their counters begin again, and those of ports that
    /// are gone are forgotten.
    fn written(&mut self, service: &Service, anew: impl Fn(u16) -> bool) {
        self.counted.retain(|port, _| service.ports.contains_key(port));
        for port in service.ports.keys().filter(|port| anew(**port)) {
            self.counted.insert(*port, 0);
        }
    }
}

/// Since when, in milliseconds since the epoch, each port of an environment's address has led to each endpoint.
type LedSince = BTreeMap<String, BTreeMap<(u16, SocketAddrV4), i64>>;

/// The one owner.
pub struct Filtering {
    filter: Rc<dyn PacketFilter>,
    wanted: RefCell<Filtered>,
    /// What is wanted was put in force, and nobody else was heard of since.
    in_force: Cell<bool>,
    /// Since when each endpoint has been in force without a break, as this program confirmed it: from the first
    /// time after its start that it found or put it so.
    led_since: RefCell<LedSince>,
    /// By their environments.
    taken: RefCell<BTreeMap<String, Taken>>,
    /// One change at a time, and no reading of the counters beside one.
    turn: Mutex<()>,
}

impl Filtering {
    pub fn new(filter: Rc<dyn PacketFilter>) -> Self {
        Self {
            filter,
            wanted: RefCell::default(),
            in_force: Cell::new(false),
            led_since: RefCell::default(),
            taken: RefCell::default(),
            turn: Mutex::default(),
        }
    }

    /// Since when the port `port` of the environment's address has led to `endpoint` in force, without a break.
    pub fn led_since(&self, environment_id: &str, port: u16, endpoint: SocketAddrV4) -> Option<i64> {
        self.led_since.borrow().get(environment_id)?.get(&(port, endpoint)).copied()
    }

    /// Notes that what is wanted of `environment_id`, or of all where `None`, is in force now; `anew` where it was
    /// put in place whole, so that nothing of it was in force without a break.
    fn confirmed(&self, environment_id: Option<&str>, anew: bool) {
        let at = crate::instants::now();
        let wanted = self.wanted.borrow();
        let mut led_since = self.led_since.borrow_mut();
        if environment_id.is_none() {
            led_since.retain(|id, _| wanted.services.contains_key(id));
        }
        for (id, service) in &wanted.services {
            if environment_id.is_some_and(|only| only != id) {
                continue;
            }
            let before = match anew {
                true => BTreeMap::new(),
                false => led_since.remove(id).unwrap_or_default(),
            };
            let endpoints = service.ports.iter().flat_map(|(port, to)| to.iter().map(move |to| (*port, *to)));
            let led: BTreeMap<_, _> =
                endpoints.map(|endpoint| (endpoint, before.get(&endpoint).copied().unwrap_or(at))).collect();
            led_since.insert(id.clone(), led);
        }
        if let Some(id) = environment_id.filter(|id| !wanted.services.contains_key(*id)) {
            led_since.remove(id);
        }
    }

    /// What is to be in force from the first [`Self::close`] on.
    pub fn resume(&self, environment_id: &str, service: Service) {
        self.wanted.borrow_mut().services.insert(environment_id.to_owned(), service);
    }

    /// Closes what is to be closed, and puts in force whatever is not.
    pub async fn close(&self, closed: Closed) -> Result<(), String> {
        let _turn = self.turn.lock().await;
        self.wanted.borrow_mut().closed = closed;
        self.make_true().await
    }

    /// Puts in force what somebody else undid.
    pub async fn restore(&self) -> Result<(), String> {
        let _turn = self.turn.lock().await;
        self.make_true().await
    }

    async fn make_true(&self) -> Result<(), String> {
        let wanted = self.wanted.borrow().clone();
        self.in_force.set(false);
        if !self.knows_closed() {
            // What an earlier run closed stays closed.
            return Err("what is to be closed is not known yet".to_owned());
        }
        let anew = !self.filter.holds(&wanted).await?;
        if anew {
            // Every counter goes with the table: what each showed is read first.
            self.read_counters(&wanted.services).await;
            self.filter.put(&wanted).await?;
            let mut taken = self.taken.borrow_mut();
            taken.retain(|id, _| wanted.services.contains_key(id));
            for (id, service) in &wanted.services {
                taken.entry(id.clone()).or_default().written(service, |_| true);
            }
        } else {
            let unknown = |id: &String| !self.taken.borrow().contains_key(id);
            let first: BTreeMap<_, _> =
                wanted.services.iter().filter(|(id, _)| unknown(id)).map(|(id, of)| (id.clone(), of.clone())).collect();
            // As an earlier run of the agent left them: where its first look begins.
            self.read_counters(&first).await;
        }
        self.in_force.set(true);
        self.confirmed(None, anew);
        Ok(())
    }

    /// Takes what the counters of these show now; those of one that cannot be read are taken to have moved.
    async fn read_counters(&self, services: &BTreeMap<String, Service>) {
        if services.is_empty() {
            return;
        }
        let of: Vec<Service> = services.values().cloned().collect();
        let opened = self.filter.opened(&of).await.unwrap_or_else(|why| {
            tracing::warn!(why, "how many connections applications took cannot be read");
            Opened::new()
        });
        let mut taken = self.taken.borrow_mut();
        for (id, service) in services {
            taken.entry(id.clone()).or_default().note(service, &opened);
        }
    }

    /// Which of these environments were used: whose address has a connection open now, or took one since this was
    /// asked last, however short. One of which that cannot be told is taken to have been. An environment that has
    /// no address was not.
    pub async fn used(&self, environments: &[String]) -> Result<BTreeSet<String>, String> {
        let _turn = self.turn.lock().await;
        let services: Vec<(String, Service)> = {
            let wanted = self.wanted.borrow();
            environments.iter().filter_map(|id| Some((id.clone(), wanted.services.get(id)?.clone()))).collect()
        };
        if services.is_empty() {
            return Ok(BTreeSet::new());
        }
        let of: Vec<Service> = services.iter().map(|(_, service)| service.clone()).collect();
        let opened = self.filter.opened(&of).await?;
        let connected = self.filter.connected(&of.iter().map(|service| service.address).collect()).await?;
        let mut taken = self.taken.borrow_mut();
        let used = services.into_iter().filter(|(id, service)| {
            let taken = taken.entry(id.clone()).or_default();
            let read = taken.note(service, &opened);
            std::mem::take(&mut taken.since) || !read || connected.contains(&service.address)
        });
        Ok(used.map(|(id, _)| id).collect())
    }

    /// Whether what is to be closed is known: nothing is put in force before.
    pub fn knows_closed(&self) -> bool {
        self.wanted.borrow().closed.pool.is_some()
    }

    /// Whether the environment's address leads there already.
    pub fn leads(&self, environment_id: &str, service: Option<&Service>) -> bool {
        (self.in_force.get() || service.is_none()) && self.wanted.borrow().services.get(environment_id) == service
    }

    /// Has the environment's address lead there, and answers once it does.
    pub async fn lead(&self, environment_id: &str, service: Option<Service>) -> Result<(), String> {
        let _turn = self.turn.lock().await;
        let before = {
            let services = &mut self.wanted.borrow_mut().services;
            match service.clone() {
                Some(service) => services.insert(environment_id.to_owned(), service),
                None => services.remove(environment_id),
            }
        };
        if self.in_force.get() {
            if before == service {
                return Ok(());
            }
            // The counters of the ports it writes go with where they led: what each showed is read first.
            let written = before.clone().map(|before| (environment_id.to_owned(), before));
            self.read_counters(&written.into_iter().collect()).await;
            match self.filter.switch(before.as_ref(), service.as_ref()).await {
                Ok(()) => {
                    match &service {
                        Some(service) => {
                            let led = |port: u16| before.as_ref().and_then(|before| before.ports.get(&port));
                            let anew = |port: u16| led(port) != service.ports.get(&port);
                            self.taken.borrow_mut().entry(environment_id.to_owned()).or_default().written(service, anew);
                        }
                        None => drop(self.taken.borrow_mut().remove(environment_id)),
                    }
                    self.confirmed(Some(environment_id), false);
                    return Ok(());
                }
                // It was not as it was left: all of it is put in place.
                Err(why) => tracing::warn!(why, "the packet filter is not as it was left"),
            }
        }
        self.make_true().await
    }

    pub async fn touched(&self) -> Result<(), String> {
        self.filter.touched().await
    }

    pub async fn remove(&self) -> Result<(), String> {
        let _turn = self.turn.lock().await;
        self.in_force.set(false);
        self.led_since.borrow_mut().clear();
        self.taken.borrow_mut().clear();
        self.filter.remove().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "env_a";

    /// A kernel's, whose counters go with the chains they are in.
    #[derive(Default)]
    struct Kernel {
        filtered: RefCell<Option<Filtered>>,
        opened: RefCell<Opened>,
        open: Cell<bool>,
        unreadable: Cell<bool>,
    }

    impl Kernel {
        fn connect(&self, service: &Service) {
            *self.opened.borrow_mut().entry((service.address, 80)).or_default() += 1;
        }
    }

    impl PacketFilter for Kernel {
        fn put<'a>(&'a self, filtered: &'a Filtered) -> Work<'a, Result<(), String>> {
            self.filtered.replace(Some(filtered.clone()));
            self.opened.borrow_mut().clear();
            Box::pin(std::future::ready(Ok(())))
        }

        fn switch<'a>(&'a self, _: Option<&'a Service>, after: Option<&'a Service>) -> Work<'a, Result<(), String>> {
            if let (Some(filtered), Some(after)) = (self.filtered.borrow_mut().as_mut(), after) {
                filtered.services.insert(APP.to_owned(), after.clone());
            }
            self.opened.borrow_mut().clear();
            Box::pin(std::future::ready(Ok(())))
        }

        fn holds<'a>(&'a self, filtered: &'a Filtered) -> Work<'a, Result<bool, String>> {
            Box::pin(std::future::ready(Ok(self.filtered.borrow().as_ref() == Some(filtered))))
        }

        fn touched(&self) -> Work<'_, Result<(), String>> {
            Box::pin(std::future::pending())
        }

        fn remove(&self) -> Work<'_, Result<(), String>> {
            Box::pin(std::future::ready(Ok(())))
        }

        fn opened<'a>(&'a self, services: &'a [Service]) -> Work<'a, Result<Opened, String>> {
            let opened = self.opened.borrow();
            let read = services.iter().map(|of| ((of.address, 80), opened.get(&(of.address, 80)).copied().unwrap_or(0)));
            let read = if self.unreadable.get() { Opened::new() } else { read.collect() };
            Box::pin(std::future::ready(Ok(read)))
        }

        fn connected<'a>(&'a self, of: &'a BTreeSet<Ipv4Addr>) -> Work<'a, Result<BTreeSet<Ipv4Addr>, String>> {
            Box::pin(std::future::ready(Ok(if self.open.get() { of.clone() } else { BTreeSet::new() })))
        }
    }

    fn service(to: &str) -> Service {
        Service { address: Ipv4Addr::new(10, 214, 0, 30), ports: BTreeMap::from([(80, vec![to.parse().unwrap()])]) }
    }

    /// What is closed, with a network that came or went.
    fn closed(port: u16) -> Closed {
        Closed { pool: Some("10.214.0.0/16".parse().unwrap()), ports: vec![port], ..Closed::default() }
    }

    async fn used(filtering: &Filtering) -> bool {
        !filtering.used(&[APP.to_owned()]).await.unwrap().is_empty()
    }

    #[tokio::test]
    async fn an_address_is_used_where_one_was_opened_since_whoever_wrote_its_counter_over_meanwhile() {
        let kernel = Rc::new(Kernel::default());
        let of_an_agent = || Filtering::new(Rc::clone(&kernel) as Rc<dyn PacketFilter>);
        let (one, two) = (service("10.214.0.2:80"), service("10.214.0.3:80"));
        let filtering = of_an_agent();
        filtering.resume(APP, one.clone());
        filtering.close(closed(1)).await.unwrap();
        assert!(!used(&filtering).await);
        kernel.connect(&one);
        assert!(used(&filtering).await && !used(&filtering).await);

        // The whole table is written, and a chain alone: what came before is not lost, and that it is written is
        // nobody's use.
        for connects in [true, false] {
            if connects {
                kernel.connect(&one);
            }
            filtering.close(closed(if connects { 2 } else { 3 })).await.unwrap();
            assert_eq!((used(&filtering).await, used(&filtering).await), (connects, false));
            if connects {
                kernel.connect(&one);
            }
            filtering.lead(APP, Some(if connects { two.clone() } else { one.clone() })).await.unwrap();
            assert_eq!((used(&filtering).await, used(&filtering).await), (connects, false));
        }

        // One that is open is a use for as long as it is, whether or not another is opened.
        kernel.open.set(true);
        assert!(used(&filtering).await && used(&filtering).await);
        kernel.open.set(false);
        assert!(!used(&filtering).await);

        // What cannot be read is taken for one, written over as well.
        kernel.unreadable.set(true);
        assert!(used(&filtering).await);
        kernel.unreadable.set(false);
        assert!(!used(&filtering).await);
        kernel.unreadable.set(true);
        filtering.close(closed(4)).await.unwrap();
        kernel.unreadable.set(false);
        assert!(used(&filtering).await && !used(&filtering).await);

        // An agent that comes again begins from what it finds.
        kernel.connect(&one);
        let again = of_an_agent();
        again.resume(APP, one.clone());
        again.close(closed(4)).await.unwrap();
        assert!(!used(&again).await);
        kernel.connect(&one);
        assert!(used(&again).await);
        assert!(again.used(&["env_b".to_owned()]).await.unwrap().is_empty(), "one with no address");
    }
}
