//! **The claim relay**: how claimants reach an offering on a machine whose networks nothing passes between, whatever
//! the packet filter accepts. One program per offering's environment is in that environment's network and in each of its
//! claimants', where it answers to a name, and forwards the claimants' ports alone. What runs it is behind a port
//! ([`RelayHost`]); what it is told is a table in a directory the two share (`wire.rs`), so it goes on forwarding while
//! no agent runs. Its making is a step of the offering's environment (`environment/relay.rs`), whose record pins the
//! image it is of, and its place in a claimant's network is reserved in that claimant's record. No Node twin.

pub mod forwarder;
pub mod wire;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use telorun_provisioner_protocol::Address;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch, Mutex};
use tokio::task::{spawn_local, JoinHandle};
use tokio::time::{sleep, timeout, Instant};

use self::wire::{digest_of, Request, Said, Table, GENERATION, SOCKET_FILE, TABLE_FILE};
use super::claimants::{Admitted, Claimants, NotAdmitted};
use super::instances::{Done, EngineError};
use super::run::Run;
use crate::bounds::{CLAIM_RELAY_ANSWERS_WITHIN, CLAIM_RELAY_PAUSE, CLAIM_RELAY_TABLE_BYTES};
use crate::driver::Faults;
use crate::files::{blocking, private_directory, read_bounded, remove_file, remove_tree};
use crate::platform::local::{Listener, Stream};
use crate::platform::set_mode;
use crate::Work;

/// Below the state directory, a directory for each environment that has a relay.
pub const RELAYS: &str = "claim-relays";

/// What a relay was made as, in its environment's record from before it is there. A later agent decides by it whether
/// that relay goes on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPin {
    pub generation: u32,
    pub image: String,
}

/// Where a relay is in one environment's network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Membership {
    pub address: Ipv4Addr,
    /// Whether it answers there to its environment's name ([`host_name`]).
    pub named: bool,
}

/// A relay as it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenRelay {
    pub environment_id: String,
    pub running: bool,
    /// By the environment each network is of.
    pub networks: BTreeMap<String, Membership>,
}

/// What a relay is made of: the program of `image`, listening on every address it has, by the table in `directory`.
pub struct RelaySpec {
    pub environment_id: String,
    pub image: String,
    pub directory: PathBuf,
    /// Its address in its environment's network, the first it is in.
    pub address: Ipv4Addr,
}

/// **The port to whatever runs relays**: each starts again whenever it ends and with the machine, and outlives the
/// agent. Everything is told by the offering's environment; what is not there is as good as removed.
pub trait RelayHost {
    /// The image of this agent's own program.
    fn image(&self) -> Done<'_, String>;

    /// The relay of one environment, or all there are.
    fn seen<'a>(&'a self, environment_id: Option<&'a str>) -> Done<'a, Vec<SeenRelay>>;

    /// Makes one, in its environment's network alone, and does not start it.
    fn make<'a>(&'a self, spec: &'a RelaySpec) -> Done<'a, ()>;

    fn start<'a>(&'a self, environment_id: &'a str) -> Done<'a, ()>;

    /// Puts one in the network of the environment `of`, answering there to `name` where one is given.
    fn join<'a>(&'a self, environment_id: &'a str, of: &'a str, address: Ipv4Addr, name: Option<&'a str>) -> Done<'a, ()>;

    fn leave<'a>(&'a self, environment_id: &'a str, of: &'a str) -> Done<'a, ()>;

    fn remove<'a>(&'a self, environment_id: &'a str) -> Done<'a, ()>;
}

/// What is made for an offering's claimants is named after, for the life of its environment.
pub fn offering_name(environment_id: &str) -> String {
    format!("offering-{}", &digest_of(environment_id.as_bytes())[..16])
}

/// The name an offering's relay answers to.
pub fn host_name(environment_id: &str) -> String {
    format!("{}.internal", offering_name(environment_id))
}

/// What is to be done before an environment's relay forwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacks {
    /// It is made anew, of this agent's own image, whatever is there.
    Relay,
    Start,
    Nothing,
}

