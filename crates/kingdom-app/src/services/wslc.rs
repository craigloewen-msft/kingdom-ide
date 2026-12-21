//! Transport to containers in WSL's separate runtime VM.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::task::JoinHandle;

struct Forward {
    address: SocketAddr,
    task: JoinHandle<()>,
}

static FORWARDS: OnceLock<Mutex<HashMap<String, Forward>>> = OnceLock::new();

fn forwards() -> std::sync::MutexGuard<'static, HashMap<String, Forward>> {
    FORWARDS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(super) fn selected() -> Result<bool, String> {
    // Tests exercise the local-Docker paths and must not read the process
    // environment; the default itself is pinned by `runtime`'s own test.
    if cfg!(test) {
        return Ok(false);
    }
    runtime(crate::profile::env("CONTAINER_RUNTIME").as_deref())
}

fn runtime(value: Option<&str>) -> Result<bool, String> {
    match value {
        Some("docker") => Ok(false),
        None | Some("wslc") => Ok(true),
        Some(other) => Err(format!(
            "unknown KINGDOM_CONTAINER_RUNTIME `{other}`; use `docker` or `wslc`"
        )),
    }
}

/// The small image the probe and the tunnel run `nc` from. The runtime's
/// bridge addresses are reachable only from inside its VM, and wslc's own
/// verbs reach it through a container, so a throwaway one joins the service's
/// network for each probe or connection.
const HELPER_IMAGE: &str = "alpine:3.20";

/// A native `wslc` command.
pub(super) fn command() -> Command {
    let mut command = Command::new("wslc");
    command.kill_on_drop(true);
    command
}

/// `wslc run` for a throwaway helper on `network` that runs `nc` with `nc_args`.
fn helper_args(network: &str, interactive: bool, nc_args: &[&str]) -> Vec<String> {
    let mut args = vec!["run".to_string(), "--rm".into()];
    if interactive {
        args.push("--interactive".into());
    }
    args.extend([
        "--network".into(),
        network.into(),
        HELPER_IMAGE.into(),
        "nc".into(),
    ]);
    args.extend(nc_args.iter().map(|a| a.to_string()));
    args
}

pub(super) async fn answering(network: &str, host: &str, port: u16) -> bool {
    // Both values are assigned by Kingdom, never shell input from a manifest.
    let Ok(host) = host.parse::<IpAddr>() else {
        return false;
    };
    matches!(
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            command()
                .args(helper_args(
                    network,
                    false,
                    &["-z", "-w", "2", &host.to_string(), &port.to_string()],
                ))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status(),
        )
        .await,
        Ok(Ok(status)) if status.success()
    )
}

/// A separate port per container, reachable through slirp's non-loopback path.
/// The runtime's bridge addresses are not routes in the user's WSL distro.
pub(super) async fn forward(
    container: &str,
    network: &str,
    host: &str,
    port: u16,
) -> Result<String, String> {
    if let Some(existing) = forwards().get(container) {
        if !existing.task.is_finished() {
            return Ok(existing.address.to_string());
        }
    }

    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    // Select the default-route interface without sending a packet.
    socket
        .connect("192.0.2.1:9")
        .map_err(|e| format!("cannot find the WSL distro's network address: {e}"))?;
    let ip = socket.local_addr().map_err(|e| e.to_string())?.ip();
    if ip.is_loopback() || ip.is_unspecified() {
        return Err("wslc needs a non-loopback distro address for isolated plans".into());
    }
    let listener = TcpListener::bind(SocketAddr::new(ip, 0))
        .await
        .map_err(|e| format!("cannot open the wslc service tunnel: {e}"))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    let host = host.to_string();
    let name = container.to_string();
    let network = network.to_string();
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, peer) = match listener.accept().await {
                Ok(connection) => connection,
                Err(e) => {
                    eprintln!("wslc tunnel for {name} stopped: {e}");
                    break;
                }
            };
            if peer.ip() != address.ip() && !peer.ip().is_loopback() {
                eprintln!("wslc tunnel for {name} refused a non-local connection from {peer}");
                continue;
            }
            let host = host.clone();
            let name = name.clone();
            let network = network.clone();
            tokio::spawn(async move {
                let result = async {
                    let mut child = command()
                        .args(helper_args(&network, true, &[&host, &port.to_string()]))
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::inherit())
                        .spawn()?;
                    let mut input = child.stdin.take().expect("piped stdin");
                    let mut output = child.stdout.take().expect("piped stdout");
                    let (mut read, mut write) = stream.split();
                    tokio::try_join!(
                        async {
                            tokio::io::copy(&mut read, &mut input).await?;
                            drop(input);
                            Ok::<(), std::io::Error>(())
                        },
                        async {
                            tokio::io::copy(&mut output, &mut write).await?;
                            write.shutdown().await
                        },
                    )?;
                    Ok::<(), std::io::Error>(())
                }
                .await;
                if let Err(e) = result {
                    eprintln!("wslc tunnel for {name} failed: {e}");
                }
            });
        }
    });
    if let Some(old) = forwards().insert(container.to_string(), Forward { address, task }) {
        old.task.abort();
    }
    Ok(address.to_string())
}

pub(super) fn stop(container: &str) {
    if let Some(forward) = forwards().remove(container) {
        forward.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_runtime_is_the_default_and_invalid_choices_are_errors() {
        assert_eq!(runtime(None), Ok(true));
        assert_eq!(runtime(Some("docker")), Ok(false));
        assert_eq!(runtime(Some("wslc")), Ok(true));
        assert!(runtime(Some("podman")).unwrap_err().contains("podman"));
        assert!(runtime(Some("")).is_err());
    }

    #[test]
    fn remote_commands_are_native_wslc_verbs() {
        let command = command();
        let command = command.as_std();
        assert_eq!(command.get_program(), "wslc");
        assert_eq!(command.get_args().count(), 0);
        assert_eq!(
            helper_args("kingdom-x", true, &["10.0.0.5", "6379"]),
            [
                "run",
                "--rm",
                "--interactive",
                "--network",
                "kingdom-x",
                HELPER_IMAGE,
                "nc",
                "10.0.0.5",
                "6379"
            ]
        );
    }

    /// Every wslc call must use a native verb (`wslc network`, `wslc run`,
    /// ...), never `wslc system session run` into the runtime VM.
    #[test]
    fn no_wslc_command_goes_through_the_system_session() {
        let needle = format!("\"{}\", \"{}\"", "system", "session");
        let docker_needle = format!("wslc {} {} run", "system", "session");
        for (name, source) in [
            ("wslc.rs", include_str!("wslc.rs")),
            ("docker.rs", include_str!("docker.rs")),
        ] {
            // Only the code itself, not this test's own module.
            let code = source.split("#[cfg(test)]").next().unwrap();
            assert!(
                !code.contains(&needle) && !code.contains(&docker_needle),
                "{name} still runs commands through `wslc system session run`"
            );
        }
    }
}
