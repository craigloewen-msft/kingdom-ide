//! Docker: the one runtime a shared resource can run on today.
//!
//! # What lives here and what does not
//!
//! Everything that knows a container exists -- the `docker` subprocess, the
//! network per scope, the `/24` a city's addresses come out of, the labels, the
//! wait for a port to answer. Nothing here counts users, decides which scopes a
//! plan draws from, or knows what a plan is. That half is
//! [`super`], and the split is the point: the reference-counting invariant is
//! about *sharing*, and was previously interleaved with a conversation about
//! `docker run`.
//!
//! [`super`] matches on [`kingdom_core::services::ResourceKind`] and calls in
//! here. There is deliberately no trait: with one runtime a trait would be one
//! implementation behind a `dyn`, and an exhaustive `match` is the stronger
//! guarantee anyway -- a second kind makes the compiler name every place that
//! has to decide something, where a driver shaped wrongly for it would compile
//! and be wrong at runtime.
//!
//! # The measurement this rests on
//!
//! A plan's namespace can already reach a container by its bridge address.
//! `slirp4netns --disable-host-loopback` blocks `127.0.0.1` and nothing else,
//! so a published port is provably unreachable from inside a plan and a bridge
//! address is not. Measured before any of this was written:
//!
//! ```text
//!   namespace -> 172.17.0.2:5432    (default bridge)     reachable
//!   namespace -> 172.31.77.10:27017 (custom subnet)      reachable
//!   namespace -> 127.0.0.1:47777    (a published port)   REFUSED
//! ```
//!
//! So nothing is ever published to the King's loopback: a service takes no port
//! from him, and `docker network create --subnet` installs a host route that
//! lets him open the address directly anyway.

use super::{path_hash, which, wslc, RunningService, Scope, ServiceError};
use kingdom_core::services::{data_dir_for, known_image, ResourceKind, ServiceSpec};
use std::collections::HashSet;
use std::path::Path;

/// The private range Kingdom draws city subnets from.
///
/// `172.31.0.0/16`, carved into `/24`s. Docker's own default pool starts at
/// `172.17` and grows upwards, so starting at the top of the same block keeps
/// Kingdom's networks clear of it for a long time while staying inside the
/// address space Docker users already expect to be busy.
const SUBNET_PREFIX: (u8, u8) = (172, 31);

/// How many `/24`s are tried before giving up on a free one.
///
/// A collision is possible -- another Docker network, a VPN, a route the King
/// added himself -- so the subnet is *tried* rather than assumed, in the manner
/// of `namespaces::net::add_forward`'s port draw.
const SUBNET_ATTEMPTS: u8 = 32;

/// The last octet of the first service's address.
///
/// Services are numbered upwards from here. Above Docker's own gateway at `.1`,
/// and clear of the low addresses with enough room that a person reading
/// `172.31.4.10` can tell it was assigned rather than allocated.
const FIRST_HOST_OCTET: u8 = 10;

/// How long a service is given to start answering on its port.
///
/// Generous, because the first run of an image includes pulling it. A plan
/// handed an address for a container that is not listening yet fails in a way
/// that reads as a bug in the plan's own code, so waiting is worth the delay.
const READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// How often the port is tried while waiting.
const READY_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// The label carrying the scope a container belongs to: a city's key, or
/// `host`.
const LABEL_CITY: &str = "kingdom.city";
/// The label carrying the service's name within that city.
const LABEL_SERVICE: &str = "kingdom.service";

/// Marks a container as one plan's own copy, so a sweep can find it again
/// after a restart has emptied the registry.
const LABEL_PLAN: &str = "kingdom.scope=plan";

/// Brings a scope's containers up, or adopts them if they are already up.
///
/// # Why a batch, and why it does not stop at the first failure
///
/// The network and the `/24` are one thought for the whole scope, so they are
/// settled once here rather than per resource. And a scope's containers are
/// raised as far as they will go: a resource that came up before its neighbour
/// failed **is standing**, and the caller must be told about it so that it is
/// recorded and can later be swept. Returning `Err` and dropping the list --
/// which the older shape did with `?` -- left a container running that nothing
/// in the process knew it had raised, and so nothing would ever stop.
///
/// Each spec carries its index in the manifest, which is where its address
/// comes from: see [`service_address`].
pub(super) async fn raise(scope: &Scope, key: &str, specs: &[(usize, &ServiceSpec)]) -> Raised {
    if let Err(e) = check_runtime() {
        return Raised::failed(e);
    }

    let network = network_name(key);
    let subnet = match ensure_network(&network).await {
        Ok(subnet) => subnet,
        // The daemon is not answering *this process*. Before giving up, look
        // for what the King may have raised himself: on a machine where Docker
        // needs `sudo`, running the commands the screen prints is the only way
        // a well can exist at all, and refusing here would mean Kingdom could
        // never see one. See `stand_by_hand`.
        Err(e @ ServiceError::Unavailable(_)) => {
            if wslc::selected() == Ok(true) {
                return Raised::failed(e);
            }
            let standing = stand_by_hand(scope, key, specs).await;
            if standing.is_empty() {
                return Raised::failed(e);
            }
            // Reported only if some are still missing: a scope where every
            // declared well answered is working, however it got that way.
            let failure = (standing.len() < specs.len()).then_some(e);
            return Raised {
                up: standing,
                failure,
            };
        }
        // Nothing is up, and nothing can be: no container was started, so there
        // is nothing for the caller to record.
        Err(e) => return Raised::failed(e),
    };

    let mut up = Vec::new();
    for (index, spec) in specs {
        match ensure_one(scope, key, &network, subnet, *index, spec).await {
            Ok(service) => up.push(service),
            // Stop asking for more -- a daemon that failed one will likely fail
            // the next -- but hand back what did come up.
            Err(e) => {
                return Raised {
                    up,
                    failure: Some(e),
                }
            }
        }
    }

    Raised { up, failure: None }
}

/// What a raise achieved, and what went wrong -- which are not exclusive.
///
/// A `Result` cannot say "three of these five are standing and here is why the
/// fourth is not", and that is exactly the state a half-finished raise leaves
/// behind. See [`raise`].
pub(super) struct Raised {
    /// Everything that is now running, in manifest order.
    pub up: Vec<RunningService>,
    /// Why the rest are not, if anything went wrong.
    pub failure: Option<ServiceError>,
}

impl Raised {
    /// Nothing came up, for this reason.
    fn failed(e: ServiceError) -> Self {
        Raised {
            up: Vec::new(),
            failure: Some(e),
        }
    }
}

/// Stops one container, keeping its volume; a plan's is removed too (its
/// network is given back afterwards by [`release_networks`]).
///
/// `stop`, never `rm`: the King's data is the whole reason the resource
/// existed, and a stopped container starts again with everything in it.
pub(super) async fn stop(service: &RunningService) {
    for argv in teardown_argv(service) {
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        let _ = docker(&args).await;
    }
    wslc::stop(&service.handle);
}

/// The `docker` commands that take a swept resource down, in order.
///
/// A plan's own resource also gives back its network: each plan's network
/// holds a `/24` of the pool, and leaving them behind exhausted it (WO-280).
/// The container goes too, because Docker refuses to remove a network a
/// container -- even a stopped one -- is still attached to. Its named volume is
/// kept, so the data survives and a later raise recreates the container. The
/// machine's own resources (`host`) are only stopped, as before.
pub(super) fn teardown_argv(service: &RunningService) -> Vec<Vec<String>> {
    let mut argv = vec![vec!["stop".to_string(), service.handle.clone()]];
    if service.ours && service.key != "host" {
        // `-f`: a `--rm` container is already gone once stopped, and that is
        // fine; this only catches one raised before `--rm` was used.
        argv.push(vec!["rm".into(), "-f".into(), service.handle.clone()]);
    }
    argv
}

/// The networks to give back once every container in `stopped` is gone.
///
/// Separate from [`teardown_argv`] because a plan with several services shares
/// one network, and Docker refuses to remove it while any of them is still
/// attached; so the caller removes all containers first, then these, once each.
pub(super) fn networks_to_release(stopped: &[RunningService]) -> Vec<String> {
    let mut networks: Vec<String> = stopped
        .iter()
        .filter(|s| s.ours && s.kind == "docker" && s.key != "host")
        .map(|s| network_name(&s.key))
        .collect();
    networks.sort();
    networks.dedup();
    networks
}

/// Removes networks whose containers are already gone.
pub(super) async fn release_networks(networks: &[String]) {
    for network in networks {
        let _ = docker(&["network", "rm", network]).await;
    }
}

/// Whether a container Kingdom raised is still running.
pub(super) async fn standing(service: &RunningService) -> bool {
    container_state(&service.handle).await == ContainerState::Running
}

/// Why nothing can be running, or `None` if the daemon answered.
pub(super) async fn trouble() -> Option<String> {
    if let Err(e) = check_runtime() {
        return Some(e.to_string());
    }
    match server_version().await {
        Ok(_) => None,
        Err(e) => Some(diagnose(&e).to_string()),
    }
}

/// Which of the two ways a present-but-unusable Docker fails this is.
///
/// Split apart because the two have **opposite** remedies and the same
/// symptom. A daemon that is down is started; a daemon that is up and refusing
/// this user is a permissions decision, and starting it again does nothing.
/// Telling a King with a running daemon to `systemctl start docker` sends him
/// to a command that reports success and changes none of what he is looking
/// at.
fn diagnose(detail: &str) -> ServiceError {
    if wslc::selected() == Ok(true) {
        return ServiceError::Unavailable(format!(
            "The wslc runtime is not answering ({detail}). Run `wslc _check` \
             and check that WSL container support is running."
        ));
    }
    if detail.to_lowercase().contains("permission denied") {
        unavailable_forbidden(detail)
    } else {
        unavailable_unreachable(detail)
    }
}

