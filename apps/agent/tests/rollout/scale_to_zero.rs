//! An environment that scales to zero, on the machine and the instances of the rollout tests: whoever visits it
//! connects to where its address leads, as the kernel would lead them.

use telo_agent::driver::{Output, OutputRequest};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::*;

const OTHER: &str = "env_bbbbbbbbbbbbbbbbbbbbbb";
/// An end nothing here comes near.
const WITHIN: Duration = Duration::from_secs(15);

fn asleep(view: &EnvironmentView) -> bool {
    view.scaled_to_zero == Some(true) && view.replicas.ready == 0 && view.instances.is_empty()
}

fn starting(deployment: &Deployment) -> impl Fn(&EnvironmentView) -> bool {
    let id = deployment.id.clone();
    move |view| view.instances.iter().any(|one| one.deployment_id == id && one.state == InstanceState::Starting)
}

fn code_of(view: &EnvironmentView) -> Option<&str> {
    view.scaling.as_ref().map(|scaling| scaling.code.as_str())
}

/// Connects as whoever asks for the environment does, whether it is held or not.
async fn visit(bench: &Bench, running: &Running) -> TcpStream {
    let (service, port, to) = {
        let filtered = bench.world.filtered.borrow();
        let service = &filtered.services[ENVIRONMENT];
        let (port, to) = service.ports.first_key_value().unwrap();
        (service.address, *port, to[0])
    };
    *bench.world.opened.borrow_mut().entry((service, port, Whose::TheMachines)).or_default() += 1;
    running.tasks.run_until(TcpStream::connect(to)).await.unwrap()
}

/// Which deployment's instance answers, which speaks first; nothing where the connection is closed.
async fn answer(running: &Running, visitor: &mut TcpStream) -> String {
    let mut said = Vec::new();
    let line = async {
        let mut byte = [0; 1];
        while visitor.read(&mut byte).await.unwrap() == 1 && byte[0] != b'\n' {
            said.push(byte[0]);
        }
    };
    running.tasks.run_until(timeout(WITHIN, line)).await.expect("nobody answers and nobody closes");
    String::from_utf8(said).unwrap()
}

/// Waits until nothing listens at an address any more: the agent lets go of it only after it has led the
/// environment's connections elsewhere, so one that comes in between is still taken.
async fn refuses(running: &Running, at: &str) {
    let refused = async {
        while TcpStream::connect(at).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    running.tasks.run_until(timeout(WITHIN, refused)).await.expect("the agent listens still");
}

/// Whether the environment's address leads to the agent itself.
fn held(bench: &Bench) -> bool {
    let led = bench.led();
    !led.is_empty() && led.iter().all(|to| to.starts_with("127.0.0.1:"))
}

fn starts(log: &[String], deployment: &Deployment) -> usize {
    log.iter().filter(|line| **line == format!("start {}", deployment.id)).count()
}

/// A bench whose environments are stopped a moment after nobody uses them.
fn quick(pool: u8) -> Bench {
    let timing = Timing { idle_after: Duration::from_millis(200), look_every: Duration::from_millis(20) };
    Bench { timing, ..Bench::new(pool) }
}

/// An environment that ran `deployment` and sleeps.
async fn sleeping(bench: &mut Bench, running: &Running, deployment: &Deployment) {
    bench.ask(running, |wanted| (wanted.deployment, wanted.scale_to_zero) = (Some(deployment.clone()), true)).await;
    bench.until(running, "asleep", asleep).await;
    assert!(held(bench) && bench.world.running().is_empty());
}

#[test]
fn it_sleeps_once_nobody_uses_it_and_a_connection_starts_every_instance_it_is_asked_for() {
    on_thread(|| async {
        let mut bench = quick(130);
        let running = bench.start(Faults::default()).await;
        let first = deployment("1", false);
        bench.world.visitors.set(1);
        bench.ask(&running, |wanted| (wanted.deployment, wanted.scale_to_zero) = (Some(first.clone()), true)).await;
        let view = bench.until(&running, "the first", serves(&first, 1)).await;
        assert_eq!(view.scaled_to_zero, Some(false));
        // Somebody is connected and says nothing, for several times as long as it may be quiet.
        let looks = bench.world.looks.get();
        bench.until(&running, "looked at", |_| bench.world.looks.get() > looks + 40).await;
        assert_eq!(bench.led(), bench.addresses());
        bench.log();

        bench.world.visitors.set(0);
        let view = bench.until(&running, "asleep", asleep).await;
        assert_eq!((view.replicas.wanted, view.health, view.scaling), (1, EnvironmentHealth::Healthy, None));
        // Its connections are held before anything is told to stop.
        let log = bench.log();
        assert!(log[0].starts_with("lead 8080 127.0.0.1:"), "{log:?}");
        assert_eq!(log[1..], [format!("stop {}", first.id)]);

        // Another count of them starts none.
        bench.ask(&running, |wanted| wanted.replicas = 2).await;
        bench.until(&running, "two asked for", |view| view.replicas.wanted == 2 && asleep(view)).await;
        assert_eq!(bench.log(), Vec::<String>::new());

        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, first.id);
        let view = bench.until(&running, "both", serves(&first, 2)).await;
        assert_eq!((view.scaled_to_zero, starts(&bench.log(), &first)), (Some(false), 2));
        // Whoever comes now goes to an instance, and not through the agent.
        bench.until(&running, "both are led to", |_| bench.led() == bench.addresses()).await;
        // The one that was held is carried until it ends, and keeps it running until then.
        let looks = bench.world.looks.get();
        bench.until(&running, "looked at", |_| bench.world.looks.get() > looks + 40).await;
        assert_eq!(bench.world.running().len(), 2);
        drop(visitor);
        bench.until(&running, "asleep again", asleep).await;
    });
}

