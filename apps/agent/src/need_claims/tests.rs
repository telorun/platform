//! Claims and offerings against a small provisioner on loopback, whose answers are the test's, on a ledger that
//! outlives the agent.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use serde_json::{json, Value};
use telo_agent_protocol::bounds::MESSAGE_CHARACTERS;
use telo_agent_protocol::{
    AbsentNeedClaim, CheckResult, ClaimedNeed, DesiredNeedClaim, EnvironmentNames, Facts, Listing, NeedClaimSealedFor, PresentEnvironment, PresentNeedClaim, PresentPreparation, Protocol, Redactor,
    SealingKeyPair, TargetSettings,
};
use telorun_http_transport::{EgressPolicy, HttpClient};
use telorun_provisioner_protocol::Address;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::LocalSet;
use tokio::time::timeout;

use super::*;
use crate::control_plane::ControlPlane;
use crate::driver::{EnvironmentView, Offerings, Output, OutputRequest, PreparationFailure, Prepared, Session, VolumeView};
use crate::error::Refusal;
use crate::holdings::Holdings;
use crate::ledger::{Ledger, MemoryLedger};
use crate::scale_to_zero::callers::Callers;
use crate::Work;

const OFFERING: &str = "env_offering";
const CLAIM: &str = "clm_a0000000";
const PATH: &str = "/v1/claims/a0000000";
/// An end nothing here comes near.
const WITHIN: Duration = Duration::from_secs(20);
const SECRET: &str = "amqp://a0000000:correct-horse@10.0.0.30:5672";

/// One call as the provisioner took it.
#[derive(Debug, Clone, PartialEq)]
struct Call {
    method: String,
    path: String,
    body: Value,
}

type Answers = Box<dyn Fn(&Call) -> (u16, String)>;

/// A provisioner: what it was called for, in order, and what it answers once it is let to.
pub(crate) struct Provisioner {
    pub at: SocketAddr,
    calls: RefCell<Vec<Call>>,
    answers: RefCell<Answers>,
    answering: tokio::sync::watch::Sender<bool>,
    at_once: Cell<usize>,
    most: Cell<usize>,
}

impl Provisioner {
    pub async fn listening() -> Rc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let me = Rc::new(Self {
            at: listener.local_addr().unwrap(),
            calls: RefCell::default(),
            answers: RefCell::new(Box::new(ready)),
            answering: tokio::sync::watch::Sender::new(true),
            at_once: Cell::default(),
            most: Cell::default(),
        });
        let serving = Rc::clone(&me);
        spawn_local(async move {
            while let Ok((stream, _)) = listener.accept().await {
                spawn_local(Rc::clone(&serving).serve(stream));
            }
        });
        me
    }

    async fn serve(self: Rc<Self>, stream: TcpStream) {
        let mut stream = BufReader::new(stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            if stream.read_line(&mut head).await.unwrap_or(0) == 0 {
                return;
            }
        }
        let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok());
        let mut body = vec![0; length.unwrap_or(0)];
        stream.read_exact(&mut body).await.unwrap();
        let mut line = head.split(' ').map(str::to_owned);
        let (method, path) = (line.next().unwrap(), line.next().unwrap());
        let call = Call { method, path, body: serde_json::from_slice(&body).unwrap_or(Value::Null) };
        self.calls.borrow_mut().push(call.clone());
        self.at_once.set(self.at_once.get() + 1);
        self.most.set(self.most.get().max(self.at_once.get()));
        self.answering.subscribe().wait_for(|answers| *answers).await.unwrap();
        self.at_once.set(self.at_once.get() - 1);
        let (status, body) = (self.answers.borrow())(&call);
        let kind = if status >= 400 { "application/problem+json" } else { "application/json" };
        let length = body.len();
        let answer = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
        );
        // Whoever asked may be gone, as an agent that was killed is.
        drop(stream.get_mut().write_all(answer.as_bytes()).await);
    }

    fn answers(&self, answers: impl Fn(&Call) -> (u16, String) + 'static) {
        *self.answers.borrow_mut() = Box::new(answers);
    }

    /// What it was called for since it was asked last, as a method and a path each.
    pub fn called(&self) -> Vec<String> {
        self.calls.borrow_mut().drain(..).map(|call| format!("{} {}", call.method, call.path)).collect()
    }
}