/// Docker is not installed, said in the words the King acts on.
///
/// Composed here rather than in `ServiceError` so that a runtime owns its own
/// diagnosis: a second kind must not be able to produce a refusal telling the
/// King to install something it does not use.
fn unavailable_missing() -> ServiceError {
    ServiceError::Unavailable(format!(
        "this project declares shared services in `{path}`, but Docker is not \
         installed -- so there is nothing to run them. Install Docker, or \
         remove that file if the project no longer needs it.",
        path = kingdom_core::services::MANIFEST_PATH
    ))
}

/// Docker is installed, running, and refusing this user.
///
/// The remedy is a decision rather than a command, so this names the two ways
/// out instead of picking one. Joining `docker` is the usual answer and is
/// worth saying plainly: that group is root-equivalent, because anything that
/// can start a container can mount the host's file system into it. A King who
/// would rather not grant that has a real alternative, and one sentence here
/// saves him finding out what he agreed to afterwards.
fn unavailable_forbidden(detail: &str) -> ServiceError {
    ServiceError::Unavailable(format!(
        "Docker is running but will not let this user reach it ({detail}). \
         Add your user to the `docker` group and log in again -- noting that \
         the group is equivalent to root on this machine -- or run a rootless \
         Docker of your own and point `DOCKER_HOST` at it. Kingdom runs the \
         `docker` command as itself and cannot ask for a password."
    ))
}

/// Docker is installed and not answering at all.
fn unavailable_unreachable(detail: &str) -> ServiceError {
    ServiceError::Unavailable(format!(
        "Docker is installed but not answering ({detail}). It is usually the \
         daemon not running: try `sudo systemctl start docker`."
    ))
}

/// How the King reads a container's log himself.
///
/// Built here rather than in the browser, which is where it used to be
/// formatted: a Docker command composed by a component that cannot run one is a
/// command that would be wrong for any other kind of resource.
pub(super) fn log_hint(container: &str) -> String {
    format!("{} logs {container}", command_prefix())
}

fn check_runtime() -> Result<(), ServiceError> {
    let remote = wslc::selected().map_err(ServiceError::Unavailable)?;
    let executable = if remote { "wslc" } else { "docker" };
    if which(executable).is_some() {
        Ok(())
    } else if remote {
        Err(ServiceError::Unavailable(
            "wslc is not installed. Install wslc-remote, then run `wslc _check`.".into(),
        ))
    } else {
        Err(unavailable_missing())
    }
}

fn command_prefix() -> &'static str {
    if wslc::selected() == Ok(true) {
        "wslc"
    } else {
        "docker"
    }
}

/// The Docker network for a city.
fn network_name(city_key: &str) -> String {
    format!("kingdom-{city_key}")
}

/// The container name for one service.
pub(super) fn container_name(city_key: &str, service: &str) -> String {
    format!("kingdom-{city_key}-{service}")
}

/// The address a service gets on its city's network.
///
/// Assigned from its position in the manifest rather than allocated by Docker,
/// which is what makes the address knowable before the container exists -- and
/// therefore printable, and substitutable into an environment variable.
fn service_address(subnet: u8, index: usize) -> String {
    let (a, b) = SUBNET_PREFIX;
    format!("{a}.{b}.{subnet}.{}", FIRST_HOST_OCTET as usize + index)
}

/// The third octet a city's `/24` starts from.
///
/// Hashed rather than counted so that a city keeps the same subnet across
/// restarts and across the order plans happen to be opened in.
fn preferred_subnet(city_key: &str) -> u8 {
    (path_hash(Path::new(city_key)) % 256) as u8
}

/// Runs a `docker` command, returning its stdout.
///
/// Shelling out rather than taking on `bollard`, for the reason `namespaces/`
/// shells out to `unshare` and `slirp4netns`: the surface used here is a
/// handful of subcommands, and the CLI is the interface Docker documents and
/// the King can reproduce by hand when something goes wrong.
async fn docker(args: &[&str]) -> Result<String, String> {
    let mut command = if wslc::selected()? {
        wslc::command()
    } else {
        tokio::process::Command::new("docker")
    };
    let output = command
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() {
            format!("`{} {}` failed", command_prefix(), args.join(" "))
        } else {
            message
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Asks the runtime whether it answers. wslc's `version` has no template.
async fn server_version() -> Result<String, String> {
    if wslc::selected()? {
        docker(&["version"]).await
    } else {
        docker(&["version", "--format", "{{.Server.Version}}"]).await
    }
}

/// The subnet(s) a network is on, as `docker network inspect` would print them.
async fn network_subnet(network: &str) -> Result<String, String> {
    if wslc::selected()? {
        docker(&["network", "inspect", "-f", "json", network])
            .await
            .map(|json| subnets_from_inspect(&json))
    } else {
        docker(&[
            "network",
            "inspect",
            network,
            "--format",
            "{{range .IPAM.Config}}{{.Subnet}}{{end}}",
        ])
        .await
    }
}

/// The first subnet in `wslc network inspect -f json` output, or empty.
fn subnets_from_inspect(json: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    value[0]["IPAM"]["Config"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|config| config["Subnet"].as_str())
        .next()
        .unwrap_or_default()
        .to_string()
}

/// `State.Running` from `wslc inspect --type container -f json` output.
fn running_from_inspect(json: &str) -> bool {
    let value: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    value[0]["State"]["Running"].as_bool().unwrap_or(false)
}

/// Makes sure the city's network exists, and returns the `/24` it is on.
///
/// Adopts an existing network rather than recreating it -- containers are
/// attached to it, and recreating would strand them.
async fn ensure_network(network: &str) -> Result<u8, ServiceError> {
    // Already there from an earlier plan, or an earlier run of the server.
    if let Ok(existing) = network_subnet(network).await {
        if let Some(subnet) = third_octet(&existing) {
            return Ok(subnet);
        }
    }

    // Not there. `docker network inspect` failing could also mean the daemon is
    // down, which is a different problem with a different fix -- so ask.
    server_version().await.map_err(|e| diagnose(&e))?;

    let preferred = preferred_subnet(network);
    let mut last = String::new();
    for attempt in 0..SUBNET_ATTEMPTS {
        let third = preferred.wrapping_add(attempt);
        let (a, b) = SUBNET_PREFIX;
        let subnet = format!("{a}.{b}.{third}.0/24");
        match docker(&["network", "create", "--subnet", &subnet, network]).await {
            Ok(_) => return Ok(third),
            Err(e) => {
                // Another plan created it while we were asking. Not a failure:
                // re-inspect and take whatever it settled on.
                if let Ok(existing) = network_subnet(network).await {
                    if let Some(third) = third_octet(&existing) {
                        return Ok(third);
                    }
                }
                last = e;
            }
        }
    }

    Err(ServiceError::Failed {
        name: network.to_string(),
        detail: format!(
            "no free subnet in {}.{}.0.0/16: {last}",
            SUBNET_PREFIX.0, SUBNET_PREFIX.1
        ),
    })
}

/// The third octet of a `172.31.N.0/24`, or `None` if it is not one of ours.
fn third_octet(subnet: &str) -> Option<u8> {
    let address = subnet.split('/').next()?;
    let mut parts = address.split('.');
    let a: u8 = parts.next()?.parse().ok()?;
    let b: u8 = parts.next()?.parse().ok()?;
    let c: u8 = parts.next()?.parse().ok()?;
    if (a, b) != SUBNET_PREFIX {
        return None;
    }
    Some(c)
}

/// Brings one service up, or adopts it if it is already up.
async fn ensure_one(
    scope: &Scope,
    key: &str,
    network: &str,
    subnet: u8,
    index: usize,
    spec: &ServiceSpec,
) -> Result<RunningService, ServiceError> {
    // The container half of the declaration. `raise` only ever hands this
    // function a docker resource -- the caller matched on the kind to group
    // them -- so anything else is a bug in that grouping rather than a
    // manifest the King wrote.
    let ResourceKind::Docker(docker_spec) = &spec.kind;

    let container = container_name(key, &spec.name);
    let host = service_address(subnet, index);

    let service = RunningService {
        name: spec.name.clone(),
        what: docker_spec.what(),
        host: host.clone(),
        port: spec.port,
        endpoint: None,
        handle: container.clone(),
        kind: spec.kind.wire_name(),
        scope: scope.kind(),
        key: key.to_string(),
        // Kingdom is talking to the daemon on this path, so whatever the state
        // turns out to be, this well is one it can stop again.
        ours: true,
    };

    match container_state(&container).await {
        // Up already: this is a plan two-through-five, or a server restart
        // finding what the last one left. Adopted, deliberately -- see the
        // module docs on why this differs from `namespaces::net::reclaim_previous`.
        ContainerState::Running => {
            return ready_or_discard(scope, service, network).await;
        }
        // There but stopped: the last plan released it, and a new one wants it
        // again. Starting it keeps the volume and everything in it.
        ContainerState::Stopped => {
            if let Err(detail) = docker(&["start", &container]).await {
                discard_failed(scope, &container, network).await;
                return Err(ServiceError::Failed {
                    name: spec.name.clone(),
                    detail,
                });
            }
            return ready_or_discard(scope, service, network).await;
        }
        ContainerState::Absent => {}
    }

    // A plan's own copy keeps its data in a volume of its own.
    let mut docker_spec = docker_spec.clone();
    if let (Some(baseline), Scope::Plan(..)) = (&docker_spec.volume, scope) {
        start_from_baseline(baseline, &scope.volume_name(baseline), &docker_spec.image).await;
    }
    docker_spec.volume = docker_spec.volume.map(|v| scope.volume_name(&v));
    let args: Vec<String> = run_argv(&container, network, &host, key, spec, &docker_spec);

    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut service = service;
    if let Err(detail) = docker(&argv).await {
        if !stale_network(&detail) {
            discard_failed(scope, &container, network).await;
            return Err(ServiceError::Failed {
                name: spec.name.clone(),
                detail,
            });
        }
        // The runtime still lists the network but can no longer attach to it.
        // Drop it, make it again, and try once more.
        let _ = docker(&["rm", "-f", &container]).await;
        if docker(&["network", "rm", network]).await.is_err() && wslc::selected() == Ok(true) {
            // Made through the engine rather than wslc (an older factory used
            // `wslc system session run docker`): wslc lists it but can neither
            // use nor remove it, so recreating would only adopt it again.
            return Err(ServiceError::Failed {
                name: spec.name.clone(),
                detail: orphaned_network_hint(&detail, network, &container),
            });
        }
        let subnet = ensure_network(network).await?;
        let host = service_address(subnet, index);
        service.host = host.clone();
        let args = run_argv(&container, network, &host, key, spec, &docker_spec);
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        if let Err(retry) = docker(&argv).await {
            discard_failed(scope, &container, network).await;
            return Err(ServiceError::Failed {
                name: spec.name.clone(),
                detail: format!(
                    "{detail}\nRecreating the network `{network}` did not help: {retry}\n\
                     Try `network rm {network}` by hand, then start again."
                ),
            });
        }
    }

    // Started but never became ready: as unrecorded as a failed `run`, so
    // nothing else would take its container and network back.
    ready_or_discard(scope, service, network).await
}

/// Waits for a raised service, and takes a plan's container and network back
/// if it never becomes ready. Every path that ends in readiness -- a fresh
/// `run`, an adopted running container, a restarted stopped one (such as a
/// plan copy raised before `--rm` was used) -- goes through here, so none can
/// leave an unrecorded container behind.
async fn ready_or_discard(
    scope: &Scope,
    service: RunningService,
    network: &str,
) -> Result<RunningService, ServiceError> {
    let container = service.handle.clone();
    let ready = ready_service(service).await;
    if ready.is_err() {
        discard_failed(scope, &container, network).await;
    }
    ready
}

/// Takes back what a plan's failed `run` left: the container, if one was
/// created, and the network made for it, which nothing else would remove
/// because a failed raise is never recorded in the registry.
async fn discard_failed(scope: &Scope, container: &str, network: &str) {
    for argv in discard_argv(scope, container, network) {
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        let _ = docker(&args).await;
    }
}

/// The commands [`discard_failed`] runs: a plan's container and network, and
/// nothing for a shared resource, whose stopped container keeps its data.
fn discard_argv(scope: &Scope, container: &str, network: &str) -> Vec<Vec<String>> {
    if !matches!(scope, Scope::Plan(..)) {
        return Vec::new();
    }
    vec![
        vec!["rm".into(), "-f".into(), container.into()],
        vec!["network".into(), "rm".into(), network.into()],
    ]
}

/// Whether a key is one plan's own copy: a city key with the plan's hash
/// after it (`<name>-<8 hex>-<8 hex>`; see `plan_key`).
pub(super) fn is_plan_key(key: &str) -> bool {
    let hex8 = |s: &str| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let mut parts = key.rsplitn(3, '-');
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(name)) if hex8(a) && hex8(b) && !name.is_empty()
    )
}

