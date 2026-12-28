//! **The activator**: what listens in place of an environment that sleeps. It takes each connection as it comes,
//! holds it until an instance is ready, carries it there as it is (raw TCP, whoever speaks first), and is out of
//! the way of every connection opened after its driver leads them to the instances again. No Node twin.
//!
//! An environment's connections are bounded apart from every other's: [`ACTIVATOR_HELD`] are held, and as many as
//! [`ACTIVATOR_QUEUED`] more wait in each listener's queue, taken as held ones are let go.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::Arc;

use tokio::io::{copy_bidirectional, Interest};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};
use tokio::task::{spawn_local, JoinHandle};
use tokio::time::{sleep, timeout};

use crate::bounds::{ACTIVATOR_ACCEPT_PAUSE, ACTIVATOR_DIAL_WITHIN, ACTIVATOR_HELD, ACTIVATOR_QUEUED};

/// Where each port, by its name, leads.
pub type Leads = BTreeMap<String, Vec<SocketAddr>>;

/// Told of an environment, by its id, that a connection came to while they are held.
type Asked = Rc<dyn Fn(&str)>;

pub struct Activator {
    asked: Asked,
    doors: RefCell<BTreeMap<String, Door>>,
}

/// What listens for one environment.
struct Door {
    listeners: BTreeMap<String, Listening>,
    /// Another address of some of the ports.
    beside: BTreeMap<String, Listening>,
    connections: Rc<Connections>,
}

struct Listening {
    at: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What the held connections of an environment wait for.
#[derive(Clone, Default)]
struct Signal {
    /// Where they go; they are held while it is `None`.
    leads: Option<Leads>,
    /// How often those held were closed.
    closed: u64,
}

struct Connections {
    environment: String,
    asked: Asked,
    /// A connection was taken since they were last led to instances or closed.
    came: Cell<bool>,
    held: Cell<usize>,
    /// Held ones and those on their way to an instance.
    open: Cell<usize>,
    /// How many were taken so far.
    taken: Cell<u64>,
    room: Arc<Semaphore>,
    signal: watch::Sender<Signal>,
}

/// Counts one for as long as it is there.
struct Counted<'a>(&'a Cell<usize>);

