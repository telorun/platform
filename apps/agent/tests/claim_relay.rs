//! A provisioner no part of Telo knows, and the applications that claim from it, on this machine's own engine under the
//! agent's own packet filter: who reaches what through the claim relay. Run with `TELO_REQUIRE_DOCKER_TESTS=1`.

#![cfg(target_os = "linux")]

mod support;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};
use support::*;
use telo_agent::driver::Faults;
use telo_agent::machine::nf_table::NfTable;
use telo_agent::machine::packet_filter::PacketFilter;

/// Run by the other, in a container that has the right to the machine's network.
#[test]
#[ignore = "is run by the other test"]
fn the_table_is_removed() {
    let table = with_own_table("the_table_is_removed", "").unwrap();
    on_thread(|| async move { NfTable::named(&table).remove().await.unwrap() });
}

/// The queue's port is the application's own; the other speaks the provisioner protocol.
const PROVISIONER_PORTS: &str = r#"{"variables":[],"secrets":[],"ports":[
    {"name":"queue","env":"QUEUE_PORT","default":5672,"protocol":"acme","transport":"tcp","exposure":"network"},
    {"name":"provisioner","env":"PROVISIONER_PORT","default":8099,"protocol":"telo.run/provisioner+http","transport":"tcp","exposure":"network"}]}"#;

/// A queue server that answers each line by its version, and the claims made on it in its own files.
const PROVISIONER: &str = r#"
port=${TELO_HOST_HEALTH_LISTEN##*:}
mkdir -p /tmp/www /tmp/claims
echo ready > /tmp/www/readyz
cat > /tmp/queue.sh <<'END'
while read -r line; do echo "VERSION"; done
END
cat > /tmp/provisioner.sh <<'END'
read -r method path rest
length=0
while read -r name value && [ "$name" != "$(printf '\r')" ]; do
  case "$name" in [Cc]ontent-[Ll]ength:) length=$(echo "$value" | tr -d '\r') ;; esac
done
body=$(head -c "$length")
answers() { printf 'HTTP/1.1 %s\r\ncontent-type: application/json\r\ncontent-length: %s\r\nconnection: close\r\n\r\n%s' "$1" "${#2}" "$2"; }
case "$method $path" in
"GET /v1/offering") answers "200 OK" '{"type":{"module":"oci://example.com/acme","name":"QueueAccess"},"version":"4.1.0","features":[],"external":false}' ;;
"PUT /v1/claims/"*)
  host=$(echo "$body" | sed 's/.*"queue":{[^}]*"host":"\([^"]*\)".*/\1/')
  at=$(echo "$body" | sed 's/.*"queue":{[^}]*"port":\([0-9]*\).*/\1/')
  echo "$body" > "/tmp/claims/${path##*/}"
  answers "200 OK" "{\"internal\":{\"url\":\"acme://$host:$at\"},\"external\":null}" ;;
"DELETE /v1/claims/"*) rm -f "/tmp/claims/${path##*/}"; printf 'HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n' ;;
*) answers "404 Not Found" '{}' ;;
esac
END
httpd -f -p "$port" -h /tmp/www &
nc -lk -p "$QUEUE_PORT" -e sh /tmp/queue.sh &
nc -lk -p "$PROVISIONER_PORT" -e sh /tmp/provisioner.sh &
trap 'exit 0' TERM
wait
"#;

const NEEDS_A_QUEUE: &str = r#"{"needs":[{"path":"queue","type":{"module":"oci://example.com/acme","name":"QueueAccess"},"version":null,"features":[],"parameters":{},"optional":false,"required":true,"fields":{"url":{"env":"TELO_NEED_QUEUE__URL","required":true,"sensitive":true}}}],"applications":[]}"#;

fn provisioner(version: &str) -> Archive {
    let script = PROVISIONER.replace("VERSION", version);
    archive_of("Queues", &[("run.sh", &script), ("inputs.json", PROVISIONER_PORTS), ("needs.json", NO_NEEDS)])
}

/// An app that serves only once its queue answered it.
fn claimant() -> Archive {
    let script = format!(
        "at=${{TELO_NEED_QUEUE__URL#acme://}}\n\
         [ \"$(echo hello | timeout 10 nc -w 5 \"${{at%:*}}\" \"${{at#*:}}\")\" ] || {{ echo no queue at $at; exit 3; }}\n{}",
        SERVER.replace("VERSION", "claims")
    );
    archive(&[("run.sh", &script), ("inputs.json", PORT_INPUT), ("needs.json", NEEDS_A_QUEUE)])
}

/// A connection one container holds to an address.
struct Talk {
    child: Child,
    said: ChildStdin,
    heard: BufReader<ChildStdout>,
}

impl Talk {
    fn open(from: &str, host: &str, port: u16) -> Self {
        let mut command = Command::new("docker");
        command.args(["exec", "-i", from, "timeout", "180", "nc", host, &port.to_string()]);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (said, heard) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Self { child, said, heard }
    }