fn ready(call: &Call) -> (u16, String) {
    match call.method.as_str() {
        "GET" => {
            let of = json!({ "module": "example.com/acme", "name": "QueueAccess" });
            (200, json!({ "type": of, "version": "4.1.0", "features": ["streams"], "external": true }).to_string())
        }
        "PUT" => {
            let external = json!({ "url": "amqps://queues.example.com" });
            (200, json!({ "internal": { "url": SECRET }, "external": external }).to_string())
        }
        _ => (204, String::new()),
    }
}

/// A driver of one offering's environment, which stands as the test says.
struct Stub {
    view: RefCell<Option<OfferingView>>,
    changed: RefCell<Option<Rc<dyn Fn(&str)>>>,
    callers: Rc<Callers>,
}

impl Stub {
    fn stands(&self, view: Option<OfferingView>) {
        *self.view.borrow_mut() = view;
        if let Some(changed) = self.changed.borrow().as_ref() {
            changed(OFFERING);
        }
    }

    fn alters(&self, change: impl FnOnce(&mut OfferingView)) {
        let mut view = self.view.borrow().clone().unwrap();
        change(&mut view);
        self.stands(Some(view));
    }
}

impl Offerings for Stub {
    fn watch(&self, changed: Rc<dyn Fn(&str)>) {
        *self.changed.borrow_mut() = Some(changed);
    }

    fn offering(&self, environment_id: &str) -> Option<OfferingView> {
        self.view.borrow().clone().filter(|_| environment_id == OFFERING)
    }

    fn calling(&self, environment_id: &str) -> Calling {
        self.callers.begin(environment_id)
    }
}

impl Driver for Stub {
    fn offerings(&self) -> Option<&dyn Offerings> {
        Some(self)
    }

    fn facts(&self) -> Facts {
        unreachable!("nothing here reports")
    }

    fn check(&self) -> Work<'_, Vec<CheckResult>> {
        Box::pin(std::future::ready(Vec::new()))
    }

    fn start(&self, _: Context) -> Work<'_, Result<(), Refusal>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn apply(&self, _: &Changed) {}

    fn reconcile(&self) {}

    fn environment(&self, _: &str) -> Option<EnvironmentView> {
        None
    }

    fn volume(&self, _: &str) -> Option<VolumeView> {
        None
    }

    fn output(&self, _: OutputRequest) -> Work<'_, mpsc::Receiver<Output>> {
        Box::pin(std::future::ready(mpsc::channel(1).1))
    }

    fn redactor(&self, _: &str, _: &str) -> Work<'_, Option<Rc<Redactor>>> {
        Box::pin(std::future::ready(None))
    }

    fn prepare<'a>(&'a self, _: &'a PresentPreparation) -> Work<'a, Result<Prepared, PreparationFailure>> {
        Box::pin(std::future::pending())
    }

    fn teardown(&self, _: bool) -> Work<'_, Result<(), Refusal>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

/// A target whose agent may die and come again.
struct Bench {
    ledger: Rc<MemoryLedger>,
    driver: Rc<Stub>,
    provisioner: Rc<Provisioner>,
    /// The control plane's.
    keys: RefCell<SealingKeyPair>,
}

/// One run of the agent: its tasks end with it.
struct Run {
    claims: Rc<NeedClaims>,
    holdings: Rc<Holdings>,
    tasks: LocalSet,
}

impl Bench {
    async fn new() -> Self {
        let provisioner = Provisioner::listening().await;
        let host = "10.0.0.30".to_owned();
        let view = OfferingView {
            deployment_id: "dpl_1".into(),
            addresses: Some(BTreeMap::from([("queues".to_owned(), Address { host, port: 5672 })])),
            provisioner: Ok(provisioner.at),
        };
        let driver = Stub { view: RefCell::new(Some(view)), changed: RefCell::default(), callers: Callers::new(|_| {}) };
        let keys = RefCell::new(SealingKeyPair::generate().unwrap());
        Self { ledger: Rc::default(), driver: Rc::new(driver), provisioner, keys }
    }

