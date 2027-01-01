//! The command's body: Unix only (Unix sockets, SIGTERM). No Node twin.

use std::future::Future;
use std::path::Path;
use std::process::ExitCode;

use telo_control_plane::bounds::{
    BLOCKING_KEEP_ALIVE, BLOCKING_STOP, BLOCKING_THREADS, RELAY_SCHEMA_LOOK, RELAY_SCHEMA_WAIT, THREAD_STACK_BYTES,
};
use telo_control_plane::commands::{self, TokenArguments};
use telo_control_plane::config::Config;
use telo_control_plane::error::StartRefusal;
use telo_control_plane::host::ShareSettings;
use telo_control_plane::identity::providers::Kind;
use telo_control_plane::provider_commands::{self as providers, ProviderArguments};
use telo_control_plane::relay::{open_relay, refuse_unspecified, RelayOptions, RelayTimings};
use telo_control_plane::release_files::{self, FetchArguments};
use telo_control_plane::sign_in_commands::{self as sign_in, UserArguments};
use telo_control_plane::start::{open, store_settings, tcp_listener, unix_listener, Replaced};
use telo_control_plane::store::open::open_store_at_schema;
use telo_control_plane::{log, VERSION};
use tokio::signal::unix::{signal, Signal, SignalKind};

const USAGE: &str = "\
Usage: telo-control-plane [command]

  serve [--port <port>]       serves the control plane (the default)
  relay [--address <ip>] [--port <port>] [--target <target>]
                              the share relay of `telo run --share`, beside `serve` on its store; listens at
                              127.0.0.1:8095 and serves this machine's target unless told otherwise
  sign-in                     prints a single-use `telo auth login` line, good for 15 minutes
  backup --output <file>      writes a backup of the store while it is served
  restore --input <file>      brings a backup back, while nothing is served
  tokens create --name <name> --role <viewer|deployer|admin>
         [--project <id>]… [--stage <id>]… [--expires <instant|30d>]
  tokens list
  tokens revoke <id>
  users add <email> --role <viewer|deployer|admin> [--project <id|slug>]… [--stage <id|slug>]…
                              an account, and a single-use link where its person sets a password
  users list                  each account's id, name, role, limits, and how it signs in
  users reset <email|id>      another set-password link
  users remove <email|id>     the account, its sessions and its sign-ins
  users block <email|id>      ends its sign-ins, suspends its sessions, deletes its shares, refuses it
  users unblock <email|id>
  identity-providers add <google|github|microsoft|oidc> --client-id <id> --client-secret-file <file|->
         [--name <name>] [--issuer <url>] [--registration open|closed]
         [--hosted-domain <domain>]… [--email-domain <domain>]… [--tenant <id|domain>]… [--organization <login>]…
         [--role viewer|deployer] [--project <id|slug>]… [--stage <id|slug>]… [--all-projects | --no-projects]
                              a provider people sign in through, as Google, GitHub, Microsoft or any OpenID
                              Connect issuer (--issuer, for oidc alone)
  identity-providers update <name> [any flag of add but the type and --issuer] [--no-hosted-domain]
         [--no-email-domain] [--no-tenant] [--no-organization]
                              --name renames it; a flag given replaces what it held
  identity-providers list
  identity-providers remove <name>
  origins add <origin>        a page origin that may sign in, as https://studio.example.org
  origins remove <origin>
  origins list
  ca set --input <file|->     the authority the address is verified by, as PEM certificates
  ca show
  ca unset
  labels reserve [<label>…] [--input <file|->]
                              labels no host is ever made of, one per line of the input; safe to run again
  version                     prints the version

Nothing is required of the environment; the README lists what is read.
";

