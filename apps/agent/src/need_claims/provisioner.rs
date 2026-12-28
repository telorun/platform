//! One call of a provisioner, by the provisioner protocol (`telo/packages/provisioner-protocol/README.md`), whose crate
//! says what an answer means and how long is waited after it. No Node twin.

use std::net::SocketAddr;

use telo_agent_protocol::bounds::MESSAGE_CHARACTERS;
use telorun_http_transport::http::header::{HeaderMap, HeaderName, CONTENT_TYPE, RETRY_AFTER};
use telorun_http_transport::{Body, Deadlines, EgressPolicy, HttpClient, Request, TransportError};
use telorun_provisioner_protocol::{
    classify, classify_transport, Answer, Call, Outcome, PendingReason, TransportFailure, CALL_TIMEOUT, MAX_BODY_BYTES,
};
use tokio::time::timeout;

/// What a call asks: `body` is a `PUT`'s request.
pub struct Asked {
    pub call: Call,
    pub path: String,
    pub body: Option<Vec<u8>>,
}

/// How a call ended.
pub struct Reply {
    pub outcome: Outcome,
    /// The provisioner answered, whatever it said; without one, `outcome` says what became of the call.
    pub answered: bool,
}

/// Asks the provisioner at `at`; `pending` is how many answers in a row before this one left it pending. The
/// outcome's message is cut to what a report carries of one.
pub async fn ask(at: SocketAddr, asked: Asked, pending: u32) -> Reply {
    let call = asked.call;
    let answer = timeout(CALL_TIMEOUT, answered(at, asked, pending)).await;
    let answered = matches!(answer, Ok(Ok(_)));
    let outcome = match answer {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => {
            tracing::debug!(%at, %call, %error, "a provisioner gave no answer");
            classify_transport(failure(&error), pending)
        }
        Err(_) => classify_transport(TransportFailure::TimedOut, pending),
    };
    let outcome = match outcome {
        Outcome::Pending { reason, message, delay } => Outcome::Pending { reason, message: cut(&message), delay },
        Outcome::Refused { message } => Outcome::Refused { message: cut(&message) },
        outcome => outcome,
    };
    Reply { outcome, answered }
}

/// A message, within what a report carries of one: the control plane's store takes no NUL.
pub fn cut(message: &str) -> String {
    message.chars().filter(|&letter| letter != '\0').take(MESSAGE_CHARACTERS).collect()
}

async fn answered(at: SocketAddr, asked: Asked, pending: u32) -> Result<Outcome, TransportError> {
    let call = asked.call;
    let method = match call {
        Call::GetOffering => "GET",
        Call::PutClaim => "PUT",
        Call::DeleteClaim => "DELETE",
    };
    let mut request = Request::builder().method(method).uri(format!("http://{at}{}", asked.path));
    if asked.body.is_some() {
        request = request.header(CONTENT_TYPE, "application/json");
    }
    let request = request.body(asked.body.map_or_else(Body::empty, Body::from));
    let request = request.map_err(|error| TransportError {
        failure: telorun_http_transport::TransportFailure::InvalidRequest,
        message: error.to_string(),
    })?;
    // A client of its own: a connection kept from a call before may lead to an instance that is gone.
    let client = HttpClient::tcp(None, EgressPolicy::open());
    let deadlines = Deadlines { connect: CALL_TIMEOUT, idle: CALL_TIMEOUT, overall: Some(CALL_TIMEOUT) };
    let (head, body) = client.send(request, deadlines).await?.into_parts();
    let answer = |body| Answer {
        status: head.status.as_u16(),
        retry_after: text(&head.headers, &RETRY_AFTER),
        content_type: text(&head.headers, &CONTENT_TYPE),
        body,
    };
    match body.read_to_end(MAX_BODY_BYTES as u64).await {
        Ok(body) => Ok(classify(call, &answer(&body), pending)),
        Err(error) if matches!(error.failure, telorun_http_transport::TransportFailure::BodyTooLarge { .. }) => {
            // Its status says what it can without a body.
            Ok(match classify(call, &answer(&[]), pending) {
                Outcome::Pending { reason: PendingReason::Malformed, delay, .. } => Outcome::Pending {
                    reason: PendingReason::Malformed,
                    message: format!("the provisioner's answer to {call} is over {MAX_BODY_BYTES} bytes"),
                    delay,
                },
                outcome => outcome,
            })
        }
        Err(error) => Err(error),
    }
}

fn text<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn failure(error: &TransportError) -> TransportFailure {
    match error.failure {
        telorun_http_transport::TransportFailure::Unreachable => TransportFailure::Refused,
        telorun_http_transport::TransportFailure::TimedOut(_) => TransportFailure::TimedOut,
        _ => TransportFailure::Reset,
    }
}