/// By what the record pins and what is there. A relay of another release's image goes on for as long as both speak one
/// generation: making it anew cuts what it carries.
pub fn lacks(pin: Option<&RelayPin>, address: Ipv4Addr, seen: Option<&SeenRelay>) -> Lacks {
    let Some(seen) = seen else { return Lacks::Relay };
    let placed = seen.networks.get(&seen.environment_id).is_some_and(|at| at.address == address);
    match pin.is_some_and(|pin| pin.generation == GENERATION) && placed {
        false => Lacks::Relay,
        true if seen.running => Lacks::Nothing,
        true => Lacks::Start,
    }
}

type Woken = Rc<dyn Fn(&str)>;

/// The relays of a machine.
pub struct ClaimRelays {
    pub host: Rc<dyn RelayHost>,
    directory: PathBuf,
    faults: Faults,
    /// The agent's end of each recorded relay's connection, by environment.
    channels: RefCell<BTreeMap<String, Rc<Channel>>>,
    /// Each offering's environment with a claimant its running relay was found or put in the network of, when those
    /// were last looked at.
    joined: RefCell<BTreeSet<(String, String)>>,
    /// Told of an environment whose relay connected, or holds one that came.
    woken: RefCell<Option<Woken>>,
    /// One change of who is in which network at a time.
    turn: Mutex<()>,
    /// How long one may be connected to by nothing before it counts as unreachable.
    unreachable_after: Duration,
}

impl ClaimRelays {
    pub fn new(host: Rc<dyn RelayHost>, state: &Path, faults: Faults, unreachable_after: Duration) -> Self {
        Self {
            host,
            directory: state.join(RELAYS),
            faults,
            channels: RefCell::default(),
            joined: RefCell::default(),
            woken: RefCell::default(),
            turn: Mutex::default(),
            unreachable_after,
        }
    }

    pub fn watch(&self, woken: Woken) {
        *self.woken.borrow_mut() = Some(woken);
    }

    pub fn directory_of(&self, environment_id: &str) -> PathBuf {
        self.directory.join(environment_id)
    }

    /// Listens for the relay of an environment whose record holds one, where this does not yet, or where its socket
    /// is gone, as with its directory deleted: nothing can come to it, and what is connected to it reads a directory
    /// that is no more.
    pub fn open(&self, environment_id: &str) -> io::Result<()> {
        let directory = self.directory_of(environment_id);
        let path = directory.join(SOCKET_FILE);
        if self.channels.borrow().contains_key(environment_id) {
            if path.try_exists()? {
                return Ok(());
            }
            self.channels.borrow_mut().remove(environment_id);
        }
        private_directory(&directory)?;
        // The relay is another user's. The directory above is this agent's alone, and nothing here is secret.
        set_mode(&directory, 0o755)?;
        remove_file(&path)?;
        let listener = Listener::bind(&path)?;
        set_mode(&path, 0o666)?;
        let link = watch::Sender::new(Link::alone());
        let task = spawn_local(attend(listener, link.clone(), environment_id.to_owned(), self.woken.borrow().clone()));
        let channel = Channel { link, task, requests: Cell::new(0), looked: Cell::new(None), written: RefCell::default() };
        self.channels.borrow_mut().insert(environment_id.to_owned(), Rc::new(channel));
        Ok(())
    }

    fn channel(&self, environment_id: &str) -> Option<Rc<Channel>> {
        self.channels.borrow().get(environment_id).cloned()
    }

    /// Whether an environment's relay has been connected to by nothing for too long, since this listens for it or
    /// since it was started.
    pub fn unreachable(&self, environment_id: &str) -> bool {
        let long = |since: Instant| since.elapsed() >= self.unreachable_after;
        self.channel(environment_id).is_some_and(|channel| channel.link.borrow().alone_since.is_some_and(long))
    }

    /// Its relay was started now, and has its time to connect.
    pub fn started(&self, environment_id: &str) {
        if let Some(channel) = self.channel(environment_id) {
            channel.link.send_modify(|link| link.alone_since = link.alone_since.map(|_| Instant::now()));
        }
    }