impl<'a> Counted<'a> {
    fn of(count: &'a Cell<usize>) -> Self {
        count.set(count.get() + 1);
        Self(count)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

impl Activator {
    /// `asked` is told of an environment, by its id, whenever a connection to it is held.
    pub fn new(asked: impl Fn(&str) + 'static) -> Self {
        Self { asked: Rc::new(asked), doors: RefCell::default() }
    }

    /// Listens for an environment at each address, by its port's name, and at no other; one listened at already
    /// goes on as it is. Its connections are held until they are led somewhere ([`Self::lead`]).
    pub fn listen(&self, environment: &str, at: &BTreeMap<String, SocketAddr>) -> io::Result<()> {
        let mut doors = self.doors.borrow_mut();
        let door = doors.entry(environment.to_owned()).or_insert_with(|| Door {
            listeners: BTreeMap::new(),
            beside: BTreeMap::new(),
            connections: Rc::new(Connections {
                environment: environment.to_owned(),
                asked: Rc::clone(&self.asked),
                came: Cell::new(false),
                held: Cell::new(0),
                open: Cell::new(0),
                taken: Cell::new(0),
                room: Arc::new(Semaphore::new(ACTIVATOR_HELD)),
                signal: watch::Sender::default(),
            }),
        });
        listen_at(&mut door.listeners, at, &door.connections)
    }

    /// The same at one more address of some of the ports of an environment it listens for ([`Self::listen`]), whose
    /// connections are the port's as any other: these, and no more.
    pub fn listen_beside(&self, environment: &str, at: &BTreeMap<String, SocketAddr>) -> io::Result<()> {
        let mut doors = self.doors.borrow_mut();
        doors.get_mut(environment).map_or(Ok(()), |door| listen_at(&mut door.beside, at, &door.connections))
    }

    /// Where it listens for an environment, by each port's name.
    pub fn listens(&self, environment: &str) -> BTreeMap<String, SocketAddr> {
        let doors = self.doors.borrow();
        let listeners = doors.get(environment).into_iter().flat_map(|door| &door.listeners);
        listeners.map(|(name, listening)| (name.clone(), listening.at)).collect()
    }

    /// Whether a connection came to an environment since those held were last led somewhere or closed, whatever
    /// became of it.
    pub fn asked(&self, environment: &str) -> bool {
        self.with(environment, |connections| connections.came.get()).unwrap_or(false)
    }

    /// Whether it holds a connection of an environment, or carries one to an instance.
    pub fn carries(&self, environment: &str) -> bool {
        self.with(environment, |connections| connections.open.get() > 0).unwrap_or(false)
    }

    /// How many connections it took for an environment since it began to listen for it, whatever became of them.
    pub fn taken(&self, environment: &str) -> u64 {
        self.with(environment, |connections| connections.taken.get()).unwrap_or(0)
    }

    /// Holds an environment's connections from now on.
    pub fn hold(&self, environment: &str) {
        self.with(environment, |connections| {
            connections.signal.send_if_modified(|signal| signal.leads.take().is_some());
        });
    }

    /// Carries what is held, and what still comes, to instances: for each port to one of its addresses. A port
    /// that leads nowhere has its connections closed.
    pub fn lead(&self, environment: &str, leads: Leads) {
        self.with(environment, |connections| {
            connections.came.set(false);
            connections.signal.send_if_modified(|signal| {
                let other = signal.leads.as_ref() != Some(&leads);
                signal.leads = Some(leads);
                other
            });
        });
    }

    /// Closes every connection held; the next that comes is held again.
    pub fn close(&self, environment: &str) {
        self.with(environment, |connections| {
            connections.came.set(false);
            connections.signal.send_modify(|signal| signal.closed += 1);
        });
    }

    /// Listens for an environment no more, and closes what is held. A connection carried to an instance goes on.
    pub fn shut(&self, environment: &str) {
        self.close(environment);
        self.doors.borrow_mut().remove(environment);
    }

    fn with<T>(&self, environment: &str, of: impl FnOnce(&Connections) -> T) -> Option<T> {
        self.doors.borrow().get(environment).map(|door| of(&door.connections))
    }
}

fn listen_at(
    listeners: &mut BTreeMap<String, Listening>,
    at: &BTreeMap<String, SocketAddr>,
    connections: &Rc<Connections>,
) -> io::Result<()> {
    listeners.retain(|name, listening| at.get(name) == Some(&listening.at));
    for (name, address) in at {
        if listeners.contains_key(name) {
            continue;
        }
        let listener = listener(*address)?;
        let task = spawn_local(admit(listener, name.clone(), Rc::clone(connections)));
        listeners.insert(name.clone(), Listening { at: *address, task });
    }
    Ok(())
}

fn listener(at: SocketAddr) -> io::Result<TcpListener> {
    let socket = if at.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    if cfg!(unix) {
        // An agent that comes again listens where connections of the one before still end. On Windows the option
        // would share the port with whoever has it.
        socket.set_reuseaddr(true)?;
    }
    socket.bind(at)?;
    socket.listen(ACTIVATOR_QUEUED)
}

/// Takes connections for as long as there is room for another.
async fn admit(listener: TcpListener, port: String, connections: Rc<Connections>) {
    loop {
        // It is never closed.
        let Ok(room) = Arc::clone(&connections.room).acquire_owned().await else { return };
        match listener.accept().await {
            Ok((client, _)) => connections.take(client, port.clone(), room),
            Err(error) => {
                tracing::warn!(environment = connections.environment, %error, "a connection cannot be taken");
                sleep(ACTIVATOR_ACCEPT_PAUSE).await;
            }
        }
    }
}

impl Connections {
    /// Holds a connection. Noted before anything of it is awaited, so none is held unasked.
    fn take(self: &Rc<Self>, client: TcpStream, port: String, room: OwnedSemaphorePermit) {
        self.taken.set(self.taken.get().wrapping_add(1));
        let mut signal = self.signal.subscribe();
        let closed = signal.borrow_and_update().closed;
        if signal.borrow().leads.is_none() {
            self.came.set(true);
            (self.asked)(&self.environment);
        }
        let me = Rc::clone(self);
        spawn_local(async move {
            let _open = Counted::of(&me.open);
            let Some(leads) = me.held(&client, &mut signal, closed).await else { return };
            // It is held no more: another is taken in its place.
            drop((room, signal));
            me.carry(client, leads.get(&port).cloned().unwrap_or_default()).await;
        });
    }

    /// Waits until a held connection leads somewhere; `None` where it is closed, by its client or because its
    /// start failed.
    async fn held(&self, client: &TcpStream, signal: &mut watch::Receiver<Signal>, closed: u64) -> Option<Leads> {
        let _held = Counted::of(&self.held);
        loop {
            {
                let now = signal.borrow_and_update();
                if now.closed != closed {
                    return None;
                }
                if let Some(leads) = &now.leads {
                    return Some(leads.clone());
                }
            }
            tokio::select! {
                changed = signal.changed() => changed.ok()?,
                // Reset. One whose client only sent all it has to say still waits for its answer.
                _ = client.ready(Interest::ERROR) => return None,
            }
        }
    }

    async fn carry(&self, mut client: TcpStream, mut to: Vec<SocketAddr>) {
        if !to.is_empty() {
            // Spread over the instances.
            let first = self.open.get() % to.len();
            to.rotate_left(first);
        }
        for address in to {
            let mut instance = match timeout(ACTIVATOR_DIAL_WITHIN, TcpStream::connect(address)).await {
                Ok(Ok(instance)) => instance,
                Ok(Err(error)) => {
                    tracing::info!(environment = self.environment, %address, %error, "an instance takes no connection");
                    continue;
                }
                Err(_) => {
                    tracing::info!(environment = self.environment, %address, "an instance does not answer a connection");
                    continue;
                }
            };
            for stream in [&client, &instance] {
                if let Err(error) = stream.set_nodelay(true) {
                    tracing::debug!(environment = self.environment, %error, "a carried connection may lag");
                }
            }
            // It ends as either side ends it, a reset included, which is the application's own affair.
            if let Err(error) = copy_bidirectional(&mut client, &mut instance).await {
                tracing::debug!(environment = self.environment, %error, "a carried connection broke off");
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::task::LocalSet;

    use super::*;

    const APP: &str = "env_a";

    async fn on_tasks(work: impl Future<Output = ()>) {
        LocalSet::new().run_until(work).await;
    }

    /// Polls until it is so.
    async fn until(what: &str, is_so: impl Fn() -> bool) {
        for _ in 0..3000 {
            if is_so() {
                return;
            }
            sleep(Duration::from_millis(5)).await;
        }
        panic!("{what} never");
    }

    /// An activator listening for `environments`, each at a port `http` of its own.
    fn listening(environments: &[&str]) -> (Activator, Vec<SocketAddr>) {
        let activator = Activator::new(|_| {});
        let mut at = Vec::new();
        for environment in environments {
            let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
            activator.listen(environment, &BTreeMap::from([("http".to_owned(), free)])).unwrap();
            at.push(free);
        }
        (activator, at)
    }

    fn held(activator: &Activator, environment: &str) -> usize {
        activator.with(environment, |connections| connections.held.get()).unwrap()
    }

    /// A server that says `greeting` first where it has one, then sends back all it is sent until its client says
    /// no more, and ends with `bye`.
    async fn server(greeting: &'static str) -> Leads {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        spawn_local(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                spawn_local(async move {
                    stream.write_all(greeting.as_bytes()).await.unwrap();
                    let mut said = Vec::new();
                    stream.read_to_end(&mut said).await.unwrap();
                    stream.write_all(&said).await.unwrap();
                    stream.write_all(b" bye").await.unwrap();
                });
            }
        });
        BTreeMap::from([("http".to_owned(), vec![at])])
    }