#[test]
fn whoever_comes_before_the_last_instance_stopped_keeps_it() {
    on_thread(|| async {
        let mut bench = quick(131);
        let running = bench.start(Faults::default()).await;
        let mut first = deployment("1", false);
        first.timeouts.drain_seconds = 30;
        bench.ask(&running, |wanted| (wanted.deployment, wanted.scale_to_zero) = (Some(first.clone()), true)).await;
        bench.until(&running, "its connections are held", |_| held(&bench)).await;
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, first.id);
        let view = bench.until(&running, "as it was", |_| bench.led() == bench.addresses()).await;
        assert!(serves(&first, 1)(&view), "{view:#?}");
        let log = bench.log();
        assert!(starts(&log, &first) == 1 && !log.contains(&format!("stop {}", first.id)), "{log:?}");
    });
}

#[test]
fn a_start_goes_on_without_who_asked_for_it_and_answers_whoever_comes_next() {
    on_thread(|| async {
        let mut bench = quick(132);
        let running = bench.start(Faults::default()).await;
        let mut first = deployment("1", false);
        first.timeouts.start_seconds = 30;
        sleeping(&mut bench, &running, &first).await;
        bench.log();
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
        drop(visit(&bench, &running).await);
        bench.until(&running, "it starts", starting(&first)).await;
        let mut next = visit(&bench, &running).await;
        bench.world.go.send_replace(true);
        assert_eq!(answer(&running, &mut next).await, first.id);
        assert_eq!(starts(&bench.log(), &first), 1);
        // With one instance and nothing else asking for a step, it is quiet from its start on.
        drop(next);
        bench.until(&running, "asleep again", asleep).await;
    });
}