    async fn start(&self, faults: Faults) -> Run {
        let http = HttpClient::tcp(None, EgressPolicy::open());
        let holdings = Rc::new(Holdings::load(Rc::clone(&self.ledger) as Rc<dyn Ledger>).await.unwrap());
        let context = Context {
            holdings: Rc::clone(&holdings),
            session: Rc::new(Session {
                control_plane: ControlPlane::new("http://localhost:9", "agt_a", "secret", http),
                keys: SealingKeyPair::generate().unwrap(),
                target_id: "tgt_a".into(),
            }),
            changed: Rc::default(),
            settings: Rc::default(),
            session_base_domain: Rc::default(),
            edge_host: Rc::default(),
            control_plane_hosts: Rc::default(),
        };
        let tasks = LocalSet::new();
        let driver = Rc::clone(&self.driver) as Rc<dyn Driver>;
        let claims = tasks.run_until(NeedClaims::start(driver, context, faults)).await.unwrap().unwrap();
        Run { claims, holdings, tasks }
    }

    /// An answer of the control plane: the offering's environment, and these.
    fn desired(&self, needs: Vec<DesiredNeedClaim>, offering: Option<&str>) -> Desired {
        let environment = PresentEnvironment {
            environment_id: OFFERING.into(),
            generation: 1 + u64::from(offering.is_some()),
            names: EnvironmentNames {
                project: "acme".into(),
                stage: "production".into(),
                app: "queues".into(),
                label: "queues-production-a1b2c3".into(),
            },
            deployment: None,
            retained: Vec::new(),
            replicas: 1,
            suspended: false,
            project_id: None,
            stage_id: None,
            need_offering_id: offering.map(str::to_owned),
            scale_to_zero: None,
            routes: Vec::new(),
            hold_seconds: 30,
        };
        Desired {
            protocol: Protocol::TeloAgent,
            generation: 1,
            cursor: "1".into(),
            more: false,
            listing: Some(Listing { complete: true }),
            removed: Vec::new(),
            features: vec!["needClaims".into()],
            control_plane_ca: None,
            control_plane_sealing_key: self.keys.borrow().sealing_key(),
            release: None,
            settings: TargetSettings { generation: 1, values: serde_json::Map::new(), grants: Vec::new() },
            teardown: None,
            deployments: vec![DesiredEnvironment::Present(environment)],
            volumes: Vec::new(),
            preparations: Vec::new(),
            log_tails: Vec::new(),
            checks: Vec::new(),
            forwards: Vec::new(),
            session_base_domain: None,
            sessions: None,
            shares: None,
            need_claims: Some(needs),
            edge_intermediate: None,
            edge_host: None,
            control_plane_hosts: None,
        }
    }
}

impl Run {
    async fn take(&self, desired: Desired) {
        self.tasks
            .run_until(async {
                let changed = self.holdings.take(&desired).await.unwrap();
                self.claims.take(&desired, &changed).await.unwrap();
            })
            .await;
    }

    /// Runs its tasks until something of the claim is so, and answers how it stands.
    async fn until(&self, what: &str, id: &str, is_so: impl Fn(&ClaimView) -> bool) -> ClaimView {
        let mut seen = None;
        let found = async {
            loop {
                seen = self.view(id);
                if let Some(view) = seen.clone().filter(&is_so) {
                    return view;
                }
                sleep(Duration::from_millis(5)).await;
            }
        };
        match self.tasks.run_until(timeout(WITHIN, found)).await {
            Ok(view) => view,
            Err(_) => panic!("{what} never: {seen:?}"),
        }
    }

    async fn becomes(&self, state: NeedClaimState) -> ClaimView {
        self.until(state.as_str(), CLAIM, |view| view.state == state).await
    }

    fn view(&self, id: &str) -> Option<ClaimView> {
        self.claims.observed(id, &self.holdings.need_claims.get(id)?)
    }

