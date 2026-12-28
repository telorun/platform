//! What an agent and a relay it made say to each other: how the relay is started, the table it forwards by, and the
//! lines on its connection to the agent. A relay is pinned to the image it was made of, so a newer agent speaks this to
//! an older program: pinned by `vectors/claim-relay.json`, and changed only with [`GENERATION`]. No Node twin.

use std::collections::BTreeMap;
use std::net::SocketAddrV4;

use aws_lc_rs::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use telorun_application_archive::to_hex;

/// Of everything here and of what confines a relay. One of another generation is made anew, which cuts what it
/// carries: it rises only where an agent cannot go on with the relays there are.
pub const GENERATION: u32 = 1;
/// The hidden command of the agent's own image, and its one argument: the directory both sides share.
pub const COMMAND: &str = "claim-relay";
pub const DIRECTORY_FLAG: &str = "--directory";
/// In that directory, which the relay only reads: the table, and where the agent listens for the relay.
pub const TABLE_FILE: &str = "table.json";
pub const SOCKET_FILE: &str = "agent.sock";

/// Where each port the relay listens on leads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    /// What connects is held, whatever `ports` says, until another table leads it somewhere.
    pub held: bool,
    /// By the port's number; one that leads nowhere has its connections closed.
    pub ports: BTreeMap<u16, Vec<SocketAddrV4>>,
}

impl Table {
    pub fn to_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

/// What a table is told by: the SHA-256 of its file.
pub fn digest_of(table: &[u8]) -> String {
    to_hex(digest(&SHA256, table).as_ref())
}

/// The agent's line: the table's file is to be read again, and what is held closed where `close` says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// Higher than the one before on the same connection, from 1.
    pub request: u64,
    pub close: bool,
}

/// The relay's line: how it stands. Said as it connects, after each request, and when something it holds comes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Said {
    /// The last request this comes after; 0 before the first.
    pub answered: u64,
    /// The digest of the table in force; `null` before there was one.
    pub table: Option<String>,
    /// Why the table there is now is not.
    pub failure: Option<String>,
    /// How many connections it took since it started.
    pub taken: u64,
    /// It holds or carries one now.
    pub carries: bool,
    /// One came to be held since they were last led somewhere or closed.
    pub asked: bool,
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_relay_of_this_generation_is_started_and_spoken_to_as_the_vectors_say() {
        let vectors: Value = serde_json::from_str(include_str!("../../../vectors/claim-relay.json")).unwrap();
        assert_eq!(vectors["generation"], GENERATION);
        assert_eq!(vectors["arguments"], serde_json::json!([COMMAND, DIRECTORY_FLAG, "/claim-relay"]));
        assert_eq!((&vectors["tableFile"], &vectors["socketFile"]), (&TABLE_FILE.into(), &SOCKET_FILE.into()));
        fn both_ways<T: Serialize + DeserializeOwned>(said: &Value) {
            for value in said.as_array().unwrap() {
                let read: T = serde_json::from_value(value.clone()).unwrap();
                assert_eq!(serde_json::to_value(&read).unwrap(), *value);
            }
        }
        for table in vectors["tables"].as_array().unwrap() {
            let text = table["file"].as_str().unwrap();
            let read: Table = serde_json::from_str(text).unwrap();
            assert_eq!(read.to_bytes().unwrap(), text.as_bytes());
            assert_eq!(digest_of(text.as_bytes()), table["digest"]);
        }
        both_ways::<Request>(&vectors["requests"]);
        both_ways::<Said>(&vectors["says"]);
    }
}