#[test]
fn a_failed_start_closes_what_is_held_and_is_told_until_one_succeeds() {
    on_thread(|| async {
        for (at, (does, code, says)) in [
            (Does::Nothing, "rollout_timeout", "within 2 seconds"),
            (Does::Refused, "instance_start_failed", "could not be started"),
            (Does::Ends(3), "rollout_failed", "exit code 3"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut bench = quick(133 + u8::try_from(at).unwrap());
            let running = bench.start(Faults::default()).await;
            let first = deployment("1", false);
            sleeping(&mut bench, &running, &first).await;
            bench.world.does.borrow_mut().insert(first.id.clone(), does);
            let mut visitor = visit(&bench, &running).await;
            assert_eq!(answer(&running, &mut visitor).await, "", "{code}");
            let failed_at = Instant::now();
            let view = bench.until(&running, code, |view| asleep(view) && view.scaling.is_some()).await;
            assert_eq!((code_of(&view), view.replicas.wanted), (Some(code), 1));
            assert!(view.scaling.unwrap().message.contains(says), "{code}");
            assert_eq!(view.deployment.unwrap().status, DeploymentProgress::Healthy, "{code}");

            // The next start waits its pause, with who asks for it held; the failure stays told until it succeeds.
            bench.log();
            bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
            let mut visitor = visit(&bench, &running).await;
            let view = bench.until(&running, "it starts again", starting(&first)).await;
            assert!(failed_at.elapsed() > Duration::from_millis(900), "{:?}", failed_at.elapsed());
            assert_eq!((view.scaled_to_zero, code_of(&view)), (Some(true), Some(code)));
            bench.world.go.send_replace(true);
            assert_eq!(answer(&running, &mut visitor).await, first.id);
            let view = bench.until(&running, "it runs", serves(&first, 1)).await;
            assert_eq!((view.scaled_to_zero, view.scaling), (Some(false), None), "{code}");
        }
    });
}

#[test]
fn a_deployment_into_its_sleep_is_the_start_its_connections_wait_for() {
    on_thread(|| async {
        for (alone, pool) in [(false, 136), (true, 137)] {
            let mut bench = quick(pool);
            let running = bench.start(Faults::default()).await;
            let (first, mut second) = (deployment("1", alone), deployment("2", alone));
            sleeping(&mut bench, &running, &first).await;
            // Being healthy takes longer from here on than being ready.
            drop(running);
            bench.healthy_for = Duration::from_secs(3);
            let running = bench.start(Faults::default()).await;
            bench.log();
            second.timeouts.start_seconds = 30;
            bench.world.does.borrow_mut().insert(second.id.clone(), Does::Waits);
            bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
            bench.until(&running, "the second starts", starting(&second)).await;
            let mut visitor = visit(&bench, &running).await;
            bench.world.go.send_replace(true);
            assert_eq!(answer(&running, &mut visitor).await, second.id);
            let view = bench.until(&running, "it takes connections", |view| view.replicas.ready == 1).await;
            assert_eq!(view.deployment.unwrap().status, DeploymentProgress::Progressing);
            assert_eq!((view.scaled_to_zero, bench.led()), (Some(false), bench.addresses()));
            bench.until(&running, "the second", serves(&second, 1)).await;
            assert_eq!(starts(&bench.log(), &first), 0);
        }
    });
}

#[test]
fn a_deployment_that_fails_leaves_it_asleep_and_the_next_connection_starts_what_served() {
    on_thread(|| async {
        for (alone, pool) in [(false, 138), (true, 139)] {
            let mut bench = quick(pool);
            let running = bench.start(Faults::default()).await;
            let (first, second) = (deployment("1", alone), deployment("2", alone));
            sleeping(&mut bench, &running, &first).await;
            bench.log();
            bench.world.does.borrow_mut().insert(second.id.clone(), Does::Nothing);
            bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
            bench.until(&running, "the second starts", starting(&second)).await;
            let mut visitor = visit(&bench, &running).await;
            assert_eq!(answer(&running, &mut visitor).await, "");
            // Told of the deployment, and not of the environment's scale.
            let view = bench.until(&running, "it sleeps on", |view| asleep(view) && failed("rollout_timeout")(view)).await;
            assert_eq!(view.scaling, None);
            assert_eq!(starts(&bench.log(), &first), 0);
            let (mut visitor, asked) = (visit(&bench, &running).await, Instant::now());
            assert_eq!(answer(&running, &mut visitor).await, first.id);
            assert!(asked.elapsed() < Duration::from_secs(1), "a deployment adds no pause: {:?}", asked.elapsed());
        }
    });
}

#[test]
fn connections_are_held_again_before_a_deployment_that_took_them_is_stopped() {
    on_thread(|| async {
        let mut bench = quick(140);
        let running = bench.start(Faults::default()).await;
        let (first, second) = (deployment("1", false), deployment("2", false));
        sleeping(&mut bench, &running, &first).await;
        drop(running);
        // It is ready, and never for long enough.
        bench.healthy_for = Duration::from_secs(60);
        let running = bench.start(Faults::default()).await;
        bench.log();
        bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
        bench.until(&running, "it takes connections", |_| bench.led() == bench.addresses() && !held(&bench)).await;
        let view = bench.until(&running, "it sleeps on", |view| asleep(view) && failed("rollout_timeout")(view)).await;
        assert_eq!(view.scaling, None);
        let log = bench.log();
        let [.., led, stopped] = &log[..] else { panic!("{log:?}") };
        assert!(led.starts_with("lead 8080 127.0.0.1:") && *stopped == format!("stop {}", second.id), "{log:?}");
    });
}

#[test]
fn the_failure_of_an_old_start_is_told_only_while_it_sleeps_and_not_while_a_deployment_takes_its_connections() {
    on_thread(|| async {
        let mut bench = quick(164);
        let running = bench.start(Faults::default()).await;
        let (first, second) = (deployment("1", false), deployment("2", false));
        sleeping(&mut bench, &running, &first).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Ends(3));
        let _visitor = visit(&bench, &running).await;
        bench.until(&running, "a failure", |view| asleep(view) && view.scaling.is_some()).await;
        drop(running);
        // The deployment is ready, and never for long enough.
        bench.healthy_for = Duration::from_secs(60);
        let running = bench.start(Faults::default()).await;
        bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
        let view = bench.until(&running, "it takes", |view| view.replicas.ready == 1 && view.scaled_to_zero == Some(false)).await;
        assert_eq!(view.scaling, None);
    });
}

#[test]
fn a_deployment_replaces_a_start_and_takes_what_it_held() {
    on_thread(|| async {
        for (alone, pool) in [(false, 141), (true, 142)] {
            let mut bench = quick(pool);
            let running = bench.start(Faults::default()).await;
            let (mut first, second) = (deployment("1", alone), deployment("2", alone));
            first.timeouts.start_seconds = 30;
            sleeping(&mut bench, &running, &first).await;
            bench.log();
            bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
            let mut visitor = visit(&bench, &running).await;
            bench.until(&running, "the first starts", starting(&first)).await;
            bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
            assert_eq!(answer(&running, &mut visitor).await, second.id);
            let log = bench.log();
            let order = log.iter().filter(|line| !line.starts_with("lead")).cloned().collect::<Vec<_>>();
            let expected =
                [format!("start {}", first.id), format!("stop {}", first.id), format!("start {}", second.id)];
            assert_eq!(order, expected);
        }
    });
}

#[test]
fn an_agent_that_comes_again_finds_what_sleeps_asleep_and_ends_a_start_cut_short() {
    on_thread(|| async {
        let mut bench = quick(143);
        let first = deployment("1", false);
        let running = bench.start(Faults::default()).await;
        sleeping(&mut bench, &running, &first).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Ends(3));
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, "");
        let before = bench.until(&running, "a failure", |view| asleep(view) && view.scaling.is_some()).await;
        let led = bench.led();
        drop(running);

        // The machine started again as well: the packet filter holds nothing.
        bench.world.filtered.take();
        bench.log();
        let running = bench.start(Faults::default()).await;
        let view = bench.until(&running, "asleep still", |view| asleep(view) && held(&bench)).await;
        assert_eq!((view.scaling, bench.led()), (before.scaling, led.clone()));
        assert_eq!(starts(&bench.log(), &first), 0);

        first_starts_and_is_cut_short(&mut bench, running, &first).await;
        let running = bench.start(Faults::default()).await;
        bench.until(&running, "asleep again", |view| asleep(view) && bench.world.made.borrow().is_empty()).await;
        assert_eq!(bench.led(), led);
        let log = bench.log();
        assert_eq!((starts(&log, &first), log.contains(&format!("stop {}", first.id))), (0, true));
        bench.world.go.send_replace(true);
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, first.id);
    });
}