    /// Runs its tasks until this holds of the test's own.
    async fn sees(&self, what: &str, is_so: impl Fn() -> bool) {
        let seen = async {
            while !is_so() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        assert!(self.tasks.run_until(timeout(WITHIN, seen)).await.is_ok(), "{what} never");
    }

    /// Runs until nothing is left to do now: a claim made after everything before it is ready.
    async fn settles(&self, bench: &Bench, more: Vec<DesiredNeedClaim>) {
        let last = "clm_z0000000";
        let mut wanted = more;
        wanted.push(present(last, 1, 0));
        self.take(bench.desired(wanted, None)).await;
        self.until("the last", last, |view| view.state == NeedClaimState::Ready).await;
        bench.provisioner.calls.borrow_mut().retain(|call| !call.path.ends_with("z0000000"));
    }

    /// The control plane answers a report of the claim as it stands.
    async fn reported(&self) {
        let view = self.view(CLAIM).unwrap();
        let head = self.holdings.need_claims.get(CLAIM).unwrap();
        self.claims.answered(&[ObservedNeedClaim {
            need_claim_id: CLAIM.into(),
            generation: head.generation,
            relation: head.relation,
            state: view.state,
            message: view.message,
            internal: view.internal,
            external: view.external,
            held: None,
        }]);
    }
}

pub(crate) fn present(id: &str, generation: u64, attempt: u64) -> DesiredNeedClaim {
    DesiredNeedClaim::Present(PresentNeedClaim {
        need_claim_id: id.into(),
        generation,
        attempt,
        offering_environment_id: OFFERING.into(),
        claimant_environment_id: "env_claimant".into(),
        need: ClaimedNeed {
            path: "queue".into(),
            version: Some(">=4".into()),
            features: vec!["streams".into()],
            parameters: serde_json::Map::from_iter([("vhost".to_owned(), json!("shop"))]),
        },
    })
}

fn absent(generation: u64, offering: &str) -> DesiredNeedClaim {
    let offering_environment_id = offering.to_owned();
    DesiredNeedClaim::Absent(AbsentNeedClaim { need_claim_id: CLAIM.into(), generation, offering_environment_id })
}

/// Runs a test's future as the agent's is; its provisioner outlives each of its runs.
fn on_thread<F: Future<Output = ()>>(work: impl FnOnce() -> F) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let tasks = LocalSet::new();
    runtime.block_on(tasks.run_until(work()));
}

#[test]
fn a_claim_is_made_and_its_values_are_held_sealed_until_the_control_plane_has_them_and_never_asked_for_again() {
    on_thread(|| async {
        let bench = Bench::new().await;
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
        let view = run.becomes(NeedClaimState::Ready).await;
        let call = bench.provisioner.calls.borrow()[0].clone();
        assert_eq!((call.method.as_str(), call.path.as_str()), ("PUT", PATH));
        let need = json!({ "path": "queue", "version": ">=4", "features": ["streams"], "parameters": { "vhost": "shop" } });
        assert_eq!(call.body, json!({ "need": need, "addresses": { "queues": { "host": "10.0.0.30", "port": 5672 } } }));
        for (sealed, sealed_for, url) in [
            (view.internal, NeedClaimSealedFor::internal("tgt_a", CLAIM), SECRET),
            (view.external, NeedClaimSealedFor::external("tgt_a", CLAIM), "amqps://queues.example.com"),
        ] {
            let opened = bench.keys.borrow().open_need_claim_values(&sealed_for, &sealed.unwrap()).unwrap();
            assert_eq!(opened.values["url"].value.to_string(), url);
        }
        assert!(bench.ledger.ids(Kind::NeedClaimRecord).await.unwrap().is_empty(), "nobody has them yet");

        run.reported().await;
        let view = run.view(CLAIM).unwrap();
        assert_eq!((view.state, view.internal, view.external), (NeedClaimState::Ready, None, None));
        run.settles(&bench, vec![present(CLAIM, 1, 0)]).await;
        for (kind, id) in bench.ledger.written.borrow().iter() {
            let written = bench.ledger.read(*kind, id).await.unwrap().unwrap_or_default();
            assert!(!String::from_utf8(written).unwrap().contains("correct-horse"), "{kind:?}/{id}");
        }
        assert_eq!(bench.provisioner.called(), [format!("PUT {PATH}")]);

        // An agent that comes again says it stands, before and after it knows where the offering is.
        drop(run);
        let view = bench.driver.view.borrow().clone();
        bench.driver.stands(None);
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
        assert_eq!(run.becomes(NeedClaimState::Ready).await.internal, None);
        bench.driver.stands(view);
        run.settles(&bench, vec![present(CLAIM, 1, 0)]).await;
        assert_eq!(bench.provisioner.called(), [""; 0]);
    });
}

