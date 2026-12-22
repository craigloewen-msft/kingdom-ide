#![cfg(all(unix, feature = "ssr"))]

use kingdom_app::services::{city_key, reconcile};
use std::fs;
use std::os::unix::{fs::PermissionsExt, process::CommandExt};
use std::process::Command;

/// After a restart the registry is empty, but the runtime still has a plan's DB.
#[tokio::test]
async fn removes_finished_plan_after_restart() {
    // Isolate PATH from the test runner and never call a real container runtime.
    const CHILD: &str = "wslc-sweep-fixture";
    if std::env::args_os().next().is_some_and(|arg| arg == CHILD) {
        reconcile(vec![], vec![std::env::current_dir().unwrap()]).await;
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let key = format!("{}-1234abcd", city_key(&root));
    let runtime = root.join("wslc");
    fs::write(
        &runtime,
        r#"#!/bin/sh
printf '%s\n' "$*" >> calls
case "$1" in
    ps|list|network)
        if [ "$2" != rm ]; then
            case " $* " in
                *' --format json '*) ;;
                *) echo 'Invalid format: supported types are json, table' >> calls; exit 1 ;;
            esac
            if [ "$1" = network ]; then
                echo '{"Name":"kingdom-KEY"}'
            else
                printf '%s\n' '{"Names":"kingdom-KEY-db","State":"running","Labels":"com.microsoft.wsl.container.metadata={\"V1\":{\"Flags\":1,\"Ports\":[]}},kingdom.city=KEY,kingdom.scope=plan,kingdom.service=db"}'
            fi
            exit 0
        fi ;;
esac
printf '%s\n' "$*" >> removals
"#.replace("KEY", &key),
    ).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(root.join("removals"), "").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .arg0(CHILD)
        .args(["--exact", "removes_finished_plan_after_restart"])
        .env_clear()
        .env("PATH", &root)
        .env("FACTORY_CONTAINER_RUNTIME", "wslc")
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        fs::read_to_string(root.join("removals")).unwrap(),
        format!("rm -f kingdom-{key}-db\nnetwork rm kingdom-{key}\n"),
        "WSL runtime trace:\n{}",
        fs::read_to_string(root.join("calls")).unwrap()
    );
}