/// The agent ends while it starts `first` for a connection.
async fn first_starts_and_is_cut_short(bench: &mut Bench, running: Running, first: &Deployment) {
    bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
    let _visitor = visit(bench, &running).await;
    bench.until(&running, "it starts", starting(first)).await;
    drop(running);
    bench.log();
}

#[test]
fn without_the_setting_it_starts_at_once_and_the_machine_s_limit_is_over_it() {
    on_thread(|| async {
        let mut bench = quick(144);
        let first = deployment("1", false);
        // Nobody asked for it: the machine's operator requires it.
        bench.limits = "limits: { scaleToZero: required }".into();
        let running = bench.start(Faults::default()).await;
        bench.ask(&running, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "asleep", asleep).await;
        drop(running);
        bench.limits.clear();
        let running = bench.start(Faults::default()).await;
        bench.until(&running, "it runs, with nobody asking", serves(&first, 1)).await;

        bench.ask(&running, |wanted| wanted.scale_to_zero = true).await;
        bench.until(&running, "asleep", asleep).await;
        let activator = bench.led()[0].clone();
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        let view = bench.until(&running, "it runs again", serves(&first, 1)).await;
        assert_eq!((view.scaled_to_zero, bench.led()), (Some(false), bench.addresses()));
        // And nothing of the agent's listens for it.
        refuses(&running, &activator).await;
    });
}

#[test]
fn suspended_it_wakes_on_no_connection_and_resumed_it_runs() {
    on_thread(|| async {
        let mut bench = quick(145);
        let running = bench.start(Faults::default()).await;
        let first = deployment("1", false);
        sleeping(&mut bench, &running, &first).await;
        let activator = bench.led()[0].clone();
        bench.log();
        bench.ask(&running, |wanted| wanted.suspended = true).await;
        let view = bench.until(&running, "suspended", |view| view.state == EnvironmentState::Suspended).await;
        assert_eq!(view.scaled_to_zero, Some(false));
        assert!(bench.led().is_empty(), "{:?}", bench.led());
        refuses(&running, &activator).await;
        assert_eq!(starts(&bench.log(), &first), 0);
        // Somebody is there as it starts, which is quiet otherwise.
        bench.world.visitors.set(1);
        bench.ask(&running, |wanted| wanted.suspended = false).await;
        bench.until(&running, "it runs", serves(&first, 1)).await;
        bench.world.visitors.set(0);
        bench.until(&running, "asleep again", asleep).await;
    });
}

#[test]
fn one_with_no_address_sleeps_until_it_is_deployed_again() {
    on_thread(|| async {
        let mut bench = quick(146);
        // It has no visitor to stay up for while it is looked at.
        bench.timing.idle_after = Duration::from_secs(1);
        let running = bench.start(Faults::default()).await;
        let (first, again) = (deployment("1", false), deployment("2", false));
        bench.ask(&running, |wanted| (wanted.routed, wanted.scale_to_zero, wanted.deployment) = (false, true, Some(first)))
            .await;
        bench.until(&running, "asleep", asleep).await;
        bench.ask(&running, |wanted| wanted.deployment = Some(again.clone())).await;
        bench.until(&running, "it runs", serves(&again, 1)).await;
        bench.until(&running, "asleep again", asleep).await;
    });
}

/// Another environment than the one, running `deployment` with no address.
fn other(bench: &Bench, deployment: &Deployment) -> PresentEnvironment {
    let wanted = Wanted { deployment: Some(deployment.clone()), routed: false, scale_to_zero: true, ..bench.wanted.clone() };
    let Some(DesiredEnvironment::Present(mut other)) = wanted.desired().deployments.pop() else { unreachable!() };
    (other.environment_id, other.generation) = (OTHER.into(), 1);
    other
}

/// Asks for the one and another beside it.
async fn ask_both(bench: &mut Bench, running: &Running, change: impl FnOnce(&mut Wanted), other: PresentEnvironment) {
    bench.wanted.generation += 1;
    change(&mut bench.wanted);
    let mut desired = bench.wanted.desired();
    desired.deployments.push(DesiredEnvironment::Present(other));
    let changed = running.holdings.take(&desired).await.unwrap();
    running.tasks.run_until(async { running.machine.apply(&changed) }).await;
}

fn other_is(running: &Running, is_so: impl Fn(&EnvironmentView) -> bool) -> bool {
    running.machine.environment(OTHER).is_some_and(|view| is_so(&view))
}