#[test]
fn a_kill_before_the_control_plane_s_answer_is_kept_calls_again() {
    on_thread(|| async {
        // With the values read, with a report of them answered, and once that is kept.
        for (point, calls) in [("claim.called", 2), ("claim.answered", 2), ("claim.recorded", 1)] {
            let bench = Bench::new().await;
            let died = Rc::new(Cell::new(false));
            let dies = Rc::clone(&died);
            let run = bench.start(Faults::at(move |at| at == point && !dies.replace(true))).await;
            run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
            if point != "claim.called" {
                run.becomes(NeedClaimState::Ready).await;
                run.reported().await;
            }
            run.sees(point, || died.get()).await;
            drop(run);
            let run = bench.start(Faults::default()).await;
            run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
            let view = run.becomes(NeedClaimState::Ready).await;
            assert_eq!(view.internal.is_some(), calls == 2, "{point}");
            assert_eq!(bench.provisioner.called().len(), calls, "{point}");
        }
    });
}

#[test]
fn one_still_being_made_says_so_and_is_asked_for_again() {
    on_thread(|| async {
        let bench = Bench::new().await;
        bench.provisioner.answers(|_| (202, json!({ "message": "creating the vhost" }).to_string()));
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
        let view = run.until("its answer", CLAIM, |view| view.message.is_some()).await;
        assert_eq!((view.state, view.message.as_deref()), (NeedClaimState::Pending, Some("creating the vhost")));
        bench.provisioner.answers(ready);
        assert_eq!(run.becomes(NeedClaimState::Ready).await.message, None);
        assert_eq!(bench.provisioner.called().len(), 2);
    });
}

#[test]
fn what_a_provisioner_refuses_or_answers_wrongly_is_told_and_never_quotes_a_value() {
    on_thread(|| async {
        let long = "x".repeat(2 * MESSAGE_CHARACTERS);
        let of = |value: Value| (200, value.to_string());
        let refused = (422, json!({ "detail": long }).to_string());
        for (answer, state, says) in [
            (refused, NeedClaimState::Failing, &long[..MESSAGE_CHARACTERS]),
            (of(json!({ "external": null })), NeedClaimState::Pending, "internal"),
            (of(json!({ "internal": { "a name": SECRET } })), NeedClaimState::Failing, "a name"),
            ((200, "x".repeat(70_000)), NeedClaimState::Pending, "over 65536 bytes"),
        ] {
            let bench = Bench::new().await;
            bench.provisioner.answers(move |_| answer.clone());
            let run = bench.start(Faults::default()).await;
            run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
            let view = run.until(says, CLAIM, |view| view.message.is_some()).await;
            let message = view.message.unwrap();
            assert_eq!(view.state, state, "{message}");
            assert!(message.contains(says) && !message.contains("correct-horse"), "{message}");
            assert!(message.chars().count() <= MESSAGE_CHARACTERS);
            // Asked again under a higher generation, it is called at once, whatever wait was left.
            bench.provisioner.answers(ready);
            run.take(bench.desired(vec![present(CLAIM, 2, 0)], None)).await;
            run.becomes(NeedClaimState::Ready).await;
            assert_eq!(bench.provisioner.called().len(), 2);
        }
    });
}