/// Which containers and networks are a finished plan's leftovers.
///
/// `containers` are `(name, kingdom.city label)`; `networks` are names. Only a
/// plan key under one of `cities` (city keys) and not in `live` is picked, so
/// a shared resource, a live plan's copy and anything in another project are
/// never touched.
pub(super) fn leftovers(
    containers: &[(String, String)],
    networks: &[String],
    cities: &[String],
    live: &HashSet<String>,
) -> (Vec<String>, Vec<String>) {
    let dead = |key: &str| {
        is_plan_key(key)
            && !live.contains(key)
            && key
                .rsplit_once('-')
                .is_some_and(|(city, _)| cities.iter().any(|c| c == city))
    };
    let gone_containers = containers
        .iter()
        .filter(|(_, key)| dead(key))
        .map(|(name, _)| name.clone())
        .collect();
    let gone_networks = networks
        .iter()
        .filter(|n| n.strip_prefix("kingdom-").is_some_and(dead))
        .cloned()
        .collect();
    (gone_containers, gone_networks)
}

/// Removes finished plans' containers and networks that the registry no
/// longer knows about -- a server restart forgets what it raised, and a plan
/// that ends afterwards would otherwise leave both behind. Volumes are kept.
pub(super) async fn sweep_leftovers(cities: &[String], live: &HashSet<String>) {
    if cities.is_empty() || check_runtime().is_err() {
        return;
    }
    if let Err(e) = sweep_runtime(cities, live).await {
        leptos::logging::warn!(
            "could not list leftover resources with {}: {e}",
            command_prefix()
        );
    }
}

async fn sweep_runtime(cities: &[String], live: &HashSet<String>) -> Result<(), String> {
    let wsl = wslc::selected()?;
    let template = format!("{{{{.Names}}}}\t{{{{.Label \"{LABEL_CITY}\"}}}}");
    let listed = docker(&[
        "ps",
        "-a",
        "--filter",
        &format!("label={LABEL_CITY}"),
        "--format",
        if wsl { "json" } else { &template },
    ])
    .await?;
    let nets = docker(&[
        "network",
        "ls",
        "--format",
        if wsl { "json" } else { "{{.Name}}" },
    ])
    .await?;
    let containers: Vec<_> = if wsl {
        wsl_containers(&listed)?
    } else {
        listed
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(n, k)| (n.trim().to_string(), k.trim().to_string()))
            .collect()
    };
    let networks: Vec<_> = if wsl {
        #[derive(serde::Deserialize)]
        struct Network {
            #[serde(rename = "Name")]
            name: String,
        }
        nets.lines()
            .map(|line| serde_json::from_str::<Network>(line).map(|n| n.name))
            .collect::<Result<_, _>>()
            .map_err(|e| format!("invalid network listing: {e}"))?
    } else {
        nets.lines().map(|l| l.trim().to_string()).collect()
    };
    let (containers, networks) = leftovers(&containers, &networks, cities, live);
    for name in containers {
        if let Err(e) = docker(&["rm", "-f", &name]).await {
            leptos::logging::warn!("could not remove leftover container {name}: {e}");
        }
    }
    for name in networks {
        if let Err(e) = docker(&["network", "rm", &name]).await {
            leptos::logging::warn!("could not remove leftover network {name}: {e}");
        }
    }
    Ok(())
}

/// `wslc ps --format json` emits one object per line. Labels are flattened,
/// including commas inside WSL metadata. Require unique ownership fields and
/// a matching name; older plan containers predate the scope label.
fn wsl_containers(listed: &str) -> Result<Vec<(String, String)>, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Container {
        names: String,
        labels: String,
    }
    let mut containers = Vec::new();
    for line in listed.lines() {
        let Container { names, labels } =
            serde_json::from_str(line).map_err(|e| format!("invalid container listing: {e}"))?;
        let mut city = None;
        let mut service = None;
        let mut scope = None;
        for (key, value) in labels.split(',').filter_map(|l| l.split_once('=')) {
            let field = match key {
                LABEL_CITY => &mut city,
                LABEL_SERVICE => &mut service,
                "kingdom.scope" => &mut scope,
                _ => continue,
            };
            if value.is_empty() || field.replace(value).is_some() {
                return Err(format!("ambiguous {key} label on {names}"));
            }
        }
        let (Some(city), Some(service)) = (city, service) else {
            continue;
        };
        if scope.is_none_or(|s| s == "plan") && names == container_name(city, service) {
            containers.push((names, city.to_string()));
        }
    }
    Ok(containers)
}

/// What to tell the user when wslc lists a network it cannot use or remove.
fn orphaned_network_hint(detail: &str, network: &str, container: &str) -> String {
    format!(
        "{detail}\nwslc lists the network `{network}` but cannot use or remove it: it was \
         made outside wslc, by an older factory. Clear it, and the container left on it, \
         with `wslc system session run docker rm {container}` and \
         `wslc system session run docker network rm {network}`, then start again. \
         The data volume is kept."
    )
}

/// Whether a failed `run` says its network does not exist -- wslc's
/// `WSLC_E_NETWORK_NOT_FOUND` or Docker's `network X not found`.
fn stale_network(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    lower.contains("network_not_found")
        || lower.contains("network not found")
        || (lower.contains("network ") && lower.contains(" not found"))
}

/// Starts a plan's new volume as a copy of the project's own, if there is one.
///
/// A plan's volume otherwise starts empty, so the project seeds its database
/// from nothing on every work order -- slow for a project like one whose app
/// runs every migration and fixture on first boot. The volume the manifest
/// names (unsuffixed) is the project's main copy; cloning it means the plan's
/// app applies only what its branch adds on top.
///
/// Best effort throughout: no baseline, a baseline a running container is
/// writing (a hot copy of a database's files can be torn), or a failed copy
/// all fall back to the empty volume this replaced.
async fn start_from_baseline(baseline: &str, volume: &str, image: &str) {
    // Already there: a restart, or a plan that has its own data. Never touch it.
    if docker(&["volume", "inspect", volume]).await.is_ok() {
        return;
    }
    if docker(&["volume", "inspect", baseline]).await.is_err() {
        return;
    }
    let filter = format!("volume={baseline}");
    match docker(&["ps", "-q", "--filter", &filter]).await {
        Ok(busy) if busy.is_empty() => {}
        _ => return,
    }
    let args = clone_argv(baseline, volume, image);
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    if docker(&argv).await.is_err() {
        // A half-copied volume is worse than an empty one.
        let _ = docker(&["volume", "rm", volume]).await;
    }
}