#[test]
fn a_version_no_connection_can_start_is_never_stopped() {
    on_thread(|| async {
        let mut bench = quick(147);
        // Its one port is no TCP port, and another's of another closure is.
        std::fs::write(bench.state.path().join("closures").join(&CLOSURE[7..]).join("closure.json"), closure_document("udp"))
            .unwrap();
        let first = deployment("1", false);
        let mut second = deployment("2", false);
        let closure = format!("sha256:{}", "b".repeat(64));
        second.closure = ClosureReference { key: closure.clone(), digest: closure.clone(), bytes: 1, missing: false };
        let directory = bench.state.path().join("closures").join(&closure[7..]);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("closure.json"), closure_document("tcp")).unwrap();
        let running = bench.start(Faults::default()).await;
        let other = other(&bench, &second);
        let ask = |wanted: &mut Wanted| (wanted.deployment, wanted.scale_to_zero) = (Some(first.clone()), true);
        ask_both(&mut bench, &running, ask, other.clone()).await;
        bench.until(&running, "the first", serves(&first, 1)).await;
        bench.until(&running, "the other sleeps", |_| other_is(&running, asleep)).await;
        // From here on the other is quiet for as long as it may once more, which the first was longer.
        let runs = PresentEnvironment { scale_to_zero: None, generation: 2, ..other.clone() };
        ask_both(&mut bench, &running, |_| {}, runs).await;
        bench.until(&running, "the other runs", |_| other_is(&running, serves(&second, 1))).await;
        ask_both(&mut bench, &running, |_| {}, PresentEnvironment { generation: 3, ..other }).await;
        let view = bench.until(&running, "the other sleeps again", |_| other_is(&running, asleep)).await;
        assert!(serves(&first, 1)(&view), "{view:#?}");
        assert_eq!((view.scaled_to_zero, view.scaling), (Some(false), None));
    });
}

#[test]
fn what_sleeps_keeps_its_room_and_wakes_where_another_finds_none() {
    on_thread(|| async {
        let mut bench = quick(148);
        let running = bench.start(Faults::default()).await;
        let (first, mut second) = (deployment("1", false), deployment("2", false));
        // With the one more of a rollout, all the machine has.
        bench.wanted.replicas = 7;
        sleeping(&mut bench, &running, &first).await;
        second.resources.memory_mib = 1024;
        let other = PresentEnvironment { replicas: 1, ..other(&bench, &second) };
        ask_both(&mut bench, &running, |_| {}, other).await;
        bench.until(&running, "no room", |_| other_is(&running, failed("capacity_exceeded"))).await;
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, first.id);
        bench.until(&running, "all of them", serves(&first, 7)).await;
    });
}

#[test]
fn its_output_at_zero_ends_or_goes_on_with_what_the_next_connection_starts() {
    on_thread(|| async {
        let mut bench = quick(149);
        let running = bench.start(Faults::default()).await;
        let first = deployment("1", false);
        sleeping(&mut bench, &running, &first).await;
        bench.log();
        let request = |follow| OutputRequest {
            environment_id: ENVIRONMENT.into(),
            follow,
            since: None,
            until: None,
            tail: None,
            instances: None,
        };
        let next = |output: Output| match output {
            Output::End(code, _) => format!("end {code:?}"),
            Output::Live => "live".to_owned(),
            Output::Instance { deployment_id, state, .. } => format!("{state:?} {deployment_id}"),
            other => format!("{other:?}"),
        };
        running
            .tasks
            .run_until(async {
                let mut whole = running.machine.output(request(false)).await;
                assert_eq!(next(whole.recv().await.unwrap()), "end Complete");
            })
            .await;
        let mut followed = running.tasks.run_until(running.machine.output(request(true))).await;
        let live = running.tasks.run_until(followed.recv()).await.unwrap();
        assert_eq!(next(live), "live");
        assert_eq!(starts(&bench.log(), &first), 0);
        let _visitor = visit(&bench, &running).await;
        let came = running.tasks.run_until(timeout(WITHIN, followed.recv())).await.unwrap().unwrap();
        assert_eq!(next(came), format!("Running {}", first.id));
    });
}

#[test]
fn an_environment_started_at_once_for_want_of_the_setting_tells_why_its_instances_do_not_come_up_until_one_does() {
    for (does, code, pool) in [
        (Does::Ends(3), "rollout_failed", 160),
        (Does::Nothing, "rollout_timeout", 161),
        (Does::Refused, "instance_start_failed", 162),
    ] {
        on_thread(|| async move {
            let mut bench = quick(pool);
            let running = bench.start(Faults::default()).await;
            let first = deployment("1", false);
            sleeping(&mut bench, &running, &first).await;
            bench.world.does.borrow_mut().insert(first.id.clone(), does);
            bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
            let view = bench.until(&running, code, |view| code_of(view) == Some(code)).await;
            assert_eq!(view.scaled_to_zero, Some(false), "{code}");
            // A kill leaves it as it is: it goes on, and says why still.
            drop(running);
            let running = bench.start(Faults::default()).await;
            bench.until(&running, "told again", |view| code_of(view) == Some(code)).await;
            if does == Does::Nothing {
                // What runs and is never ready stays as it is.
                return;
            }
            bench.world.does.borrow_mut().insert(first.id.clone(), Does::Serves);
            let view = bench.until(&running, "it runs", serves(&first, 1)).await;
            assert_eq!(view.scaling, None, "{code}");
            // Nothing of it is left to tell once it runs, nor once it is asleep again.
            bench.ask(&running, |wanted| wanted.scale_to_zero = true).await;
            let view = bench.until(&running, "asleep", asleep).await;
            assert_eq!(view.scaling, None, "{code}");
        });
    }
}