pub fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let command: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let done = match command[..] {
        [] | ["serve"] => run_role(serve(None)),
        ["serve", "--port", port] => match port.parse() {
            Ok(port) => run_role(serve(Some(port))),
            Err(_) => Err(StartRefusal::other("--port must be a port")),
        },
        ["relay", ref given @ ..] => match relay_arguments(given) {
            Some((listen, target)) => run_role(relay(listen, target)),
            None => return usage(),
        },
        ["sign-in"] => with_config(|config| run(commands::print_sign_in(&config))),
        ["backup", "--output", file] => with_config(|config| run(commands::back_up(&config, Path::new(file)))),
        ["restore", "--input", file] => with_config(|config| run(commands::bring_back(&config, Path::new(file)))),
        ["tokens", "create", ref given @ ..] => match token_arguments(given) {
            Some(token) => with_config(|config| run(commands::make_token(&config, token))),
            None => return usage(),
        },
        ["tokens", "list"] => with_config(|config| run(commands::list_tokens(&config))),
        ["tokens", "revoke", id] => with_config(|config| run(commands::end_token(&config, id))),
        ["users", "add", email, ref given @ ..] => match user_arguments(email, given) {
            Some(user) => with_config(|config| run(sign_in::users_add(&config, user))),
            None => return usage(),
        },
        ["users", "list"] => with_config(|config| run(sign_in::users_list(&config))),
        ["users", "reset", email] => with_config(|config| run(sign_in::users_reset(&config, email))),
        ["users", "remove", email] => with_config(|config| run(sign_in::users_remove(&config, email))),
        ["users", "block", named] => with_config(|config| run(sign_in::users_block(&config, named))),
        ["users", "unblock", named] => with_config(|config| run(sign_in::users_unblock(&config, named))),
        ["identity-providers", "add", kind, ref given @ ..] => match (Kind::parse(kind), provider_arguments(given, false)) {
            (Some(kind), Some(arguments)) => with_config(|config| run(providers::providers_add(&config, kind, arguments))),
            _ => return usage(),
        },
        ["identity-providers", "update", name, ref given @ ..] => match provider_arguments(given, true) {
            Some(arguments) => with_config(|config| run(providers::providers_update(&config, name, arguments))),
            None => return usage(),
        },
        ["identity-providers", "list"] => with_config(|config| run(providers::providers_list(&config))),
        ["identity-providers", "remove", name] => with_config(|config| run(providers::providers_remove(&config, name))),
        ["origins", "add", origin] => with_config(|config| run(sign_in::origins_add(&config, origin))),
        ["origins", "remove", origin] => with_config(|config| run(sign_in::origins_remove(&config, origin))),
        ["origins", "list"] => with_config(|config| run(sign_in::origins_list(&config))),
        ["ca", "set", "--input", file] => with_config(|config| run(commands::set_ca(&config, file))),
        ["ca", "show"] => with_config(|config| run(commands::show_ca(&config))),
        ["ca", "unset"] => with_config(|config| run(commands::unset_ca(&config))),
        ["labels", "reserve", ref given @ ..] => match reserve_arguments(given) {
            Some((labels, input)) => with_config(|config| run(commands::reserve_labels(&config, &labels, input))),
            None => return usage(),
        },
        // Hidden: what the install and the host command run on the machine.
        ["targets", "teardown"] => with_config(|config| run(commands::tear_down_others(&config, false))),
        ["targets", "teardown", "--purge"] => with_config(|config| run(commands::tear_down_others(&config, true))),
        ["targets", "teardown", "--list"] => with_config(|config| run(commands::list_others(&config))),
        ["release", "fetch", ref given @ ..] => match fetch_arguments(given) {
            Some(asked) => with_config(|config| run(release_files::fetch(&config, asked))),
            None => return usage(),
        },
        ["release", "import", "--bundle", bundle] => with_config(|config| run(commands::import_bundle(&config, bundle))),
        ["release", "activate", version, "--into", into] => {
            release_files::activate(Path::new(into), version).map(|before| {
                if let Some(before) = before {
                    eprintln!("Release {before} was current before.");
                }
            })
        }
        ["uninstall", "--into", into, ref rest @ ..] => match rest {
            [] => release_files::remove(Path::new(into), None),
            ["--purge"] => with_config(|config| release_files::remove(Path::new(into), Some(&config.state_dir))),
            _ => return usage(),
        },
        ["version"] => {
            println!("{VERSION}");
            return ExitCode::SUCCESS;
        }
        ["help" | "--help" | "-h"] => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => return usage(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            eprintln!("{refusal}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(2)
}

/// `[<label>…] [--input <file|->]`, in any order; `None` for a flag it has not.
fn reserve_arguments<'a>(given: &[&'a str]) -> Option<(Vec<&'a str>, Option<&'a str>)> {
    let (mut labels, mut input) = (Vec::new(), None);
    let mut given = given.iter();
    while let Some(argument) = given.next() {
        match *argument {
            "--input" if input.is_none() => input = Some(*given.next()?),
            flag if flag.starts_with("--") => return None,
            label => labels.push(label),
        }
    }
    Some((labels, input))
}

/// The flags of `tokens create`; `None` for any other.
fn token_arguments(given: &[&str]) -> Option<TokenArguments> {
    let mut token = TokenArguments::default();
    let mut given = given.iter();
    while let Some(flag) = given.next() {
        let value = (*given.next()?).to_owned();
        match *flag {
            "--name" => token.name = Some(value),
            "--role" => token.role = Some(value),
            "--project" => token.projects.push(value),
            "--stage" => token.stages.push(value),
            "--expires" => token.expires = Some(value),
            _ => return None,
        }
    }
    Some(token)
}