    #[tokio::test]
    async fn a_held_connection_is_carried_whole_whoever_speaks_first() {
        on_tasks(async {
            let (activator, at) = listening(&[APP]);
            let mut greeted = TcpStream::connect(at[0]).await.unwrap();
            let mut spoke = TcpStream::connect(at[0]).await.unwrap();
            // It says all it has to say, and closes its side, while it is held.
            spoke.write_all(b"hello").await.unwrap();
            spoke.shutdown().await.unwrap();
            until("both are held", || held(&activator, APP) == 2).await;
            assert!(activator.asked(APP) && activator.carries(APP));
            activator.lead(APP, server("welcome ").await);
            let mut answer = String::new();
            spoke.read_to_string(&mut answer).await.unwrap();
            assert_eq!(answer, "welcome hello bye");
            // The one that waits for the server is told before it says anything.
            let mut welcome = [0; 8];
            greeted.read_exact(&mut welcome).await.unwrap();
            assert_eq!(&welcome, b"welcome ");
            assert!(!activator.asked(APP) && activator.carries(APP), "it is carried until either side closes");
            drop(greeted);
            until("nothing is carried", || !activator.carries(APP)).await;
            // What still comes to it once it leads somewhere goes there, asking for nothing.
            let mut late = TcpStream::connect(at[0]).await.unwrap();
            late.shutdown().await.unwrap();
            answer.clear();
            late.read_to_string(&mut answer).await.unwrap();
            assert_eq!((answer.as_str(), activator.asked(APP)), ("welcome  bye", false));
        })
        .await;
    }