#[test]
fn two_failures_that_differ_leave_the_restart_pause_as_it_is() {
    on_thread(|| async {
        let mut bench = quick(170);
        let first = deployment("1", false);
        let running = bench.start(Faults::default()).await;
        sleeping(&mut bench, &running, &first).await;
        drop(running);
        // An instance that ends and one that cannot be started tell two failures, one after the other.
        let (world, starting) = (Rc::clone(&bench.world), Rc::new(Cell::new(0)));
        let counted = Rc::clone(&starting);
        let id = first.id.clone();
        let faults = Faults::at(move |point| {
            if point == "instance.starting" {
                counted.set(counted.get() + 1);
                let does = if counted.get() == 1 { Does::Ends(3) } else { Does::Refused };
                world.does.borrow_mut().insert(id.clone(), does);
            }
            false
        });
        let running = bench.start(faults).await;
        bench.ask(&running, |wanted| (wanted.replicas, wanted.scale_to_zero) = (2, false)).await;
        bench.until(&running, "it is told why", |view| code_of(view).is_some()).await;
        running.tasks.run_until(tokio::time::sleep(Duration::from_secs(2))).await;
        assert!(starting.get() < 8, "{} starts", starting.get());
    });
}

#[test]
fn an_instance_that_answers_and_ends_before_it_is_healthy_is_a_failed_start_that_holds_nobody() {
    on_thread(|| async {
        let mut bench = quick(171);
        let running = bench.start(Faults::default()).await;
        let first = deployment("1", false);
        sleeping(&mut bench, &running, &first).await;
        drop(running);
        bench.healthy_for = Duration::from_secs(5);
        let running = bench.start(Faults::default()).await;
        bench.until(&running, "asleep", |view| asleep(view) && held(&bench)).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "it starts", starting(&first)).await;
        bench.world.go.send_replace(true);
        // It answers for its health, and is not yet healthy.
        running.tasks.run_until(tokio::time::sleep(Duration::from_millis(500))).await;
        assert_eq!(bench.led(), bench.addresses());
        let id = bench.world.made.borrow().keys().next().cloned().unwrap();
        bench.world.end(&id, 3);
        let view = bench.until(&running, "it is told why", |view| code_of(view) == Some("rollout_failed")).await;
        assert_eq!(view.scaled_to_zero, Some(false));
        bench.until(&running, "nobody is held", |_| !held(&bench)).await;
    });
}

#[test]
fn an_instance_that_is_ready_in_time_is_not_late_for_not_being_healthy_yet() {
    on_thread(|| async {
        let mut bench = quick(173);
        let running = bench.start(Faults::default()).await;
        let mut first = deployment("1", false);
        first.timeouts.start_seconds = 2;
        sleeping(&mut bench, &running, &first).await;
        drop(running);
        bench.healthy_for = Duration::from_secs(5);
        let running = bench.start(Faults::default()).await;
        bench.until(&running, "asleep", |view| asleep(view) && held(&bench)).await;
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "it starts", starting(&first)).await;
        running.tasks.run_until(tokio::time::sleep(Duration::from_secs(3))).await;
        let view = bench.until(&running, "it is seen", |_| true).await;
        assert_eq!((view.scaled_to_zero, code_of(&view)), (Some(false), None));
        let view = bench.until(&running, "healthy", serves(&first, 1)).await;
        assert_eq!(code_of(&view), None);
    });
}

#[test]
fn an_agent_that_comes_again_while_a_start_goes_on_holds_who_visits_until_it_answers() {
    on_thread(|| async {
        let mut bench = quick(172);
        let running = bench.start(Faults::default()).await;
        let mut first = deployment("1", false);
        first.timeouts.start_seconds = 30;
        sleeping(&mut bench, &running, &first).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Waits);
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "it starts", starting(&first)).await;
        drop(running);
        let running = bench.start(Faults::default()).await;
        bench.until(&running, "its connections are held", |_| held(&bench)).await;
        let mut visitor = visit(&bench, &running).await;
        bench.world.go.send_replace(true);
        assert_eq!(answer(&running, &mut visitor).await, first.id);
    });
}

#[test]
fn a_start_that_fails_at_once_is_forgotten_by_a_deployment_a_suspension_and_the_setting_coming_back() {
    on_thread(|| async {
        let mut bench = quick(163);
        let running = bench.start(Faults::default()).await;
        let (first, second) = (deployment("1", false), deployment("2", false));
        sleeping(&mut bench, &running, &first).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Ends(3));
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "failing", |view| code_of(view) == Some("rollout_failed")).await;
        bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
        let view = bench.until(&running, "deployed", serves(&second, 1)).await;
        assert_eq!(view.scaling, None);
        bench.ask(&running, |wanted| wanted.scale_to_zero = true).await;
        bench.until(&running, "asleep", asleep).await;
        bench.world.does.borrow_mut().insert(second.id.clone(), Does::Ends(3));
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "failing again", |view| code_of(view) == Some("rollout_failed")).await;
        bench.ask(&running, |wanted| wanted.scale_to_zero = true).await;
        let view = bench.until(&running, "asleep once more", asleep).await;
        assert_eq!(view.scaling, None);
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "failing a third time", |view| code_of(view) == Some("rollout_failed")).await;
        bench.ask(&running, |wanted| wanted.suspended = true).await;
        let view = bench.until(&running, "suspended", |view| view.state == EnvironmentState::Suspended).await;
        assert_eq!(view.scaling, None);
    });
}