    /// What answers a line; nothing once the connection is over.
    fn says(&mut self) -> String {
        // Over, it takes none.
        drop(self.said.write_all(b"who\n"));
        let mut line = String::new();
        self.heard.read_line(&mut line).unwrap();
        line.trim().to_owned()
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        // It may have ended by itself.
        drop(self.child.kill());
        self.child.wait().unwrap();
    }
}

fn reaches(from: &str, host: &str, port: u16) -> bool {
    let command = format!("timeout 4 nc -w 3 {host} {port} </dev/null >/dev/null 2>&1 && echo reached || echo closed");
    docker(&["exec", from, "sh", "-c", &command]) == "reached"
}

/// The containers of the machine's claim relays.
fn relays(machine: &Machine) -> Vec<String> {
    let machine = format!("label=deploy.telo.run/machine={}", machine.id());
    docker_lines(&["ps", "-q", "--filter", &machine, "--filter", "label=deploy.telo.run/role=claim-relay"])
}

/// The one instance of an environment, once what drains is gone.
async fn instance_of(machine: &Machine, environment: &str) -> String {
    let of = [("machine", machine.id()), ("environment", environment.to_owned()), ("role", "instance".to_owned())];
    let labels = of.map(|(label, value)| format!("label=deploy.telo.run/{label}={value}"));
    let there = || docker_lines(&["ps", "-q", "--filter", &labels[0], "--filter", &labels[1], "--filter", &labels[2]]);
    eventually("one instance", || async { there().len() == 1 }).await;
    there().remove(0)
}

/// The addresses of a container, by the environment of the network it has each in.
fn address_in(machine: &Machine, container: &str, environment: &str) -> Option<String> {
    let networks = &machine.inspect(container)["NetworkSettings"]["Networks"];
    let network = &networks[format!("telo-{}-{environment}", machine.id())];
    network["IPAddress"].as_str().map(str::to_owned)
}