/// The one-shot container that copies `from` into a new volume `to`.
///
/// Run with the service's own image, which is already pulled and has a shell,
/// rather than pulling another just to run `cp`.
fn clone_argv(from: &str, to: &str, image: &str) -> Vec<String> {
    [
        "run",
        "--rm",
        "--volume",
        &format!("{from}:/from:ro"),
        "--volume",
        &format!("{to}:/to"),
        "--entrypoint",
        "sh",
        image,
        "-c",
        "cp -a /from/. /to/",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

async fn ready_service(mut service: RunningService) -> Result<RunningService, ServiceError> {
    wait_until_ready(&service).await?;
    if wslc::selected().map_err(ServiceError::Unavailable)? {
        service.endpoint = Some(
            wslc::forward(
                &service.handle,
                &network_name(&service.key),
                &service.host,
                service.port,
            )
            .await
            .map_err(|detail| ServiceError::Failed {
                name: service.name.clone(),
                detail,
            })?,
        );
    }
    Ok(service)
}

/// Finds wells the King raised himself, when Kingdom cannot ask the daemon.
///
/// # Why this exists
///
/// Kingdom runs `docker` as itself and cannot answer a password prompt, so on a
/// machine where the socket is reachable only through `sudo` -- the King
/// deliberately out of the root-equivalent `docker` group -- it can neither
/// start a well nor *inspect* one. Without this, running the commands the
/// screen prints would achieve nothing: the container would stand there while
/// Kingdom, unable to see it, went on refusing to start an agent over a
/// database that was in fact up.
///
/// # Why a TCP connect is enough
///
/// It is the same question every client asks, and it is true exactly when a
/// plan handed the address would succeed -- the identical test
/// [`wait_until_ready`] already trusts for a container Kingdom started itself.
/// The address probed is the one [`by_hand`] prints, which is the *preferred*
/// subnet: the King creating the network from those commands creates the
/// network they name, so the two cannot disagree.
///
/// Something else answering there would have to be inside `172.31.0.0/16`, on
/// the exact host this scope's hash chose, on the declared port. Against that
/// unlikelihood stands the alternative, which is a King who has done everything
/// right being told his database is not running.
///
/// What is found is recorded with `ours: false`, so the sweep will never stop
/// it. See [`RunningService::ours`].
async fn stand_by_hand(
    scope: &Scope,
    key: &str,
    specs: &[(usize, &ServiceSpec)],
) -> Vec<RunningService> {
    let mut up = Vec::new();
    for (index, spec) in specs {
        let service = hand_raised(scope, key, *index, spec);
        if answering(&service.address()).await {
            up.push(service);
        }
    }
    up
}

/// What a well the King raised himself would be, if it is there.
///
/// Pure, and separate from the probe, so the thing that matters can be tested
/// without a daemon or a socket: that this describes the resource at the very
/// address [`by_hand`] told him to create, and that it is marked not Kingdom's
/// to stop.
fn hand_raised(scope: &Scope, key: &str, index: usize, spec: &ServiceSpec) -> RunningService {
    let ResourceKind::Docker(docker_spec) = &spec.kind;
    let subnet = preferred_subnet(&network_name(key));

    RunningService {
        name: spec.name.clone(),
        what: docker_spec.what(),
        host: service_address(subnet, index),
        port: spec.port,
        endpoint: None,
        handle: container_name(key, &spec.name),
        kind: spec.kind.wire_name(),
        scope: scope.kind(),
        key: key.to_string(),
        // Kingdom did not put this here and will not take it away.
        ours: false,
    }
}

/// Whether anything is listening at `host:port` right now.
///
/// One attempt, not a wait: this asks whether a well is *already* standing, and
/// a King who has not raised one should not be made to wait out a timeout on
/// every reconcile.
async fn answering(address: &str) -> bool {
    matches!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            tokio::net::TcpStream::connect(address),
        )
        .await,
        Ok(Ok(_))
    )
}

/// The full `docker run` for one service, as an argv.
///
/// Extracted so that [`ensure_one`] and [`by_hand`] cannot disagree. The King
/// is shown the command Kingdom would itself run, character for character,
/// because a printed command that has drifted from the real one is worse than
/// no printed command: he runs it, gets a container on the wrong address or
/// without the password its image needs, and the failure looks like Kingdom's.
fn run_argv(
    container: &str,
    network: &str,
    host: &str,
    key: &str,
    spec: &ServiceSpec,
    docker_spec: &kingdom_core::services::DockerSpec,
) -> Vec<String> {
    let mut args: Vec<String> = vec!["run".into(), "--detach".into()];
    // A plan's own copy is disposable: `--rm` so a container stopped by
    // anything -- a daemon restart, a crash, a hand -- does not linger. Its
    // data is in a named volume, which `--rm` keeps. Shared resources are
    // only ever stopped, so they keep their containers.
    let disposable = is_plan_key(key);
    if disposable {
        args.extend(["--rm".into(), "--label".into(), LABEL_PLAN.into()]);
    }
    args.extend([
        "--name".into(),
        container.into(),
        "--network".into(),
        network.into(),
        "--ip".into(),
        host.into(),
        "--label".into(),
        format!("{LABEL_CITY}={key}"),
        "--label".into(),
        format!("{LABEL_SERVICE}={}", spec.name),
        // Deliberately no `-p`. Nothing is published on the King's loopback, so
        // the service cannot take a port from him; he reaches it at the address
        // above, which Docker's own bridge route makes reachable.
    ]);
    if let Some(volume) = &docker_spec.volume {
        args.push("--volume".into());
        args.push(format!("{volume}:{}", data_dir_for(&docker_spec.image)));
    }
    // What the image needs in its **own** environment simply to start. Nothing
    // here is ever shown to an agent -- it is the opposite direction of travel
    // from the manifest's retired `env`. Without it `postgres:16` exits 1 on
    // first boot complaining about POSTGRES_PASSWORD, and all the King sees is
    // "never answered on port 5432".
    if let Some(known) = known_image(&docker_spec.image) {
        for (key, value) in known.boot {
            args.push("--env".into());
            args.push(format!("{key}={value}"));
        }
    }
    args.push(docker_spec.image.clone());
    args
}

/// The commands that raise this one service by hand, in order.
///
/// # Why the screen prints these at all
///
/// Kingdom runs `docker` as itself and cannot ask for a password, so on a
/// machine where reaching the daemon needs `sudo` -- the King deliberately not
/// in the `docker` group, because that group is root-equivalent -- Kingdom
/// cannot raise a well at all. The alternative to printing these is a King
/// reverse-engineering the container name, the `/24` and the boot environment
/// out of the source, which is a thing he should never have to read.
///
/// These describe the resource **from nothing**: create the network, then run
/// the container. Once a container exists, `docker start <handle>` is the whole
/// of it, which is what [`log_hint`]'s neighbour on the screen says.
///
/// The subnet is the *preferred* one, which is the right answer precisely
/// because nothing is standing yet: [`ensure_network`] only settles on a
/// different `/24` when this one is taken, and a King running these by hand is
/// creating the network these commands name.
pub(super) fn by_hand(key: &str, index: usize, spec: &ServiceSpec) -> Vec<String> {
    // The local sudo workaround cannot repair a remote WSL runtime.
    if wslc::selected() == Ok(true) {
        return Vec::new();
    }
    let ResourceKind::Docker(docker_spec) = &spec.kind;

    let network = network_name(key);
    let subnet = preferred_subnet(&network);
    let (a, b) = SUBNET_PREFIX;
    let host = service_address(subnet, index);
    let container = container_name(key, &spec.name);

    let create = vec![
        "network".to_string(),
        "create".to_string(),
        "--subnet".to_string(),
        format!("{a}.{b}.{subnet}.0/24"),
        network.clone(),
    ];
    let run = run_argv(&container, &network, &host, key, spec, docker_spec);

    [create, run]
        .iter()
        .map(|argv| command_line(argv))
        .collect()
}

/// One argv as a line the King can paste into a shell.
///
/// Quoted only where a value would otherwise be re-split or interpreted --
/// `docker run --name kingdom-x-db` reads as itself, and quoting every argument
/// of it would make a command he has to decipher rather than recognise.
fn command_line(argv: &[String]) -> String {
    let mut out = String::from("docker");
    for arg in argv {
        out.push(' ');
        let safe = !arg.is_empty()
            && arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+".contains(c));
        if safe {
            out.push_str(arg);
        } else {
            out.push('\'');
            out.push_str(&arg.replace('\'', r"'\''"));
            out.push('\'');
        }
    }
    out
}

/// Whether a container exists, and whether it is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerState {
    Running,
    Stopped,
    Absent,
}

async fn container_state(container: &str) -> ContainerState {
    let answer = if wslc::selected() == Ok(true) {
        docker(&["inspect", "--type", "container", "-f", "json", container])
            .await
            .map(|json| running_from_inspect(&json).to_string())
    } else {
        docker(&["inspect", "-f", "{{.State.Running}}", container]).await
    };
    match answer {
        Ok(answer) if answer.trim() == "true" => ContainerState::Running,
        Ok(_) => ContainerState::Stopped,
        Err(_) => ContainerState::Absent,
    }
}