#[test]
fn a_start_that_fails_closes_what_it_held_and_leads_no_visitor_to_the_activator_again() {
    on_thread(|| async {
        let mut bench = quick(166);
        let running = bench.start(Faults::default()).await;
        let mut first = deployment("1", false);
        first.timeouts.start_seconds = 1;
        sleeping(&mut bench, &running, &first).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Nothing);
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, "");
        let view = running.machine.environment(ENVIRONMENT).unwrap();
        assert_eq!(code_of(&view), Some("rollout_timeout"));
        // Nothing is ready to lead to, and nothing leads to the activator.
        bench.until(&running, "led as an always-on app's", |_| !held(&bench)).await;
    });
}

#[test]
fn a_start_a_deployment_interrupts_and_fails_is_judged_again_for_what_serves() {
    for (pool, deployed_first) in [(167, false), (168, true)] {
        on_thread(|| async move {
            let mut bench = quick(pool);
            let running = bench.start(Faults::default()).await;
            let (mut first, mut second) = (deployment("1", false), deployment("2", false));
            (first.timeouts.start_seconds, second.timeouts.start_seconds) = (1, 2);
            sleeping(&mut bench, &running, &first).await;
            bench.world.does.borrow_mut().insert(first.id.clone(), Does::Nothing);
            if deployed_first {
                // The deployment is under way when the setting goes out of force, and fails after it.
                bench.world.does.borrow_mut().insert(second.id.clone(), Does::Nothing);
                bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
                bench.until(&running, "the second starts", starting(&second)).await;
                bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
                // A rollout's own state is shown meanwhile, and nothing of the start under it.
                assert_eq!(code_of(&running.machine.environment(ENVIRONMENT).unwrap()), None);
            } else {
                // The deployment arrives before the start failed, and fails by itself.
                bench.world.does.borrow_mut().insert(second.id.clone(), Does::Ends(3));
                bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
                bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
            }
            bench.until(&running, "it is told why", |view| code_of(view) == Some("rollout_timeout")).await;
            let view = running.machine.environment(ENVIRONMENT).unwrap();
            assert!(view.deployment.is_some_and(|last| last.outcome.is_some()));
            assert_eq!(view.serving.map(|serving| serving.deployment_id), Some(first.id.clone()));
        });
    }
}

#[test]
fn an_agent_that_comes_again_past_start_seconds_counts_them_from_when_it_took_the_start_up() {
    on_thread(|| async {
        let mut bench = quick(169);
        let running = bench.start(Faults::default()).await;
        let mut first = deployment("1", false);
        first.timeouts.start_seconds = 3;
        sleeping(&mut bench, &running, &first).await;
        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Nothing);
        bench.ask(&running, |wanted| wanted.scale_to_zero = false).await;
        bench.until(&running, "it starts", starting(&first)).await;
        drop(running);
        tokio::time::sleep(Duration::from_millis(3500)).await;
        let again = Instant::now();
        let running = bench.start(Faults::default()).await;
        bench.until(&running, "it is late", |view| code_of(view) == Some("rollout_timeout")).await;
        // Counted from before the agent was gone, it is late at once.
        assert!(again.elapsed() >= Duration::from_millis(2900), "late after {:?}", again.elapsed());
    });
}

/// An agent that is killed at a point, where there is one, and what it passed until then.
#[derive(Clone, Default)]
struct Killed {
    died: Rc<Cell<bool>>,
    passed: Rc<RefCell<Vec<String>>>,
}

impl Killed {
    fn at(point: Option<&str>) -> (Self, Faults) {
        let me = Self::default();
        let (killed, at) = (me.clone(), point.map(str::to_owned));
        let faults = Faults::at(move |point| {
            if !killed.died.get() && !killed.has_passed(point) {
                killed.passed.borrow_mut().push(point.to_owned());
            }
            // Killed, it reaches nothing further either.
            killed.died.set(killed.died.get() || at.as_deref() == Some(point));
            killed.died.get()
        });
        (me, faults)
    }

    fn has_passed(&self, point: &str) -> bool {
        self.passed.borrow().iter().any(|passed| passed == point)
    }
}