/// The flags of `users add`; `None` for any other.
fn user_arguments(email: &str, given: &[&str]) -> Option<UserArguments> {
    let mut user = UserArguments { email: email.to_owned(), ..UserArguments::default() };
    let mut given = given.iter();
    while let Some(flag) = given.next() {
        let value = (*given.next()?).to_owned();
        match *flag {
            "--role" if user.role.is_none() => user.role = Some(value),
            "--project" => user.projects.push(value),
            "--stage" => user.stages.push(value),
            _ => return None,
        }
    }
    Some(user)
}

/// The flags of `identity-providers add` and, where `updating`, of `update`, in any order; `None` for any other.
fn provider_arguments(given: &[&str], updating: bool) -> Option<ProviderArguments> {
    let mut asked = ProviderArguments::default();
    let mut given = given.iter();
    while let Some(flag) = given.next() {
        match *flag {
            "--all-projects" => asked.all_projects = true,
            "--no-projects" => asked.no_projects = true,
            "--no-hosted-domain" => asked.hosted_domain.cleared = true,
            "--no-email-domain" => asked.email_domain.cleared = true,
            "--no-tenant" => asked.tenant.cleared = true,
            "--no-organization" => asked.organization.cleared = true,
            _ => {
                let value = (*given.next()?).to_owned();
                match *flag {
                    "--name" if asked.name.is_none() => asked.name = Some(value),
                    "--issuer" if !updating && asked.issuer.is_none() => asked.issuer = Some(value),
                    "--client-id" if asked.client_id.is_none() => asked.client_id = Some(value),
                    "--client-secret-file" if asked.client_secret_file.is_none() => {
                        asked.client_secret_file = Some(value)
                    }
                    "--registration" if asked.registration.is_none() => asked.registration = Some(value),
                    "--hosted-domain" => asked.hosted_domain.values.push(value),
                    "--email-domain" => asked.email_domain.values.push(value),
                    "--tenant" => asked.tenant.values.push(value),
                    "--organization" => asked.organization.values.push(value),
                    "--role" if asked.role.is_none() => asked.role = Some(value),
                    "--project" => asked.projects.push(value),
                    "--stage" => asked.stages.push(value),
                    _ => return None,
                }
            }
        }
    }
    Some(asked)
}

/// `[--address <ip>] [--port <port>] [--target <target>]`, in any order.
fn relay_arguments(given: &[&str]) -> Option<(std::net::SocketAddr, Option<String>)> {
    let (mut address, mut port, mut target) = (None, None, None);
    let mut given = given.iter();
    while let Some(flag) = given.next() {
        let value = *given.next()?;
        match *flag {
            "--address" if address.is_none() => address = Some(value.parse::<std::net::IpAddr>().ok()?),
            "--port" if port.is_none() => port = Some(value.parse::<u16>().ok()?),
            "--target" if target.is_none() => target = Some(value.to_owned()),
            _ => return None,
        }
    }
    let listen = std::net::SocketAddr::new(
        address.unwrap_or(DEFAULT_RELAY_ADDRESS),
        port.unwrap_or(DEFAULT_RELAY_PORT),
    );
    Some((listen, target))
}

/// `[--bundle <file>] [--version <version>] --into <directory>`, in any order.
fn fetch_arguments(given: &[&str]) -> Option<FetchArguments> {
    let (mut asked, mut into) = (FetchArguments::default(), None);
    let mut given = given.iter();
    while let Some(flag) = given.next() {
        let value = *given.next()?;
        match *flag {
            "--bundle" if asked.bundle.is_none() => asked.bundle = Some(value.into()),
            "--version" if asked.version.is_none() => asked.version = Some(value.to_owned()),
            "--into" if into.is_none() => into = Some(value.into()),
            _ => return None,
        }
    }
    asked.into = into?;
    Some(asked)
}

fn with_config(work: impl FnOnce(Config) -> Result<(), StartRefusal>) -> Result<(), StartRefusal> {
    work(config()?)
}

fn run(work: impl Future<Output = Result<(), StartRefusal>>) -> Result<(), StartRefusal> {
    runtime()?.block_on(work)
}

/// As [`run`], for what a signal stops: a file or a name still asked for then holds the stop up for
/// [`BLOCKING_STOP`] at most.
fn run_role(work: impl Future<Output = Result<(), StartRefusal>>) -> Result<(), StartRefusal> {
    let runtime = runtime()?;
    let done = runtime.block_on(work);
    runtime.shutdown_timeout(BLOCKING_STOP);
    done
}

fn runtime() -> Result<tokio::runtime::Runtime, StartRefusal> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(BLOCKING_THREADS)
        .thread_stack_size(THREAD_STACK_BYTES)
        .thread_keep_alive(BLOCKING_KEEP_ALIVE)
        .build()
        .map_err(|error| StartRefusal::other(format!("the runtime cannot be started: {error}")))
}

/// SIGTERM and SIGINT, heard from when it is made: a container's first process is stopped by neither otherwise.
struct StopSignals {
    terminate: Signal,
    interrupt: Signal,
}

