//! Asking a provider: every call has its deadline, and a failure is told as one that may pass or one that will not.
//! No Node twin.

use serde_json::Value;
use telorun_http_transport::http::{Method, StatusCode};
use telorun_http_transport::{Body, Deadlines, HttpClient, Request};

use crate::bounds::{IDENTITY_PROVIDER_ANSWER_BYTES, IDENTITY_PROVIDER_TIMEOUT};

const DEADLINES: Deadlines = Deadlines {
    connect: IDENTITY_PROVIDER_TIMEOUT,
    idle: IDENTITY_PROVIDER_TIMEOUT,
    overall: Some(IDENTITY_PROVIDER_TIMEOUT),
};

/// The status, and the JSON it answered. A redirect is answered as it is, not followed.
pub struct Answer {
    pub status: StatusCode,
    pub json: Option<Value>,
}

/// Why a provider could not be had.
#[derive(Debug)]
pub enum Trouble {
    /// It did not answer, or answered that it may later (429, 5xx): the person may try again.
    Unreachable(String),
    /// It answered, and what it answered is no.
    Refused(String),
}

impl Answer {
    /// Whether its answer is one a person may try again after: too many requests, or its own fault.
    pub fn is_passing(&self) -> bool {
        self.status == StatusCode::TOO_MANY_REQUESTS || self.status.is_server_error()
    }
}

pub async fn send(http: &HttpClient, request: Request<Body>, url: &str) -> Result<Answer, String> {
    let response = http.send(request, DEADLINES).await.map_err(|error| format!("{url}: {}", error.message))?;
    let status = response.status();
    let body = response.into_body().read_to_end(IDENTITY_PROVIDER_ANSWER_BYTES).await;
    let body = body.map_err(|error| format!("{url}: {}", error.message))?;
    Ok(Answer { status, json: serde_json::from_slice(&body).ok() })
}

pub async fn get_json(http: &HttpClient, url: &str) -> Result<Answer, String> {
    let request = Request::builder().method(Method::GET).uri(url).header("accept", "application/json");
    let request = request.body(Body::empty()).map_err(|_| format!("{url} is not a URL"))?;
    send(http, request, url).await
}