#[test]
fn a_ready_claim_is_called_once_more_for_each_thing_that_asks_for_it() {
    on_thread(|| async {
        let bench = Bench::new().await;
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
        run.becomes(NeedClaimState::Ready).await;
        run.reported().await;
        run.settles(&bench, vec![present(CLAIM, 1, 0)]).await;
        bench.provisioner.called();
        let calls = || bench.provisioner.calls.borrow().iter().filter(|call| call.path == PATH).count();
        let values = |view: &ClaimView| view.internal.is_some();
        type Asks<'a> = (&'a str, NeedClaimState, u64, u64, Box<dyn Fn() + 'a>);
        let asks: [Asks<'_>; 5] = [
            // What stands goes on standing until a new deployment's provisioner answered.
            ("a deployment", NeedClaimState::Ready, 1, 0, Box::new(|| bench.driver.alters(|view| view.deployment_id = "dpl_2".into()))),
            ("an address", NeedClaimState::Pending, 1, 0, Box::new(|| {
                let other = Address { host: "10.0.0.30".into(), port: 5673 };
                bench.driver.alters(|view| view.addresses = Some(BTreeMap::from([("queues".to_owned(), other)])));
            })),
            ("everything again", NeedClaimState::Pending, 1, 0, Box::new(|| run.claims.resend())),
            ("another key", NeedClaimState::Pending, 1, 0, Box::new(|| {
                bench.keys.replace(SealingKeyPair::generate().unwrap());
            })),
            ("an attempt", NeedClaimState::Pending, 2, 1, Box::new(|| {})),
        ];
        for (what, meanwhile, generation, attempt, ask) in asks {
            bench.provisioner.answering.send_replace(false);
            ask();
            run.take(bench.desired(vec![present(CLAIM, generation, attempt)], None)).await;
            run.sees(what, || calls() == 1).await;
            assert_eq!(run.view(CLAIM).unwrap().state, meanwhile, "{what}");
            bench.provisioner.answering.send_replace(true);
            run.until(what, CLAIM, values).await;
            run.reported().await;
            run.settles(&bench, vec![present(CLAIM, generation, attempt)]).await;
            assert_eq!(calls(), 1, "{what}");
            bench.provisioner.called();
        }
        // Read again at a higher generation that asks for nothing else, it is ready under that one.
        run.take(bench.desired(vec![present(CLAIM, 3, 1)], None)).await;
        run.becomes(NeedClaimState::Ready).await;
        run.settles(&bench, vec![present(CLAIM, 3, 1)]).await;
        assert_eq!(calls(), 0);
    });
}

#[test]
fn what_is_asked_for_during_a_call_waits_for_its_end_and_takes_nothing_of_its_answer() {
    on_thread(|| async {
        let bench = Bench::new().await;
        bench.provisioner.answering.send_replace(false);
        bench.provisioner.answers(|_| (422, json!({ "detail": "no such vhost" }).to_string()));
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![present(CLAIM, 1, 0)], None)).await;
        run.sees("a call", || !bench.provisioner.calls.borrow().is_empty()).await;
        run.take(bench.desired(vec![present(CLAIM, 2, 1)], None)).await;
        let view = run.becomes(NeedClaimState::Pending).await;
        assert_eq!((view.message, bench.provisioner.at_once.get()), (None, 1));
        // The one under way ends, and the next is let to only then.
        let first = Cell::new(true);
        bench.provisioner.answers(move |call| match first.replace(false) {
            true => (422, json!({ "detail": "no such vhost" }).to_string()),
            false => ready(call),
        });
        bench.provisioner.answering.send_replace(true);
        let view = run.until("another state", CLAIM, |view| view.state != NeedClaimState::Pending).await;
        assert_eq!(view.state, NeedClaimState::Ready);
        assert_eq!((bench.provisioner.called().len(), bench.provisioner.most.get()), (2, 1));
    });
}