#[test]
fn who_claims_from_a_provisioner_reaches_its_port_by_name_whatever_restarts_and_nobody_else_reaches_anything() {
    if !docker_tests() {
        return;
    }
    const TEST: &str = "who_claims_from_a_provisioner_reaches_its_port_by_name_whatever_restarts_and_nobody_else_reaches_anything";
    let Some(table) = with_own_table(TEST, "the_table_is_removed") else { return };
    on_thread(|| async {
        let image = AgentImage::build();
        let control_plane = ControlPlane::start().await;
        let mut of = Deploying::ready(&control_plane, 60).await;
        (of.machine.table, of.machine.agent_image) = (Some(table), Some(image.0.clone()));
        of.machine.start(Faults::default()).await;
        let of = of.app().await;
        let (queues, other) = (of.another_app("Queues").await, of.another_app("Other").await);
        let healthy = async |environment: &str, archive: &Archive| {
            let settled = of.settled(&of.deploy_to(environment, archive).await).await;
            assert_eq!(settled["status"], "healthy", "{settled:#}");
        };
        healthy(&queues, &provisioner("one")).await;
        let offering = of.admin.post("need-offerings", json!({ "name": "queues", "environmentId": queues })).await;
        let offering = format!("need-offerings/{}", text(&offering, "id"));
        eventually("the offering", || async { of.admin.get(&offering).await["available"] == true }).await;

        // Its first deployment: it is healthy only once it reached what it claims.
        healthy(&of.environment, &claimant()).await;
        healthy(&other, &server_of("Other")).await;
        let claims = format!("environments/{}/need-claims", of.environment);
        let claim = of.admin.get(&claims).await["items"][0].clone();
        assert_eq!((&claim["need"], &claim["state"]), (&json!("queue"), &json!("ready")));

        let shop = instance_of(&of.machine, &of.environment).await;
        let url = docker(&["exec", &shop, "sh", "-c", "echo $TELO_NEED_QUEUE__URL"]);
        let (name, port) = url.strip_prefix("acme://").unwrap().split_once(':').unwrap();
        assert!(name.starts_with("offering-") && name.ends_with(".internal") && port == "5672", "{url}");
        let [relay] = &relays(&of.machine)[..] else { panic!("one relay") };
        assert!(text(&of.machine.inspect(relay), "Name").ends_with("claim-relay"));

        // The port it claims and not the provisioner's; at the server itself, neither.
        let server = instance_of(&of.machine, &queues).await;
        let server_at = address_in(&of.machine, &server, &queues).unwrap();
        let relay_at = |environment: &str| address_in(&of.machine, relay, environment);
        assert!(reaches(&shop, name, 5672) && !reaches(&shop, name, 8099));
        assert!(!reaches(&shop, &server_at, 5672) && !reaches(&shop, &server_at, 8099));
        // Who claims nothing has no name for it, and reaches it by no address.
        let stranger = instance_of(&of.machine, &other).await;
        assert_eq!(relay_at(&other), None);
        for at in [name, &server_at, &relay_at(&queues).unwrap(), &relay_at(&of.environment).unwrap()] {
            assert!(!reaches(&stranger, at, 5672) && !reaches(&stranger, at, 8099), "{at}");
        }
        let resolves = |from: &str| docker(&["exec", from, "sh", "-c", &format!("nslookup {name} >/dev/null 2>&1 && echo yes || echo no")]);
        assert_eq!((resolves(&shop), resolves(&stranger)), ("yes".into(), "no".into()));

        // It is confined as every container the agent makes, and leads nowhere by itself.
        let inspected = of.machine.inspect(relay);
        let host = &inspected["HostConfig"];
        assert_eq!((&host["CapDrop"], &host["CapAdd"], &host["Privileged"]), (&json!(["ALL"]), &Value::Null, &json!(false)));
        assert_eq!((&host["ReadonlyRootfs"], &host["SecurityOpt"]), (&json!(true), &json!(["no-new-privileges"])));
        assert_eq!((&host["Memory"], &host["PidsLimit"]), (&json!(256 * 1024 * 1024), &json!(16)));
        assert_eq!((&inspected["Config"]["User"], &host["RestartPolicy"]["Name"]), (&json!("65530:65530"), &json!("unless-stopped")));
        assert_eq!(docker(&["exec", relay, "cat", "/proc/sys/net/ipv4/ip_forward"]), "0");
        assert_eq!(docker_lines(&["port", relay]), Vec::<String>::new());

        // Another agent finds it, and cuts nothing of what it carries.
        let mut talk = Talk::open(&shop, name, 5672);
        assert_eq!(talk.says(), "one");
        of.machine.kill().await;
        assert_eq!(talk.says(), "one", "with no agent there");
        of.machine.start(Faults::default()).await;
        let next = SERVER.replace("VERSION", "next");
        healthy(&other, &archive_of("Other", &[("run.sh", &next), ("inputs.json", PORT_INPUT), ("needs.json", NO_NEEDS)])).await;
        assert_eq!(talk.says(), "one", "with another there");
        // Ended as a crash would end it, it forwards again with no agent to tell it where.
        of.machine.kill().await;
        let pid = of.machine.inspect(relay)["State"]["Pid"].as_i64().unwrap();
        let pid = rustix::process::Pid::from_raw(i32::try_from(pid).unwrap()).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        eventually("it forwards again", || async { Talk::open(&shop, name, 5672).says() == "one" }).await;
        of.machine.start(Faults::default()).await;
        // Another version is led to by the relay there is, at the addresses there were, and redeploys no claimant.
        healthy(&queues, &provisioner("two")).await;
        assert_eq!(Talk::open(&shop, name, 5672).says(), "two");
        assert_eq!(relays(&of.machine), std::slice::from_ref(relay));
        assert_eq!(instance_of(&of.machine, &of.environment).await, shop);
        let id = text(&claim, "id").replace("clm_", "");
        let server = instance_of(&of.machine, &queues).await;
        eventually("its claim made again", || async {
            let made = docker(&["exec", &server, "sh", "-c", &format!("cat /tmp/claims/{id} 2>/dev/null || true")]);
            made.contains(&format!("\"host\":\"{name}\""))
        })
        .await;

        // Claimed no more, it is deleted there and the relay leaves its claimant's network.
        healthy(&of.environment, &server_of("Shop")).await;
        of.admin.delete(&format!("{claims}/{}", text(&claim, "id"))).await;
        eventually("the claim is deleted", || async { of.admin.get(&claims).await["items"] == json!([]) }).await;
        assert_eq!(docker(&["exec", &server, "ls", "/tmp/claims"]), "");
        eventually("the relay leaves its network", || async { relay_at(&of.environment).is_none() }).await;
        // Its environment holding no offering, there is no relay; its server goes on.
        of.admin.delete(&offering).await;
        eventually("no relay", || async { relays(&of.machine).is_empty() }).await;
        assert_eq!(instance_of(&of.machine, &queues).await, server);

        // Taken off the machine with everything of it, a relay included.
        of.admin.post("need-offerings", json!({ "name": "queues", "environmentId": queues })).await;
        eventually("a relay", || async { relays(&of.machine).len() == 1 }).await;
        of.machine.kill().await;
        let replaced = of.machine.replaced(Faults::default());
        telo_agent::teardown::teardown(of.machine.state.path(), of.machine.configuration(), false, replaced)
            .await
            .unwrap_or_else(|refusal| panic!("{refusal}"));
        assert_eq!(of.machine.everything(), Vec::<String>::new());
        assert!(!of.machine.state.path().join("claim-relays").exists());
    });
}