impl StopSignals {
    fn heard() -> Result<Self, StartRefusal> {
        let of =
            |kind| signal(kind).map_err(|error| StartRefusal::other(format!("signals cannot be listened to: {error}")));
        Ok(Self { terminate: of(SignalKind::terminate())?, interrupt: of(SignalKind::interrupt())? })
    }

    async fn stop(&mut self) {
        tokio::select! {
            _ = self.terminate.recv() => {}
            _ = self.interrupt.recv() => {}
        }
        tracing::info!("stopping");
    }

    /// What `opening` comes to; `None` where it was asked to stop before, which leaves it where it is.
    async fn unless_stopped<T>(
        &mut self,
        opening: impl Future<Output = Result<T, StartRefusal>>,
    ) -> Result<Option<T>, StartRefusal> {
        tokio::select! {
            opened = opening => opened.map(Some),
            () = self.stop() => Ok(None),
        }
    }
}

fn config() -> Result<Config, StartRefusal> {
    // Text that is not UTF-8 is none of what is read.
    Ok(Config::from_env(|name| std::env::var(name).ok())?)
}

/// Where the relay listens unless told otherwise: the machine's router dials it there.
const DEFAULT_RELAY_ADDRESS: std::net::IpAddr = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
const DEFAULT_RELAY_PORT: u16 = 8095;

async fn relay(listen: std::net::SocketAddr, target: Option<String>) -> Result<(), StartRefusal> {
    log::start();
    refuse_unspecified(listen)?;
    let mut signals = StopSignals::heard()?;
    let config = config()?;
    let settings = store_settings(&config, None)?;
    let shares = ShareSettings {
        max_connected_per_owner: config.max_connected_shares_per_owner,
        max_bytes_per_second: config.max_share_bytes_per_second,
    };
    let options = RelayOptions { listen, target, timings: RelayTimings::default() };
    let opening = async {
        let store = open_store_at_schema(&settings, RELAY_SCHEMA_WAIT, RELAY_SCHEMA_LOOK).await?;
        open_relay(store, config.address.clone(), shares, options).await
    };
    let Some(relay) = signals.unless_stopped(opening).await? else { return Ok(()) };
    tracing::info!(upstream = %relay.upstream(), version = VERSION, "relaying");
    relay.serve(async move { signals.stop().await }).await;
    Ok(())
}

async fn serve(port: Option<u16>) -> Result<(), StartRefusal> {
    log::start();
    let mut signals = StopSignals::heard()?;
    let config = config()?;
    let (port, socket, address) = (port.unwrap_or(config.port()), config.socket(), config.address.clone());
    let opening = open(config, Replaced::default());
    let Some(control_plane) = signals.unless_stopped(opening).await? else { return Ok(()) };
    let mut listeners = vec![tcp_listener(port).await?];
    listeners.extend(unix_listener(&socket).await?);
    tracing::info!(address, port, socket = %socket.display(), version = VERSION, "serving");
    control_plane.serve(listeners, async move { signals.stop().await }).await
}

#[cfg(test)]
mod tests {
    use super::{provider_arguments, relay_arguments};

    #[test]
    fn identity_providers_take_every_flag_of_the_plan_and_update_not_the_issuer() {
        let given = [
            "--client-id", "telo", "--client-secret-file", "-", "--name", "Acme Login", "--registration", "open",
            "--email-domain", "acme.com", "--email-domain", "acme.org", "--no-tenant", "--role", "deployer",
            "--project", "shop", "--stage", "staging", "--all-projects", "--issuer", "https://login.acme.com",
        ];
        let added = provider_arguments(&given, false).unwrap();
        assert_eq!(added.email_domain.values, ["acme.com", "acme.org"]);
        assert!(added.tenant.cleared && added.all_projects);
        assert_eq!(added.issuer.as_deref(), Some("https://login.acme.com"));
        assert_eq!(provider_arguments(&given, true), None);
        assert_eq!(provider_arguments(&["--name", "a", "--name", "b"], false), None);
        assert_eq!(provider_arguments(&["--unknown", "a"], false), None);
        assert_eq!(provider_arguments(&["--name"], false), None);
    }

    #[test]
    fn the_relay_takes_its_address_and_port_as_two_flags_and_no_listen() {
        let at = |given: &[&str]| relay_arguments(given).map(|(listen, target)| (listen.to_string(), target));
        assert_eq!(at(&[]), Some(("127.0.0.1:8095".to_owned(), None)));
        assert_eq!(at(&["--address", "fd00::7"]), Some(("[fd00::7]:8095".to_owned(), None)));
        assert_eq!(at(&["--port", "9000", "--target", "t"]), Some(("127.0.0.1:9000".to_owned(), Some("t".to_owned()))));
        assert_eq!(at(&["--listen", "127.0.0.1:8095"]), None);
    }
}