    #[tokio::test]
    async fn at_most_256_are_held_while_another_environment_s_are_taken_and_every_one_is_answered() {
        // Both ends of every connection are this process's.
        crate::platform::raise_open_files().unwrap();
        on_tasks(async {
            let (activator, at) = listening(&[APP, "env_b"]);
            let mut asking = tokio::task::JoinSet::new();
            for _ in 0..300 {
                let at = at[0];
                asking.spawn(async move {
                    let mut stream = TcpStream::connect(at).await.unwrap();
                    stream.write_all(b"x").await.unwrap();
                    stream.shutdown().await.unwrap();
                    let mut answer = String::new();
                    stream.read_to_string(&mut answer).await.unwrap();
                    answer
                });
            }
            until("as many as it may", || held(&activator, APP) == ACTIVATOR_HELD).await;
            // It is at its bound: the other's is taken all the same.
            let _other = TcpStream::connect(at[1]).await.unwrap();
            until("the other's", || held(&activator, "env_b") == 1).await;
            assert_eq!(held(&activator, APP), ACTIVATOR_HELD);
            activator.lead(APP, server("").await);
            while let Some(answer) = asking.join_next().await {
                assert_eq!(answer.unwrap(), "x bye");
            }
        })
        .await;
    }

    #[tokio::test]
    async fn what_is_closed_is_closed_and_the_next_is_held() {
        on_tasks(async {
            let (activator, at) = listening(&[APP]);
            let mut first = TcpStream::connect(at[0]).await.unwrap();
            until("the first is held", || held(&activator, APP) == 1).await;
            activator.close(APP);
            assert_eq!(first.read(&mut [0; 8]).await.unwrap(), 0);
            assert!(!activator.asked(APP));
            let _next = TcpStream::connect(at[0]).await.unwrap();
            until("the next is held", || held(&activator, APP) == 1).await;
            assert!(activator.asked(APP));
            activator.shut(APP);
            // Refused, or cut where it came before the listener was gone; never held.
            if let Ok(mut late) = TcpStream::connect(at[0]).await {
                let cut = timeout(Duration::from_secs(10), late.read(&mut [0; 8])).await.expect("it is held");
                assert!(!matches!(cut, Ok(read) if read > 0));
            }
        })
        .await;
    }

    // Windows does not tell a reset to who reads nothing, and no driver there holds connections.
    #[cfg(unix)]
    #[tokio::test]
    async fn one_that_is_reset_makes_room_and_was_a_connection_all_the_same() {
        on_tasks(async {
            let (activator, at) = listening(&[APP]);
            let client = TcpStream::connect(at[0]).await.unwrap();
            until("it is held", || held(&activator, APP) == 1).await;
            client.set_zero_linger().unwrap();
            drop(client);
            until("it is let go", || held(&activator, APP) == 0).await;
            assert!(activator.asked(APP));
        })
        .await;
    }
}