    /// Has the table of an environment's relay be this one, told of or not; the digest of it.
    pub async fn write(&self, environment_id: &str, table: &Table) -> Result<String, String> {
        let failed = |error: io::Error| format!("where claimants are led cannot be written: {error}");
        self.open(environment_id).map_err(failed)?;
        let bytes = table.to_bytes().map_err(|error| failed(error.into()))?;
        let digest = digest_of(&bytes);
        let Some(channel) = self.channel(environment_id) else { return Err("the relay is removed".to_owned()) };
        if channel.written.borrow().as_ref() == Some(&digest) {
            return Ok(digest);
        }
        let path = self.directory_of(environment_id).join(TABLE_FILE);
        let written = blocking(move || {
            let another = read_bounded(&path, CLAIM_RELAY_TABLE_BYTES).ok().flatten().as_ref() != Some(&bytes);
            if another {
                put_shared(&path, &bytes)?;
            }
            Ok(another)
        });
        if written.await.map_err(failed)? {
            self.faults.reached("relay.table_written").await;
        }
        *channel.written.borrow_mut() = Some(digest.clone());
        Ok(digest)
    }

    /// Has an environment's relay lead there, and answers once every new connection does.
    pub async fn lead(&self, environment_id: &str, table: &Table) -> Result<(), String> {
        let digest = self.write(environment_id, table).await?;
        let Some(channel) = self.channel(environment_id) else { return Err("the relay is removed".to_owned()) };
        let in_force = |said: &Said| said.table.as_ref() == Some(&digest);
        if channel.link.borrow().said.as_ref().is_some_and(in_force) {
            return Ok(());
        }
        let said = channel.tell(false).await?;
        match in_force(&said) {
            true => Ok(()),
            false => Err(said.failure.unwrap_or_else(|| "the relay leads elsewhere still".to_owned())),
        }
    }

    /// Whether a claimant's connection came to be held since they were last led somewhere or closed.
    pub fn asked(&self, environment_id: &str) -> bool {
        let asked = |channel: Rc<Channel>| channel.link.borrow().said.as_ref().is_some_and(|said| said.asked);
        self.channel(environment_id).is_some_and(asked)
    }

    /// Whether a claimant reaches an offering's environment: its relay runs and is in the claimant's network.
    pub fn admits(&self, environment_id: &str, claimant: &str) -> bool {
        self.joined.borrow().contains(&(environment_id.to_owned(), claimant.to_owned()))
    }

    /// Closes what an environment's relay holds; the next that comes is held again.
    pub async fn close(&self, environment_id: &str) -> Result<(), String> {
        match self.channel(environment_id) {
            Some(channel) => channel.tell(true).await.map(drop),
            None => Ok(()),
        }
    }

    /// Whether an environment's relay carries a connection, or took one since this was asked last. One that cannot
    /// say is taken to.
    pub async fn used(&self, environment_id: &str) -> bool {
        let Some(channel) = self.channel(environment_id) else { return false };
        match channel.tell(false).await {
            Ok(said) => channel.looked.replace(Some(said.taken)) != Some(said.taken) || said.carries,
            Err(why) => {
                tracing::warn!(environment = environment_id, why, "whether claimants use it cannot be told");
                true
            }
        }
    }

    /// The relay of an environment, as it is there.
    pub async fn seen(&self, environment_id: &str) -> Result<Option<SeenRelay>, EngineError> {
        Ok(self.host.seen(Some(environment_id)).await?.pop())
    }

    /// Removes an environment's relay and all that was kept for it.
    pub async fn remove(&self, environment_id: &str) -> Result<(), EngineError> {
        let _turn = self.turn.lock().await;
        self.joined.borrow_mut().retain(|(of, _)| of != environment_id);
        self.host.remove(environment_id).await?;
        self.faults.reached("relay.removed").await;
        self.channels.borrow_mut().remove(environment_id);
        let directory = self.directory_of(environment_id);
        let removed = blocking(move || remove_tree(&directory)).await;
        removed.map_err(|error| EngineError::Unavailable(format!("what a relay was told by cannot be removed: {error}")))
    }