#[test]
fn a_provisioner_is_asked_four_things_at_once_at_most_while_a_claim_waits_for_it() {
    on_thread(|| async {
        let bench = Bench::new().await;
        // Asleep, it is started for them, and says meanwhile what they wait for.
        let at = bench.provisioner.at;
        bench.driver.alters(|view| view.provisioner = Err("It is asleep.".into()));
        bench.provisioner.answering.send_replace(false);
        let ids: Vec<String> = (0..6).map(|at| format!("clm_b000000{at}")).collect();
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(ids.iter().map(|id| present(id, 1, 0)).collect(), None)).await;
        run.until("why", &ids[0], |view| view.message.as_deref() == Some("It is asleep.")).await;
        assert!(bench.driver.callers.calls(OFFERING));
        bench.driver.alters(|view| view.provisioner = Ok(at));
        run.sees("four", || bench.provisioner.at_once.get() == 4).await;
        bench.provisioner.answering.send_replace(true);
        for id in &ids {
            run.until("made", id, |view| view.state == NeedClaimState::Ready).await;
        }
        assert_eq!((bench.provisioner.called().len(), bench.provisioner.most.get()), (6, 4));
        run.sees("let go of", || !bench.driver.callers.calls(OFFERING)).await;
    });
}

#[test]
fn a_claim_queued_for_a_call_that_hangs_is_judged_meanwhile() {
    on_thread(|| async {
        let bench = Bench::new().await;
        bench.provisioner.answering.send_replace(false);
        let ids: Vec<String> = (0..4).map(|at| format!("clm_b000000{at}")).collect();
        let run = bench.start(Faults::default()).await;
        let holding = || ids.iter().map(|id| present(id, 1, 0));
        run.take(bench.desired(holding().chain([present(CLAIM, 1, 0)]).collect(), None)).await;
        run.sees("four", || bench.provisioner.at_once.get() == 4).await;
        // The fifth is deleted while all four calls hang.
        run.take(bench.desired(holding().chain([absent(2, OFFERING)]).collect(), None)).await;
        run.becomes(NeedClaimState::Deleting).await;
        bench.provisioner.answering.send_replace(true);
        run.becomes(NeedClaimState::Absent).await;
        assert!(bench.provisioner.called().contains(&format!("DELETE {PATH}")));
        assert_eq!(bench.provisioner.most.get(), 4);
    });
}

#[test]
fn a_nul_in_a_provisioner_s_words_reaches_no_report() {
    on_thread(|| async {
        let bench = Bench::new().await;
        bench.provisioner.answers(|call| match call.method.as_str() {
            "GET" => (200, ready(call).1.replace("4.1.0", "4.1\\u0000")),
            _ => (422, json!({ "detail": "no\0 such vhost" }).to_string()),
        });
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![present(CLAIM, 1, 0)], Some("off_aaaaaaaaaa"))).await;
        let view = run.until("its answer", CLAIM, |view| view.message.is_some()).await;
        assert_eq!(view.message.as_deref(), Some("no such vhost"));
        let said = || run.claims.observed_offerings().pop().map(|(_, said)| said);
        run.sees("the offering", || said().is_some()).await;
        let said = said().unwrap();
        assert!(said.version.is_none() && said.message.unwrap().contains("past a bound"));
    });
}

#[test]
fn an_absent_claim_is_deleted_though_it_was_never_known_and_is_absent_only_on_a_204() {
    on_thread(|| async {
        let bench = Bench::new().await;
        // Nobody can be asked where the environment does not run.
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![absent(1, "env_elsewhere")], None)).await;
        let view = run.until("why", CLAIM, |view| view.message.is_some()).await;
        assert_eq!(view.state, NeedClaimState::Deleting);
        assert_eq!(view.message.unwrap(), "The target does not run the offering's app.");

        bench.provisioner.answers(|_| (202, json!({ "message": "dropping the vhost" }).to_string()));
        run.take(bench.desired(vec![absent(2, OFFERING)], None)).await;
        let view = run.until("its answer", CLAIM, |view| view.message.as_deref() == Some("dropping the vhost")).await;
        assert_eq!(view.state, NeedClaimState::Deleting);
        // The offering's next deployment is asked at once.
        bench.provisioner.answers(ready);
        bench.driver.alters(|view| view.deployment_id = "dpl_2".into());
        assert_eq!(run.becomes(NeedClaimState::Absent).await.message, None);
        assert_eq!(bench.provisioner.called(), [format!("DELETE {PATH}"), format!("DELETE {PATH}")]);

        // Come again it says the same of what is still listed, and asks nobody.
        drop(run);
        let run = bench.start(Faults::default()).await;
        run.take(bench.desired(vec![absent(2, OFFERING)], None)).await;
        run.becomes(NeedClaimState::Absent).await;
        run.settles(&bench, vec![absent(2, OFFERING)]).await;
        assert_eq!(bench.provisioner.called(), [""; 0]);
        // Listed no more, it is not told again.
        run.take(bench.desired(Vec::new(), None)).await;
        assert_eq!(run.view(CLAIM), None);
        // Asked for anew, nothing of what it was stands.
        run.take(bench.desired(vec![present(CLAIM, 3, 0)], None)).await;
        run.becomes(NeedClaimState::Ready).await;
        assert_eq!(bench.provisioner.called(), [format!("PUT {PATH}")]);
    });
}