/// Waits until the service answers on its port.
///
/// A TCP connect rather than a health check: it is the same question every
/// client asks, needs nothing installed in the image, and is true exactly when
/// a plan handed the address would succeed. `docker run` returns as soon as the
/// container is *created*, which for a database is well before it can be used.
async fn wait_until_ready(service: &RunningService) -> Result<(), ServiceError> {
    let deadline = std::time::Instant::now() + READY_TIMEOUT;
    let address = service.address();

    while std::time::Instant::now() < deadline {
        // The container dying is a settled answer -- keep waiting and the King
        // gets a timeout describing the wrong problem.
        if container_state(&service.handle).await != ContainerState::Running {
            return Err(ServiceError::Failed {
                name: service.name.clone(),
                detail: format!(
                    "the container stopped while starting; `{}` may say why",
                    log_hint(&service.handle)
                ),
            });
        }

        let connected = if wslc::selected().map_err(ServiceError::Unavailable)? {
            wslc::answering(&network_name(&service.key), &service.host, service.port).await
        } else {
            answering(&address).await
        };
        if connected {
            return Ok(());
        }

        tokio::time::sleep(READY_POLL).await;
    }

    Err(ServiceError::NeverReady {
        name: service.name.clone(),
        port: service.port,
        hint: log_hint(&service.handle),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WO-291: a plan's own container is started `--rm`; a shared one is not.
    #[test]
    fn only_a_plans_own_container_is_disposable() {
        let spec = ServiceSpec {
            name: "db".into(),
            port: 5432,
            kind: ResourceKind::Docker(kingdom_core::services::DockerSpec {
                image: "postgres:16".into(),
                volume: None,
            }),
        };
        let ResourceKind::Docker(d) = &spec.kind;
        let plan = "proj-0011aabb-ccddeeff";
        let run = run_argv("c", "n", "h", plan, &spec, d);
        assert!(run.contains(&"--rm".to_string()));
        assert!(run.contains(&LABEL_PLAN.to_string()));
        for shared in ["host", "proj-0011aabb"] {
            let run = run_argv("c", "n", "h", shared, &spec, d);
            assert!(!run.contains(&"--rm".to_string()), "{shared}");
        }
    }

    /// WO-291: a plan copy that never becomes ready -- including a legacy one
    /// raised without `--rm` and adopted or restarted -- is removed with its
    /// network; a shared resource that fails is left alone.
    #[test]
    fn a_failed_plan_copy_is_discarded_and_a_shared_one_kept() {
        let root = std::path::PathBuf::from("/tmp/city");
        let plan = Scope::Plan(root.clone(), kingdom_core::PlanId::new("p1"));
        let key = plan.key();
        let (c, n) = (container_name(&key, "db"), network_name(&key));
        assert_eq!(
            discard_argv(&plan, &c, &n),
            vec![
                vec!["rm".to_string(), "-f".into(), c.clone()],
                vec!["network".to_string(), "rm".into(), n.clone()],
            ]
        );
        assert!(discard_argv(&Scope::City(root), &c, &n).is_empty());
    }

    /// WO-291: only a finished plan's copy in an open project is swept.
    #[test]
    fn wsl_sweep_recognizes_legacy_names_but_not_conflicting_ownership() {
        let row = |labels: &str| {
            serde_json::json!({
                "Names": "kingdom-p-0011aabb-12345678-db",
                "Labels": labels,
            })
            .to_string()
        };
        let legacy = "kingdom.service=db,kingdom.city=p-0011aabb-12345678";
        let rows = [
            row(legacy),
            row(&format!("{legacy},kingdom.scope=project")),
            row("kingdom.service=db"),
            row("kingdom.service=other,kingdom.city=p-0011aabb-12345678"),
        ]
        .join("\r\n");
        assert_eq!(
            wsl_containers(&rows).unwrap(),
            vec![(
                "kingdom-p-0011aabb-12345678-db".to_string(),
                "p-0011aabb-12345678".to_string()
            )]
        );
        assert!(wsl_containers(&row(&format!("{legacy},kingdom.city=host"))).is_err());
        assert!(wsl_containers(&format!("{rows}\nnot json")).is_err());
    }

    #[test]
    fn leftovers_are_only_finished_plans_in_open_projects() {
        let containers = vec![
            (
                "kingdom-p-0011aabb-00000001-db".to_string(),
                "p-0011aabb-00000001".to_string(),
            ),
            (
                "kingdom-p-0011aabb-00000002-db".to_string(),
                "p-0011aabb-00000002".to_string(),
            ),
            (
                "kingdom-p-0011aabb-db".to_string(),
                "p-0011aabb".to_string(),
            ),
            ("kingdom-host-db".to_string(), "host".to_string()),
            (
                "kingdom-q-22334455-00000003-db".to_string(),
                "q-22334455-00000003".to_string(),
            ),
        ];
        let networks: Vec<String> = [
            "kingdom-p-0011aabb-00000001",
            "kingdom-p-0011aabb-00000002",
            "kingdom-p-0011aabb",
            "kingdom-host",
            "kingdom-p-0011aabb-extra-12345678-00000002",
            "bridge",
        ]
        .map(String::from)
        .to_vec();
        let live = HashSet::from(["p-0011aabb-00000002".to_string()]);
        let (c, n) = leftovers(&containers, &networks, &["p-0011aabb".into()], &live);
        assert_eq!(c, vec!["kingdom-p-0011aabb-00000001-db".to_string()]);
        assert_eq!(n, vec!["kingdom-p-0011aabb-00000001".to_string()]);
    }

    /// WO-290: wslc lists a network the runtime no longer knows, so `run` fails
    /// with this. It must be recognised so the network is recreated and retried.
    #[test]
    fn a_vanished_network_is_recognised_as_stale() {
        let wslc = "Network not found: 'kingdom-mommys-heart-5ffca19c-f9840edc'\nError code: WSLC_E_NETWORK_NOT_FOUND";
        assert!(stale_network(wslc));
        assert!(stale_network(
            "Error response from daemon: network kingdom-x not found"
        ));
        assert!(!stale_network(
            "Bind for 0.0.0.0:5432 failed: port is already allocated"
        ));
        assert!(!stale_network("pull access denied for postgres"));
    }

    #[test]
    fn wslc_inspect_json_yields_the_subnet_and_running_state() {
        // Captured from `wslc network inspect -f json` on a real network.
        let network = r#"[{"Driver":"bridge","IPAM":{"Config":[{"Gateway":"172.31.135.1","Subnet":"172.31.135.0/24"}],"Driver":"default"},"Name":"kingdom-x"}]"#;
        assert_eq!(subnets_from_inspect(network), "172.31.135.0/24");
        assert_eq!(third_octet(&subnets_from_inspect(network)), Some(135));
        assert_eq!(subnets_from_inspect("not json"), "");
        assert!(running_from_inspect(r#"[{"State":{"Running":true}}]"#));
        assert!(!running_from_inspect(r#"[{"State":{"Running":false}}]"#));
        assert!(!running_from_inspect(""));
    }
    use crate::services::city_key;

    /// WO-280: a plan's per-plan network must be removed when its resource is
    /// swept, or every finished plan leaks a `/24` of 172.31.0.0/16 until
    /// `ensure_network` finds no free subnet at all.
    #[test]
    fn sweeping_a_plans_resource_removes_its_network() {
        let root = std::path::Path::new("/tmp/city");
        let plan = kingdom_core::PlanId::new("p1");
        let key = crate::services::plan_key(root, &plan);
        let service = RunningService {
            name: "db".into(),
            what: "mongo:7".into(),
            host: "172.31.4.10".into(),
            port: 27017,
            endpoint: None,
            handle: container_name(&key, "db"),
            kind: "docker",
            scope: kingdom_core::ServiceScope::City,
            key: key.clone(),
            ours: true,
        };
        assert_eq!(
            teardown_argv(&service),
            vec![
                vec!["stop".to_string(), service.handle.clone()],
                vec!["rm".into(), "-f".into(), service.handle.clone()],
            ]
        );
        // Two services on one plan network: removed once, after both.
        let cache = RunningService {
            name: "cache".into(),
            handle: container_name(&key, "cache"),
            ..service.clone()
        };
        assert_eq!(
            networks_to_release(&[service.clone(), cache]),
            vec![network_name(&key)]
        );

        // The machine's own resource keeps its container and network.
        let host = RunningService {
            key: "host".into(),
            ..service
        };
        assert_eq!(
            teardown_argv(&host),
            vec![vec!["stop".to_string(), host.handle.clone()]]
        );
        assert!(networks_to_release(&[host]).is_empty());
    }

    /// The message a King with a running daemon and no group membership gets.
    ///
    /// The real stderr from Docker 24 and 27, both phrasings. Told to join a
    /// group or run rootless, and **not** told to start a daemon that is
    /// already up -- the command that reports success and changes nothing.
    #[test]
    fn a_refused_socket_is_not_diagnosed_as_a_stopped_daemon() {
        for detail in [
            "permission denied while trying to connect to the docker API at \
             unix:///var/run/docker.sock",
            "Got permission denied while trying to connect to the Docker \
             daemon socket at unix:///var/run/docker.sock: Get \
             \"http://%2Fvar%2Frun%2Fdocker.sock/v1.47/version\": dial unix \
             /var/run/docker.sock: connect: permission denied",
        ] {
            let said = diagnose(detail).to_string();
            assert!(
                !said.contains("systemctl start docker"),
                "told to start a daemon that is already running: {said}"
            );
            assert!(
                said.contains("docker` group") && said.contains("DOCKER_HOST"),
                "does not name either way out: {said}"
            );
        }
    }

    /// A daemon that is genuinely down still gets the command that fixes it.
    #[test]
    fn a_stopped_daemon_is_still_diagnosed_as_one() {
        let detail = "Cannot connect to the Docker daemon at \
                      unix:///var/run/docker.sock. Is the docker daemon running?";
        let said = diagnose(detail).to_string();
        assert!(
            said.contains("systemctl start docker"),
            "does not say how to start it: {said}"
        );
    }

    /// What the screen prints for a King who must raise a well himself.
    ///
    /// Pinned against the real shape of a Postgres declaration, because these
    /// are commands he will paste: the network must come first and carry the
    /// `/24` the container's `--ip` is inside, and the boot environment must be
    /// there or the container exits 1 and the failure looks like Kingdom's.
    #[test]
    fn the_commands_shown_are_the_commands_kingdom_would_run() {
        let spec = ServiceSpec {
            name: "db".into(),
            port: 5432,
            kind: ResourceKind::Docker(kingdom_core::services::DockerSpec {
                image: "postgres:16".into(),
                volume: Some("mommys-heart-db".into()),
            }),
        };
        let key = city_key(Path::new("/home/king/mommys-heart"));
        let shown = by_hand(&key, 0, &spec);

        assert_eq!(shown.len(), 2, "network then container: {shown:?}");

        let network = network_name(&key);
        let subnet = preferred_subnet(&network);
        let (a, b) = SUBNET_PREFIX;
        assert_eq!(
            shown[0],
            format!("docker network create --subnet {a}.{b}.{subnet}.0/24 {network}")
        );

        // The address the container is given must be inside the network just
        // created, or Docker refuses the run.
        let run = &shown[1];
        assert!(
            run.contains(&format!("--ip {a}.{b}.{subnet}.10")),
            "address is outside the subnet above: {run}"
        );
        assert!(run.contains("--env POSTGRES_PASSWORD=postgres"), "{run}");
        assert!(
            run.contains(&format!(
                "--volume mommys-heart-db:{}",
                data_dir_for("postgres:16")
            )),
            "{run}"
        );
        assert!(
            run.contains(&format!("--name {}", container_name(&key, "db"))),
            "{run}"
        );
        assert!(run.ends_with(" postgres:16"), "image comes last: {run}");
        // The same promise the raise makes: nothing on the King's loopback.
        assert!(!run.contains("-p "), "{run}");
    }

    /// The printed command and the run command are one list, not two.
    ///
    /// The failure this forbids is silent: a flag added to `ensure_one` alone
    /// leaves the King pasting a command that builds a subtly different
    /// container, and the divergence surfaces as a bug in his project.
    #[test]
    fn what_is_shown_cannot_drift_from_what_is_run() {
        let spec = ServiceSpec {
            name: "cache".into(),
            port: 6379,
            kind: ResourceKind::Docker(kingdom_core::services::DockerSpec {
                image: "redis:7".into(),
                volume: None,
            }),
        };
        let ResourceKind::Docker(docker_spec) = &spec.kind;
        let key = "host";
        let network = network_name(key);
        let subnet = preferred_subnet(&network);
        let host = service_address(subnet, 1);
        let container = container_name(key, &spec.name);

        let run = run_argv(&container, &network, &host, key, &spec, docker_spec);
        assert_eq!(
            by_hand(key, 1, &spec)[1],
            command_line(&run),
            "the screen and the daemon were handed different arguments"
        );
    }

    /// A value a shell would mangle is quoted; an ordinary one is left alone.
    #[test]
    fn a_shown_command_is_quoted_only_where_it_must_be() {
        assert_eq!(
            command_line(&["run".into(), "--name".into(), "kingdom-x-db".into()]),
            "docker run --name kingdom-x-db"
        );
        assert_eq!(
            command_line(&["--env".into(), "PASSWORD=a b".into()]),
            "docker --env 'PASSWORD=a b'"
        );
    }

    /// A well the King raised himself is looked for exactly where he was told
    /// to put it.
    ///
    /// The two halves of this feature are only useful together: the screen
    /// prints an address, and this is what goes looking at it. If they ever
    /// disagreed, a King who followed the instructions to the letter would
    /// still be told his database was not running.
    #[test]
    fn a_hand_raised_well_is_sought_at_the_address_the_screen_printed() {
        let spec = ServiceSpec {
            name: "db".into(),
            port: 5432,
            kind: ResourceKind::Docker(kingdom_core::services::DockerSpec {
                image: "postgres:16".into(),
                volume: Some("mommys-heart-db".into()),
            }),
        };
        let key = city_key(Path::new("/home/king/mommys-heart"));
        let scope = Scope::Host;

        let found = hand_raised(&scope, &key, 0, &spec);
        let printed = by_hand(&key, 0, &spec);

        assert!(
            printed[1].contains(&format!("--ip {}", found.host)),
            "looked for at {}, told to create at: {}",
            found.host,
            printed[1]
        );
        assert_eq!(found.address(), format!("{}:5432", found.host));
        assert_eq!(found.handle, container_name(&key, "db"));
        assert!(
            !found.ours,
            "Kingdom did not raise this and must never stop it"
        );
    }

    /// The probe answers the question a plan would ask, and nothing more.
    #[tokio::test]
    async fn only_something_actually_listening_counts_as_standing() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a free port");
        let live = listener.local_addr().unwrap().to_string();
        assert!(answering(&live).await, "{live} is bound and listening");

        // Port 1 needs root to bind, so no other test in this suite can take
        // it while this one runs -- which a port merely released back to the
        // ephemeral range cannot promise, and did not.
        let dead = "127.0.0.1:1";
        assert!(!answering(dead).await, "{dead} has nothing on it");
    }

    /// A path with spaces or dots still yields a name Docker will take.
    #[test]
    fn an_awkward_path_still_makes_a_usable_name() {
        let key = city_key(Path::new("/home/king/my project (v2)"));
        assert!(
            key.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{key} is not a usable container name fragment"
        );
        // And it is still a legal container name once wrapped.
        let container = container_name(&key, "db");
        assert!(container.starts_with("kingdom-"), "{container}");
    }

    /// Addresses are assigned from manifest order, which is what makes them
    /// knowable *before* the container exists -- and therefore substitutable
    /// into an environment variable.
    #[test]
    fn addresses_come_from_manifest_order() {
        assert_eq!(service_address(77, 0), "172.31.77.10");
        assert_eq!(service_address(77, 1), "172.31.77.11");
        // Clear of Docker's own gateway at .1, which it takes for itself on
        // every network it creates -- asked of a generated address rather than
        // of the constant, so this still holds if the numbering changes.
        let first = service_address(77, 0);
        let last_octet: u8 = first.rsplit('.').next().unwrap().parse().unwrap();
        assert!(last_octet > 1, "{first} collides with the bridge gateway");
    }

    /// A city's subnet is derived, not counted, so it survives a restart and
    /// does not depend on the order plans were opened in.
    #[test]
    fn a_citys_subnet_is_stable() {
        let key = city_key(Path::new("/home/king/work/shopfront"));
        assert_eq!(preferred_subnet(&key), preferred_subnet(&key));
    }

    /// Only Kingdom's own subnets are recognised.
    ///
    /// A city whose network someone recreated on `172.17.x` must not be read as
    /// ours, or services would be assigned addresses on a subnet the network
    /// does not actually cover.
    #[test]
    fn only_our_own_subnets_are_recognised() {
        assert_eq!(third_octet("172.31.77.0/24"), Some(77));
        assert_eq!(third_octet("172.31.0.0/24"), Some(0));
        assert_eq!(third_octet("172.17.0.0/16"), None);
        assert_eq!(third_octet("10.0.0.0/8"), None);
        assert_eq!(third_octet("nonsense"), None);
    }

    /// A plan's database starts as a copy of the project's, never a live mount.
    #[test]
    fn a_plans_volume_is_cloned_read_only_from_the_projects() {
        let argv = clone_argv("shop-db", "shop-db-0000abcd", "postgres:16");
        let line = argv.join(" ");
        assert!(line.contains("--volume shop-db:/from:ro"));
        assert!(line.contains("--volume shop-db-0000abcd:/to"));
        assert!(line.contains("--rm"));
        assert_eq!(argv.last().unwrap(), "cp -a /from/. /to/");
    }

    /// The data directory is looked up per image, so a manifest does not have
    /// to know where MongoDB keeps its files.
    #[test]
    fn a_volume_lands_where_the_image_keeps_its_data() {
        assert_eq!(data_dir_for("mongo:7"), "/data/db");
        assert_eq!(data_dir_for("postgres:16"), "/var/lib/postgresql/data");
        // Registry-qualified names resolve to the same answer.
        assert_eq!(data_dir_for("docker.io/library/mongo:7"), "/data/db");
        // An unknown image still gets something rather than failing.
        assert_eq!(data_dir_for("ghcr.io/someone/thing:1"), "/data");
    }

    /// A container is never published to the host.
    ///
    /// Pinned as a test because the temptation to add `-p` is exactly what the
    /// measurement in the module docs rules out: a published port is on the
    /// King's loopback, which is the one address a plan's namespace provably
    /// cannot reach.
    #[test]
    fn nothing_is_published_to_the_kings_loopback() {
        let source = include_str!("docker.rs");
        // The run arguments are built in `ensure_one`; no `-p`/`--publish`
        // anywhere in this module.
        assert!(
            !source.contains("\"--publish\""),
            "a published port cannot be reached from a plan's namespace"
        );
    }
}

/// Against a real Docker daemon. `cargo test -p kingdom-app --features ssr \
/// --no-default-features -- --ignored services_against_real_docker`
///
/// Ignored by default, the rule `kingdom-browser` follows for Chrome: the suite
/// has to run on a bare machine, and nothing in CI has a daemon. But the
/// interesting half of this module *is* the conversation with Docker, so it is
/// worth being able to run for real.
#[cfg(test)]
mod real_docker {
    use super::*;
    // The sharing half: these drive the real lifecycle end to end, so they
    // go in through the same entry points the server does.
    use crate::services::{address_for, plan_key, reconcile, registry, running_in, users_of};
    use kingdom_core::PlanId;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// These tests share the process-wide service registry, and one of them
    /// clears it to stand for a restart. Run in parallel, that wipes another's
    /// containers from under it, so each holds this for its whole run.
    pub(super) static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// The whole lifecycle: start, adopt, share, release, and keep the data.
    ///
    /// One test rather than five because each step needs the previous one's
    /// container, and five tests would either serialise by luck or fight over
    /// the same name.
    #[tokio::test]
    #[ignore = "needs a running Docker daemon"]
    async fn services_against_real_docker() {
        let _serial = ONE_AT_A_TIME.lock().await;
        let root = std::env::temp_dir().join("kingdom-services-real-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".kingdom")).expect("make the city");
        std::fs::write(
            root.join(kingdom_core::services::MANIFEST_PATH),
            r#"
            [[service]]
            name  = "cache"
            image = "redis:7-alpine"
            port  = 6379
            volume = "kingdom-services-real-test-data"

            # Declared exactly as the form now writes one: an image, a name and
            # nothing else. Postgres exits 1 on first boot without a password,
            # so this service comes up only if `known_image`'s boot environment
            # is actually passed to `docker run` -- which is the whole point of
            # the table. Its port is left out too, because the form fills that
            # in from the image.
            [[service]]
            name  = "pg"
            image = "postgres:16"
            port  = 5432
            "#,
        )
        .expect("write the manifest");

        let one = PlanId::new("real-plan-1");
        let two = PlanId::new("real-plan-2");

        // First plan starts the services.
        reconcile(vec![(one.clone(), root.clone())], Vec::new()).await;
        let up = running_in(&one, &root);
        assert_eq!(up.len(), 2, "the manifest declares a cache and a postgres");
        let service = up[0].clone();
        assert!(
            service.host.starts_with("172.31."),
            "expected a Kingdom subnet, got {}",
            service.host
        );

        // The address actually answers -- the whole claim, tested rather than
        // trusted.
        tokio::net::TcpStream::connect(service.address())
            .await
            .expect("the service must answer at the address we hand to plans");

        let mut connection = tokio::net::TcpStream::connect(service.address())
            .await
            .expect("connect to the cache through its advertised endpoint");
        connection
            .write_all(b"*1\r\n$4\r\nPING\r\n")
            .await
            .expect("send a Redis request");
        connection.shutdown().await.expect("finish sending");
        let mut response = [0; 7];
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            connection.read_exact(&mut response),
        )
        .await
        .expect("the transport must deliver a response")
        .expect("read the Redis response");
        assert_eq!(&response, b"+PONG\r\n");
        let mut trailing = Vec::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            connection.read_to_end(&mut trailing),
        )
        .await
        .expect("the transport must close after the request and response")
        .expect("finish reading the Redis response");
        assert!(trailing.is_empty());
        drop(connection);

        // And so does the Postgres, which is the case that could not start
        // before: nothing in the manifest gives it a password, so it comes up
        // only because `known_image` hands one to `docker run`.
        let postgres = up[1].clone();
        assert_eq!(postgres.name, "pg");
        tokio::net::TcpStream::connect(postgres.address())
            .await
            .expect("postgres must boot from the image's own defaults");

        // And that address is what a plan is told. `one` has no namespace here,
        // so it is told the container's address -- the shared-network answer,
        // and the fallback an isolated plan gets if its loopback relay could
        // not be raised.
        assert_eq!(address_for(&one, &service), service.address());

        // A second plan gets a copy of its own, never the first one's.
        reconcile(
            vec![(one.clone(), root.clone()), (two.clone(), root.clone())],
            Vec::new(),
        )
        .await;
        let again = running_in(&one, &root);
        assert_eq!(again[0].handle, service.handle, "adopted, not restarted");
        let theirs = running_in(&two, &root);
        assert_ne!(theirs[0].handle, service.handle, "each plan has its own");
        assert_ne!(theirs[0].address(), service.address());
        assert_eq!(users_of(&one, &root, "cache"), 1);
        assert_eq!(users_of(&two, &root, "cache"), 1);

        // Leave something behind, to prove the volume outlives the container.
        let written = docker(&[
            "exec",
            &service.handle,
            "redis-cli",
            "set",
            "kingdom-probe",
            "survived",
        ])
        .await;
        assert!(
            written.is_ok(),
            "could not write to the service: {written:?}"
        );
        let _ = docker(&["exec", &service.handle, "redis-cli", "save"]).await;

        // The other plan leaving does not stop this plan's copy.
        reconcile(vec![(one.clone(), root.clone())], Vec::new()).await;
        assert_eq!(users_of(&one, &root, "cache"), 1);
        assert_eq!(
            container_state(&service.handle).await,
            ContainerState::Running
        );
        assert_eq!(
            container_state(&theirs[0].handle).await,
            ContainerState::Stopped
        );

        // Its own plan leaving does.
        reconcile(Vec::new(), Vec::new()).await;
        assert_eq!(users_of(&one, &root, "cache"), 0);
        assert_eq!(
            container_state(&service.handle).await,
            ContainerState::Stopped
        );

        // The plan coming back gets it back, with its data.
        reconcile(vec![(one.clone(), root.clone())], Vec::new()).await;
        let restarted = running_in(&one, &root);
        assert_eq!(restarted[0].handle, service.handle);
        let read = docker(&["exec", &service.handle, "redis-cli", "get", "kingdom-probe"])
            .await
            .expect("read back");
        assert_eq!(
            read.trim(),
            "survived",
            "the volume must outlive the container -- that is the King's data"
        );

        // Tidy up: this test owns every name it used.
        reconcile(Vec::new(), Vec::new()).await;
        for handle in [
            &service.handle,
            &postgres.handle,
            &theirs[0].handle,
            &theirs[1].handle,
        ] {
            let _ = docker(&["rm", "-f", handle]).await;
        }
        for plan in [&one, &two] {
            let scope = crate::services::Scope::Plan(root.clone(), plan.clone());
            let _ = docker(&[
                "volume",
                "rm",
                &scope.volume_name("kingdom-services-real-test-data"),
            ])
            .await;
            let _ = docker(&["network", "rm", &network_name(&plan_key(&root, plan))]).await;
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A restart brings the well back to the agents that had it.
    ///
    /// The failure this whole change exists to fix. A container does not live
    /// in the server process but the registry does, so a restart -- which
    /// `cargo leptos watch` performs on every save -- used to leave five live
    /// agents with no database and every surface reporting "not started", until
    /// one of them happened to take a turn.
    ///
    /// Simulates the restart honestly: the registry is emptied **and** the
    /// container stopped, which is the state the previous server's last release
    /// leaves behind. What must come back is the *same* container with the
    /// *same* data, because adopt-rather-than-recreate is what the King's data
    /// depends on.
    #[tokio::test]
    #[ignore = "needs a running Docker daemon"]
    async fn a_restart_brings_the_well_back_to_the_agents_that_had_it() {
        let _serial = ONE_AT_A_TIME.lock().await;
        let root = std::env::temp_dir().join("kingdom-services-restart-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".kingdom")).expect("make the city");
        std::fs::write(
            root.join(kingdom_core::services::MANIFEST_PATH),
            r#"
            [[service]]
            name  = "cache"
            image = "redis:7-alpine"
            port  = 6379
            volume = "kingdom-services-restart-test-data"
            "#,
        )
        .expect("write the manifest");

        let alice = PlanId::new("restart-alice");
        let bob = PlanId::new("restart-bob");
        let population = vec![(alice.clone(), root.clone()), (bob.clone(), root.clone())];

        // A session in which two agents are working with a database up.
        reconcile(population.clone(), Vec::new()).await;
        let before = running_in(&alice, &root);
        assert_eq!(before.len(), 1);
        let service = before[0].clone();
        assert_eq!(users_of(&alice, &root, "cache"), 1);
        assert_eq!(users_of(&bob, &root, "cache"), 1);

        let written = docker(&[
            "exec",
            &service.handle,
            "redis-cli",
            "set",
            "kingdom-restart-probe",
            "survived",
        ])
        .await;
        assert!(written.is_ok(), "could not write: {written:?}");
        let _ = docker(&["exec", &service.handle, "redis-cli", "save"]).await;

        // The server stops. The registry goes with the process; the container
        // is left stopped, as the last release would have left it.
        let _ = docker(&["stop", &service.handle]).await;
        {
            let mut registry = registry();
            registry.running.clear();
            registry.users.clear();
        }
        assert!(
            running_in(&alice, &root).is_empty(),
            "the fixture must start from a server that knows nothing"
        );

        // The server starts again and opens the kingdom, which is the one call
        // this change adds.
        reconcile(population, Vec::new()).await;

        let after = running_in(&alice, &root);
        assert_eq!(after.len(), 1, "the well is standing again");
        assert_eq!(after[0].handle, service.handle, "adopted, not recreated");
        assert_eq!(
            after[0].address(),
            service.address(),
            "the address must survive a restart, or every agent's env is stale"
        );
        assert_eq!(
            users_of(&alice, &root, "cache"),
            1,
            "the agent that had it must be counted again"
        );

        // It answers, and the King's data is where he left it.
        tokio::net::TcpStream::connect(after[0].address())
            .await
            .expect("the service must answer at the address handed to plans");
        let read = docker(&[
            "exec",
            &service.handle,
            "redis-cli",
            "get",
            "kingdom-restart-probe",
        ])
        .await
        .expect("read back");
        assert_eq!(
            read.trim(),
            "survived",
            "a restart must not cost the King his data"
        );

        reconcile(Vec::new(), Vec::new()).await;
        let _ = docker(&["rm", "-f", &service.handle]).await;
        let _ = docker(&["rm", "-f", &container_name(&plan_key(&root, &bob), "cache")]).await;
        for plan in [&alice, &bob] {
            let scope = crate::services::Scope::Plan(root.clone(), plan.clone());
            let _ = docker(&[
                "volume",
                "rm",
                &scope.volume_name("kingdom-services-restart-test-data"),
            ])
            .await;
            let _ = docker(&["network", "rm", &network_name(&plan_key(&root, plan))]).await;
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A container that stops while the server still records it is started
    /// again by the next turn's `require` (WO-220).
    ///
    /// The registry outlives the container: it still lists the service, so
    /// `require` used to see nothing missing, never ran `docker start`, and left
    /// the agent pointed at a database that did not answer.
    #[tokio::test]
    #[ignore = "needs a running Docker daemon"]
    async fn a_container_that_stopped_under_a_live_plan_is_started_again() {
        let _serial = ONE_AT_A_TIME.lock().await;
        let root = std::env::temp_dir().join("kingdom-services-stopped-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".kingdom")).expect("make the city");
        std::fs::write(
            root.join(kingdom_core::services::MANIFEST_PATH),
            r#"
            [[service]]
            name  = "cache"
            image = "redis:7-alpine"
            port  = 6379
            "#,
        )
        .expect("write the manifest");

        let plan = PlanId::new("stopped-alice");
        crate::services::require(&plan, &root)
            .await
            .expect("first raise");
        let service = running_in(&plan, &root)[0].clone();

        // The container exits on its own; the server's registry is untouched.
        let _ = docker(&["stop", &service.handle]).await;
        assert_ne!(
            container_state(&service.handle).await,
            ContainerState::Running
        );

        // The next turn begins.
        let again = crate::services::require(&plan, &root).await;
        let state = container_state(&service.handle).await;

        reconcile(Vec::new(), Vec::new()).await;
        let _ = docker(&["rm", "-f", &service.handle]).await;
        let _ = docker(&["network", "rm", &network_name(&plan_key(&root, &plan))]).await;
        let _ = std::fs::remove_dir_all(&root);

        again.expect("require must succeed");
        assert_eq!(
            state,
            ContainerState::Running,
            "a stopped container must be started again before the turn"
        );
    }

    /// Two reconciles at once raise one container, not two.
    ///
    /// A kingdom opening, a plan opening and a turn beginning can all land
    /// within a second of each other. Without the `RAISING` guard two of them
    /// reach `docker run` for the same container name and the loser takes a
    /// bare "name already in use", which reads as a Kingdom bug rather than a
    /// race. Fired concurrently rather than in sequence, because in sequence
    /// this passes with no guard at all.
    #[tokio::test]
    #[ignore = "needs a running Docker daemon"]
    async fn concurrent_reconciles_raise_one_container() {
        let _serial = ONE_AT_A_TIME.lock().await;
        let root = std::env::temp_dir().join("kingdom-services-race-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".kingdom")).expect("make the city");
        std::fs::write(
            root.join(kingdom_core::services::MANIFEST_PATH),
            r#"
            [[service]]
            name  = "cache"
            image = "redis:7-alpine"
            port  = 6379
            "#,
        )
        .expect("write the manifest");

        // One plan, reconciled four times at once: its one copy must be raised
        // once.
        let plan = PlanId::new("race-plan");
        let key = plan_key(&root, &plan);
        let container = container_name(&key, "cache");
        let _ = docker(&["rm", "-f", &container]).await;

        let running: Vec<_> = (1..=4)
            .map(|_| {
                let plan = plan.clone();
                let root = root.clone();
                tokio::spawn(async move { reconcile(vec![(plan, root)], Vec::new()).await })
            })
            .collect();
        for handle in running {
            handle.await.expect("no reconcile may panic");
        }

        // One container by that name, and it is up.
        let found = docker(&[
            "ps",
            "--all",
            "--filter",
            &format!("name=^{container}$"),
            "--format",
            "{{.Names}}",
        ])
        .await
        .expect("docker must answer");
        assert_eq!(
            found.lines().filter(|l| !l.trim().is_empty()).count(),
            1,
            "four concurrent reconciles must leave exactly one container: {found}"
        );
        assert_eq!(container_state(&container).await, ContainerState::Running);

        reconcile(Vec::new(), Vec::new()).await;
        let _ = docker(&["rm", "-f", &container]).await;
        let _ = docker(&["network", "rm", &network_name(&key)]).await;
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// The five-agent rehearsal, driven end to end against real Docker.
///
/// `cargo test -p kingdom-app --features ssr --no-default-features -- \
///  --ignored five_agents_share_one_database`
///
/// Separate from the lifecycle test above because it proves a different claim:
/// not that one service starts and stops correctly, but that *five plans at
/// once* get one database and can see each other's writes. That is the whole
/// feature, and it is the one thing a unit test cannot reach.
#[cfg(test)]
mod five_agents {
    use super::*;
    use crate::services::{plan_key, reconcile, running_in, users_of, Scope};
    use kingdom_core::PlanId;
    use std::path::PathBuf;

    #[tokio::test]
    #[ignore = "needs a running Docker daemon and the seeded `shopfront` realm"]
    async fn five_agents_get_five_databases() {
        let _serial = super::real_docker::ONE_AT_A_TIME.lock().await;
        let Ok(city) = std::env::var("SHOPFRONT_CITY") else {
            eprintln!("set SHOPFRONT_CITY to the seeded shopfront city directory");
            return;
        };
        let root = std::path::PathBuf::from(city);
        let plans: Vec<PlanId> = (1..=5).map(|n| PlanId::new(format!("agent-{n}"))).collect();
        let population: Vec<(PlanId, PathBuf)> = plans
            .iter()
            .map(|plan| (plan.clone(), root.clone()))
            .collect();
        reconcile(population, Vec::new()).await;

        // Five addresses, five containers: no work order can touch another's
        // data.
        let mut handles = Vec::new();
        for plan in &plans {
            let up = running_in(plan, &root);
            assert_eq!(up.len(), 1, "the manifest declares exactly one service");
            assert_eq!(users_of(plan, &root, "db"), 1);
            handles.push((up[0].handle.clone(), up[0].address()));
        }
        handles.sort();
        handles.dedup_by(|a, b| a.0 == b.0 || a.1 == b.1);
        assert_eq!(handles.len(), 5, "each agent must have its own database");

        reconcile(Vec::new(), Vec::new()).await;
        for (plan, (handle, _)) in plans.iter().zip(&handles) {
            assert_eq!(container_state(handle).await, ContainerState::Stopped);
            let _ = docker(&["rm", "-f", handle]).await;
            let scope = Scope::Plan(root.clone(), plan.clone());
            let _ = docker(&["volume", "rm", &scope.volume_name("shopfront-db")]).await;
            let _ = docker(&["network", "rm", &network_name(&plan_key(&root, plan))]).await;
        }
    }
}

/// Against a real Docker daemon. `cargo test -p kingdom-app --features ssr \
/// --no-default-features -- --ignored a_host_well_serves_two_projects`
///
/// The claim the host scope makes, and the one that cannot be checked without
/// a daemon: **one** container, reached by plans working in two different
/// projects, released only when the last of them is done. Every other test of
/// the scope is about which file is read; this is about what actually runs.
#[cfg(test)]
mod host_scope {
    use super::*;
    use crate::services::{address_for, declare, reconcile, running_in, users_of_key};
    use kingdom_core::services::ServiceScope;
    use kingdom_core::PlanId;

    #[tokio::test]
    #[ignore = "needs a running Docker daemon"]
    async fn a_host_well_serves_two_projects() {
        let _serial = super::real_docker::ONE_AT_A_TIME.lock().await;
        let home = tempfile::tempdir().expect("a temporary profile");
        let _profile = crate::profile::testing::Profile::at(home.path());

        // Declared through the same path the form uses, so this proves the
        // write and the read together rather than one against a hand-made file.
        declare(
            &Scope::Host,
            &ServiceSpec {
                name: "scopecache".to_string(),
                port: 6379,
                kind: ResourceKind::Docker(kingdom_core::services::DockerSpec {
                    image: "redis:7-alpine".to_string(),
                    volume: None,
                }),
            },
        )
        .expect("the King's own manifest must be writable");

        // Two projects that declare nothing of their own. Whatever they reach
        // is the machine's, which is the point.
        let one = tempfile::tempdir().expect("project one");
        let two = tempfile::tempdir().expect("project two");
        let alice = PlanId::new("host-scope-alice");
        let bob = PlanId::new("host-scope-bob");

        // The *sharing* raise -- the parent's, which records drawers -- not this
        // module's, which only talks to Docker. Named in full because the two
        // are one word apart and mean different things.
        let raised = crate::services::raise(&Scope::Host, &[alice.clone()].into_iter().collect())
            .await
            .expect("the first plan raises it");
        assert_eq!(raised.len(), 1);
        assert_eq!(raised[0].scope, ServiceScope::Host);
        let container = raised[0].handle.clone();
        assert_eq!(container, "kingdom-host-scopecache");

        // A plan in a *different* project finds the same container standing.
        // Through `reconcile`, because that is what a second plan opening
        // actually does, and it must hand down *both* drawers -- the whole
        // population, not an increment.
        reconcile(
            vec![
                (alice.clone(), one.path().to_path_buf()),
                (bob.clone(), two.path().to_path_buf()),
            ],
            Vec::new(),
        )
        .await;
        let adopted = running_in(&bob, two.path());
        assert_eq!(
            adopted[0].address(),
            raised[0].address(),
            "two projects must reach one address, or the scope means nothing"
        );
        assert_eq!(users_of_key("host", "scopecache"), 2);

        // And both are told the same address. Neither plan has a namespace
        // here, so both get the container's own address; an isolated plan would
        // be told its own loopback instead.
        for plan in [&alice, &bob] {
            assert_eq!(
                address_for(plan, &raised[0]),
                raised[0].address(),
                "a plan on the machine's network reaches the container directly"
            );
        }

        // One project finishing does not take it from the other. This is the
        // reference count spanning cities, which is the whole difference
        // between a host well and a city one. Alice finishing means she is no
        // longer in the population; Bob still is.
        reconcile(vec![(bob.clone(), two.path().to_path_buf())], Vec::new()).await;
        assert_eq!(users_of_key("host", "scopecache"), 1);
        assert_eq!(
            container_state(&container).await,
            ContainerState::Running,
            "another project is still using it"
        );

        // And the last one out stops it: an empty population, which is also
        // what closing the kingdom hands down.
        reconcile(Vec::new(), Vec::new()).await;
        assert_eq!(users_of_key("host", "scopecache"), 0);
        assert_eq!(container_state(&container).await, ContainerState::Stopped);

        let _ = docker(&["rm", "-f", &container]).await;
        let _ = docker(&["network", "rm", &network_name("host")]).await;
    }
}