    /// Has each recorded relay be in its own environment's network and in exactly the claimants' it is said to be let
    /// into. A claimant with no place reserved is not made of what it claims yet.
    async fn admit(&self, admitted: &Admitted) -> Result<(), NotAdmitted> {
        let _turn = self.turn.lock().await;
        let relays = self.host.seen(None).await.map_err(|error| NotAdmitted::of_all(error.why()))?;
        let mut not = NotAdmitted::default();
        let mut joined = BTreeSet::new();
        let nobody = BTreeMap::new();
        for relay in &relays {
            let claimants = admitted.get(&relay.environment_id).unwrap_or(&nobody);
            let wanted: BTreeMap<&String, Membership> = claimants
                .iter()
                .filter_map(|(id, claimant)| Some((id, Membership { address: claimant.relay?, named: true })))
                .collect();
            for (of, there) in &relay.networks {
                let stays = wanted.get(of).map_or(*of == relay.environment_id, |wanted| wanted == there);
                if !stays {
                    match self.host.leave(&relay.environment_id, of).await {
                        Ok(()) => self.faults.reached("relay.left").await,
                        Err(error) => not.add(of, error.why()),
                    }
                }
            }
            for (of, wanted) in wanted {
                if relay.networks.get(of) != Some(&wanted) {
                    let name = host_name(&relay.environment_id);
                    if let Err(error) = self.host.join(&relay.environment_id, of, wanted.address, Some(&name)).await {
                        not.add(of, error.why());
                        continue;
                    }
                    self.faults.reached("relay.joined").await;
                }
                if relay.running {
                    joined.insert((relay.environment_id.clone(), of.clone()));
                }
            }
        }
        *self.joined.borrow_mut() = joined;
        let recorded: BTreeSet<String> = self.channels.borrow().keys().cloned().collect();
        for id in recorded.iter().filter(|id| relays.iter().all(|relay| relay.environment_id != **id)) {
            let placed = admitted.get(id).into_iter().flatten().filter(|(_, claimant)| claimant.relay.is_some());
            placed.for_each(|(claimant, _)| not.add(claimant, "the offering it claims from has no relay yet"));
        }
        not.unless_none()
    }
}

/// Claimants reach an environment by the name its relay answers to in their networks.
pub struct ByRelay(pub Rc<ClaimRelays>);

impl Claimants for ByRelay {
    fn addresses(&self, environment_id: &str, run: &Run) -> Option<BTreeMap<String, Address>> {
        let addresses = run.relayed_addresses(&host_name(environment_id))?;
        // Before there is a relay nobody is told of it; one with no port to forward has none.
        (addresses.is_empty() || run.claim_relay.is_some()).then_some(addresses)
    }

    fn admit<'a>(&'a self, admitted: Admitted) -> Work<'a, Result<(), NotAdmitted>> {
        Box::pin(async move { self.0.admit(&admitted).await })
    }

    fn relays(&self) -> Option<&ClaimRelays> {
        Some(&self.0)
    }
}