#[test]
fn a_kill_at_any_step_of_a_deletion_is_the_same_deletion_again() {
    on_thread(|| async {
        for (point, calls) in [("claim.calling", 1), ("claim.gone", 2), ("claim.gone_recorded", 1)] {
            let bench = Bench::new().await;
            let died = Rc::new(Cell::new(false));
            let dies = Rc::clone(&died);
            let run = bench.start(Faults::at(move |at| at == point && !dies.replace(true))).await;
            run.take(bench.desired(vec![absent(1, OFFERING)], None)).await;
            run.sees(point, || died.get()).await;
            drop(run);
            let run = bench.start(Faults::default()).await;
            run.take(bench.desired(vec![absent(1, OFFERING)], None)).await;
            run.becomes(NeedClaimState::Absent).await;
            assert_eq!(bench.provisioner.called().len(), calls, "{point}");
        }
    });
}

#[test]
fn an_offering_is_read_once_its_item_names_it_and_after_each_deployment_and_kept_with_why_it_could_not_be() {
    on_thread(|| async {
        let bench = Bench::new().await;
        let run = bench.start(Faults::default()).await;
        run.settles(&bench, Vec::new()).await;
        assert_eq!(bench.provisioner.called(), [""; 0], "it names none");
        let desired = || bench.desired(vec![present("clm_z0000000", 1, 0)], Some("off_aaaaaaaaaa"));
        let said = |run: &Run| run.claims.observed_offerings().pop().map(|(_, said)| said);
        run.take(desired()).await;
        run.sees("an answer", || said(&run).is_some()).await;
        let answered = said(&run).unwrap();
        assert_eq!(answered.r#type.unwrap(), telo_agent_protocol::NeedType {
            module: "example.com/acme".into(),
            name: "QueueAccess".into(),
        });
        assert_eq!((answered.version.as_deref(), answered.external, answered.message), (Some("4.1.0"), Some(true), None));

        // What a report could not carry is one that could not be read.
        bench.provisioner.answers(|call| match call.method.as_str() {
            "GET" => (200, ready(call).1.replace("QueueAccess", "Queue Access")),
            _ => ready(call),
        });
        bench.driver.alters(|view| view.deployment_id = "dpl_2".into());
        run.sees("why", || said(&run).is_some_and(|said| said.message.is_some())).await;
        let failed = said(&run).unwrap();
        assert!(failed.message.unwrap().contains("past a bound") && failed.r#type.is_none());
        bench.provisioner.answers(ready);
        bench.driver.alters(|view| view.deployment_id = "dpl_3".into());
        run.sees("an answer again", || said(&run).is_some_and(|said| said.message.is_none())).await;
        let gets = |called: Vec<String>| called.iter().filter(|call| *call == "GET /v1/offering").count();
        assert_eq!(gets(bench.provisioner.called()), 3);

        // Come again, it says what was said; and nothing of one its item names no more.
        drop(run);
        let run = bench.start(Faults::default()).await;
        run.sees("what was kept", || said(&run).is_some()).await;
        run.settles(&bench, Vec::new()).await;
        assert_eq!(gets(bench.provisioner.called()), 0);
        let mut none = bench.desired(Vec::new(), None);
        if let DesiredEnvironment::Present(environment) = &mut none.deployments[0] {
            environment.generation = 3;
        }
        run.take(none).await;
        run.sees("nothing", || said(&run).is_none()).await;
    });
}