/// Runs an environment that sleeps and is then asked for, whose start does as `does` says, with an agent that is
/// killed at `kill`; every point the agent passed. Another agent then finds it as it is, has it asleep with
/// nothing left, and starts it for the next connection.
fn cycle(does: Does, kill: Option<&str>, pool: u8) -> Vec<String> {
    let what = format!("{does:?} killed at {kill:?}");
    let ((killed, faults), dies) = (Killed::at(kill), kill.is_some());
    let passed = Rc::clone(&killed.passed);
    on_thread(|| async move {
        let mut bench = quick(pool);
        let first = deployment("1", false);
        let running = bench.start(Faults::default()).await;
        bench.ask(&running, |wanted| wanted.deployment = Some(first.clone())).await;
        bench.until(&running, "the first", serves(&first, 1)).await;
        drop(running);
        bench.world.does.borrow_mut().insert(first.id.clone(), does);

        let running = bench.start(faults).await;
        bench.ask(&running, |wanted| wanted.scale_to_zero = true).await;
        bench.until(&running, "asleep", |view| asleep(view) || killed.died.get()).await;
        let _visitor = if killed.died.get() { None } else { Some(visit(&bench, &running).await) };
        let over = if does == Does::Serves { "sleep.over" } else { "wake.leaving" };
        let is_over = |_: &EnvironmentView| if dies { killed.died.get() } else { killed.has_passed(over) };
        bench.until(&running, &what, is_over).await;
        drop(running);

        bench.world.does.borrow_mut().insert(first.id.clone(), Does::Serves);
        let running = bench.start(Faults::default()).await;
        bench.until(&running, &format!("{what}: asleep"), |view| asleep(view) && held(&bench)).await;
        assert!(bench.world.made.borrow().is_empty(), "{what}");
        let left = std::fs::read_dir(bench.state.path().join("instances")).unwrap().count();
        assert_eq!(left, 0, "{what}");
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, first.id, "{what}");
        let view = bench.until(&running, &format!("{what}: it runs"), serves(&first, 1)).await;
        assert_eq!((view.scaled_to_zero, view.scaling), (Some(false), None), "{what}");
        assert_eq!(bench.led(), bench.addresses(), "{what}");
    });
    passed.take()
}

#[test]
fn a_kill_at_any_step_of_going_to_sleep_and_of_waking_leaves_it_asleep_and_the_next_connection_starts_it() {
    for (does, pool, points) in [
        (
            Does::Serves,
            154,
            &["activator.recorded", "sleep.begun", "drain.begun", "sleep.recorded", "instance.started", "sleep.over"][..],
        ),
        (Does::Ends(3), 155, &["sleep.recorded", "instance.started", "wake.failing", "wake.failed", "wake.leaving"][..]),
    ] {
        let passed = cycle(does, None, pool);
        for point in points {
            assert!(passed.iter().any(|of| of == point), "{point} of {passed:?}");
        }
        for point in passed {
            cycle(does, Some(&point), pool);
        }
    }
}

#[test]
fn an_agent_killed_while_it_drains_an_idle_app_finds_its_instance_kept_and_not_stopped_on_return() {
    on_thread(|| async {
        let mut bench = quick(165);
        let first = deployment("1", false);
        let (killed, faults) = Killed::at(Some("drain.begun"));
        let running = bench.start(faults).await;
        bench.ask(&running, |wanted| (wanted.deployment, wanted.scale_to_zero) = (Some(first.clone()), true)).await;
        bench.until(&running, "it drains", |_| killed.died.get()).await;
        drop(running);
        // The agent that comes back finds the connections nothing holds and the instance leaving.
        bench.timing = Timing::default();
        bench.log();
        let running = bench.start(Faults::default()).await;
        let view = bench.until(&running, "it serves", serves(&first, 1)).await;
        assert_eq!(view.instances[0].state, InstanceState::Ready);
        // Long enough for what was leaving to be ended, were it to be.
        running.tasks.run_until(tokio::time::sleep(Duration::from_secs(1))).await;
        let log = bench.log();
        assert_eq!((starts(&log, &first), log.contains(&format!("stop {}", first.id))), (0, false), "{log:?}");
        assert_eq!(bench.led(), bench.addresses());
    });
}

/// Deploys into an environment that sleeps, with an agent that is killed at `kill`; every point it passed. Another
/// agent then ends the deployment, and the version before is started by neither.
fn deployed_into(kill: Option<&str>) -> Vec<String> {
    let what = format!("killed at {kill:?}");
    let ((killed, faults), dies) = (Killed::at(kill), kill.is_some());
    let passed = Rc::clone(&killed.passed);
    on_thread(|| async move {
        let mut bench = quick(156);
        let (first, second) = (deployment("1", false), deployment("2", false));
        let running = bench.start(Faults::default()).await;
        sleeping(&mut bench, &running, &first).await;
        drop(running);
        bench.log();
        let running = bench.start(faults).await;
        bench.ask(&running, |wanted| wanted.deployment = Some(second.clone())).await;
        let healthy = |view: &EnvironmentView| {
            let deployment = view.deployment.as_ref();
            deployment.is_some_and(|of| of.deployment_id == second.id && of.status == DeploymentProgress::Healthy)
        };
        bench.until(&running, &what, |view| if dies { killed.died.get() } else { healthy(view) }).await;
        drop(running);
        let running = bench.start(Faults::default()).await;
        bench.until(&running, &format!("{what}: deployed"), healthy).await;
        let mut visitor = visit(&bench, &running).await;
        assert_eq!(answer(&running, &mut visitor).await, second.id, "{what}");
        let view = bench.until(&running, &format!("{what}: it runs"), serves(&second, 1)).await;
        assert_eq!((view.scaled_to_zero, starts(&bench.log(), &first)), (Some(false), 0), "{what}");
    });
    passed.take()
}

#[test]
fn a_kill_at_any_step_of_a_deployment_into_its_sleep_ends_with_the_deployment() {
    let passed = deployed_into(None);
    for point in ["deployment.applied", "service.switched", "deployment.switched"] {
        assert!(passed.iter().any(|of| of == point), "{point} of {passed:?}");
    }
    for point in passed {
        deployed_into(Some(&point));
    }
}