/// The agent's end of one relay's connection.
struct Channel {
    link: watch::Sender<Link>,
    task: JoinHandle<()>,
    requests: Cell<u64>,
    /// How many connections the relay had taken when it was asked last whether it is used.
    looked: Cell<Option<u64>>,
    /// The digest of the table in the file.
    written: RefCell<Option<String>>,
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The connection there is, and what was said on it last.
struct Link {
    asks: Option<mpsc::UnboundedSender<Request>>,
    said: Option<Said>,
    /// Since when there is none.
    alone_since: Option<Instant>,
}

impl Link {
    fn alone() -> Self {
        Self { asks: None, said: None, alone_since: Some(Instant::now()) }
    }
}

impl Channel {
    /// Asks the relay to look at its table again, and with `close` to close what it holds; how it stands after.
    async fn tell(&self, close: bool) -> Result<Said, String> {
        let request = self.requests.get() + 1;
        self.requests.set(request);
        let mut link = self.link.subscribe();
        let answer = async {
            loop {
                let connected = link.wait_for(|link| link.asks.is_some()).await.ok()?.asks.clone()?;
                // One that is gone is seen below.
                drop(connected.send(Request { request, close }));
                let of_it = |link: &Link| link.asks.as_ref().is_some_and(|asks| asks.same_channel(&connected));
                let answers = |link: &Link| link.said.as_ref().is_some_and(|said| said.answered >= request);
                let now = link.wait_for(|link| !of_it(link) || answers(link)).await.ok()?;
                if of_it(&now) {
                    return now.said.clone();
                }
            }
        };
        let answered = timeout(CLAIM_RELAY_ANSWERS_WITHIN, answer).await.ok().flatten();
        answered.ok_or_else(|| "the relay does not answer the agent".to_owned())
    }
}

/// Talks with whichever relay connects, one after the other: one that is made anew comes after the one before ended.
async fn attend(listener: Listener, link: watch::Sender<Link>, environment_id: String, woken: Option<Woken>) {
    let woken = || woken.iter().for_each(|woken| woken(&environment_id));
    loop {
        match listener.accept().await {
            Ok(relay) => {
                let (asks, asked) = mpsc::unbounded_channel();
                link.send_replace(Link { asks: Some(asks), said: None, alone_since: None });
                if let Err(error) = talk(relay, asked, &link, &woken).await {
                    tracing::warn!(environment = environment_id, %error, "the claim relay's connection broke off");
                }
                link.send_replace(Link::alone());
            }
            Err(error) => {
                tracing::warn!(environment = environment_id, %error, "the claim relay cannot connect");
                sleep(CLAIM_RELAY_PAUSE).await;
            }
        }
    }
}

async fn talk(
    relay: Stream,
    mut asked: mpsc::UnboundedReceiver<Request>,
    link: &watch::Sender<Link>,
    woken: &impl Fn(),
) -> io::Result<()> {
    let (reader, mut writer) = relay.into_split();
    let mut lines = BufReader::new(reader).lines();
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let said: Said = serde_json::from_str(&line)?;
                let holds = said.asked;
                let mut before = None;
                link.send_modify(|link| before = link.said.replace(said));
                // The first of a connection too: what it leads by may be another than is wanted.
                if before.is_none_or(|before| holds && !before.asked) {
                    woken();
                }
            }
            Some(request) = asked.recv() => {
                let mut line = serde_json::to_vec(&request)?;
                line.push(b'\n');
                writer.write_all(&line).await?;
            }
        }
    }
}

/// Puts a file in place of the one before it, for every user to read.
fn put_shared(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let beside = path.with_extension("new");
    let mut file = std::fs::File::create(&beside)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    set_mode(&beside, 0o644)?;
    std::fs::rename(&beside, path)?;
    crate::platform::sync_directory(path.parent().unwrap_or(Path::new("/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_of_another_release_goes_on_unless_it_speaks_another_generation_or_is_elsewhere() {
        let at = Ipv4Addr::new(10, 214, 0, 29);
        let pin = |generation| RelayPin { generation, image: "sha256:earlier".into() };
        let seen = |running, address| SeenRelay {
            environment_id: "env_a".into(),
            running,
            networks: BTreeMap::from([("env_a".to_owned(), Membership { address, named: false })]),
        };
        let moved = Ipv4Addr::new(10, 214, 0, 61);
        for (pin, seen, wanted) in [
            (Some(pin(GENERATION)), Some(seen(true, at)), Lacks::Nothing),
            (Some(pin(GENERATION)), Some(seen(false, at)), Lacks::Start),
            (Some(pin(GENERATION + 1)), Some(seen(true, at)), Lacks::Relay),
            (Some(pin(GENERATION)), Some(seen(true, moved)), Lacks::Relay),
            (Some(pin(GENERATION)), None, Lacks::Relay),
            (None, Some(seen(true, at)), Lacks::Relay),
        ] {
            assert_eq!(lacks(pin.as_ref(), at, seen.as_ref()), wanted, "{pin:?} {seen:?}");
        }
    }

    #[test]
    fn the_name_of_an_offering_is_its_environment_s_and_nobody_else_s() {
        assert_eq!(host_name("env_5rT9yUe2Wq7Hs4Kd8Mf3Gj"), host_name("env_5rT9yUe2Wq7Hs4Kd8Mf3Gj"));
        assert_ne!(host_name("env_5rT9yUe2Wq7Hs4Kd8Mf3Gj"), host_name("env_8pLk2JhG4f6Tr1Wq9Xc5Vb"));
        let name = host_name("env_5rT9yUe2Wq7Hs4Kd8Mf3Gj");
        let hex = name.strip_prefix("offering-").and_then(|rest| rest.strip_suffix(".internal")).unwrap();
        assert!(hex.len() == 16 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}
