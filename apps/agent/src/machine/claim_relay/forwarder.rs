//! The relay itself, `telo-agent claim-relay`: the activator (`scale_to_zero/activator.rs`) for one offering's
//! environment, led by the table its agent writes. It goes on by the last table with no agent there, so an agent that
//! ends, or is another, cuts nothing of what it carries. No Node twin.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::rc::Rc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Notify;
use tokio::time::sleep;

use super::wire::{digest_of, Request, Said, Table, SOCKET_FILE, TABLE_FILE};
use crate::bounds::{CLAIM_RELAY_PAUSE, CLAIM_RELAY_TABLE_BYTES};
use crate::error::Refusal;
use crate::files::read_bounded;
use crate::platform::local::{connect, Stream};
use crate::scale_to_zero::activator::{Activator, Leads};

/// The one environment it listens for, to the activator.
const CLAIMED: &str = "claimed";

struct Forwarder {
    directory: PathBuf,
    /// The address its ports are listened for at.
    at: IpAddr,
    activator: Activator,
    asked: Rc<Notify>,
    /// The digest of the table in force, and why the one there is now is not.
    table: RefCell<Option<String>>,
    failure: RefCell<Option<String>>,
    answered: Cell<u64>,
}

/// Forwards by the table in `directory`, listening at `at`, for as long as it runs.
pub async fn run(directory: PathBuf, at: IpAddr) -> Result<(), Refusal> {
    let asked = Rc::new(Notify::new());
    let comes = Rc::clone(&asked);
    let forwarder = Forwarder {
        directory,
        at,
        activator: Activator::new(move |_| comes.notify_one()),
        asked,
        table: RefCell::default(),
        failure: RefCell::default(),
        answered: Cell::default(),
    };
    let socket = forwarder.directory.join(SOCKET_FILE);
    loop {
        // Whether or not an agent is there to say that it is another.
        forwarder.take_table();
        if let Ok(agent) = connect(&socket).await {
            if let Err(error) = forwarder.serve(agent).await {
                tracing::debug!(%error, "the agent is gone");
            }
        }
        sleep(CLAIM_RELAY_PAUSE).await;
    }
}

impl Forwarder {
    /// Says how it stands and does what the agent asks, until the agent ends.
    async fn serve(&self, agent: Stream) -> io::Result<()> {
        let (reader, mut writer) = agent.into_split();
        let mut lines = BufReader::new(reader).lines();
        self.answered.set(0);
        loop {
            let mut said = serde_json::to_vec(&self.stands())?;
            said.push(b'\n');
            writer.write_all(&said).await?;
            tokio::select! {
                line = lines.next_line() => {
                    let Some(line) = line? else { return Ok(()) };
                    let request: Request = serde_json::from_str(&line)?;
                    self.take_table();
                    if request.close {
                        self.activator.close(CLAIMED);
                    }
                    self.answered.set(request.request);
                }
                () = self.asked.notified() => {}
            }
        }
    }

    fn stands(&self) -> Said {
        Said {
            answered: self.answered.get(),
            table: self.table.borrow().clone(),
            failure: self.failure.borrow().clone(),
            taken: self.activator.taken(CLAIMED),
            carries: self.activator.carries(CLAIMED),
            asked: self.activator.asked(CLAIMED),
        }
    }

    /// Puts the table there is in force, where it is another; one that cannot be leaves the one before.
    fn take_table(&self) {
        let failure = self.put_table().err();
        if let Some(why) = failure.as_ref().filter(|why| self.failure.borrow().as_ref() != Some(why)) {
            tracing::error!(why, "the table is not in force");
        }
        *self.failure.borrow_mut() = failure;
    }

    fn put_table(&self) -> Result<(), String> {
        let bytes = read_bounded(&self.directory.join(TABLE_FILE), CLAIM_RELAY_TABLE_BYTES);
        let bytes = bytes.and_then(|bytes| bytes.ok_or_else(|| io::ErrorKind::NotFound.into()));
        let bytes = bytes.map_err(|error| format!("the table cannot be read: {error}"))?;
        let digest = digest_of(&bytes);
        if self.table.borrow().as_ref() == Some(&digest) {
            return Ok(());
        }
        let table: Table = serde_json::from_slice(&bytes).map_err(|error| format!("the table does not read: {error}"))?;
        let at: BTreeMap<_, _> =
            table.ports.keys().map(|port| (port.to_string(), SocketAddr::new(self.at, *port))).collect();
        let listening = self.activator.listen(CLAIMED, &at);
        listening.map_err(|error| format!("a port cannot be listened at: {error}"))?;
        if table.held {
            self.activator.hold(CLAIMED);
        } else {
            let to = |to: Vec<_>| to.into_iter().map(SocketAddr::V4).collect();
            let leads: Leads = table.ports.into_iter().map(|(port, ends)| (port.to_string(), to(ends))).collect();
            self.activator.lead(CLAIMED, leads);
        }
        *self.table.borrow_mut() = Some(digest);
        Ok(())
    }
}
