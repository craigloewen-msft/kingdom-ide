//! Disposable WSL trial. Fixed operations only; not an application entry point.
use native_ops::{fresh_worktree, Hunt, WORKTREE_DIR};
use regex::Regex;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs};

const FILES: usize = 512;
const SOURCE: &str = "#[test]\nfn check() { assert_eq!(2 + 2, 4); } // fixture_marker\n";

fn fixture_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    // A caller's repository, worktree, index and config must never select
    // where `git add` or `git commit` writes, even on direct invocation.
    for (name, _) in env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    if env::args().any(|arg| arg == "--mounted") {
        command.env("GIT_INDEX_FILE", ".git/linux-index");
    }
    command
}

fn run(dir: &Path, program: &Path, args: &[&str]) -> String {
    let out = fixture_command(program)
        .current_dir(dir)
        .args(args)
        .env_remove("CARGO_TARGET_DIR")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{program:?} {args:?}: {} {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn search(dir: &Path) -> String {
    Hunt {
        re: Regex::new("fixture_marker").unwrap(),
        root: dir.into(),
        search_path: dir.into(),
        include: None,
        exclude: None,
        max_results: 50,
    }
    .run()
}

fn shell() -> PathBuf {
    if cfg!(windows) {
        // Do not resolve bash.exe through PATH: that can be the WSL launcher.
        let git = git_path();
        git.parent().unwrap().parent().unwrap().join("bin/bash.exe")
    } else {
        "bash".into()
    }
}

fn git_path() -> PathBuf {
    let (lookup, arg) = if cfg!(windows) {
        ("where.exe", "git.exe")
    } else {
        ("which", "git")
    };
    run(Path::new("."), Path::new(lookup), &[arg])
        .lines()
        .next()
        .unwrap()
        .into()
}

fn prepare(root: &Path, git_path: &Path) -> Value {
    let git = |args: &[&str]| run(root, git_path, args);
    git(&["init", "-q"]);
    fs::write(
        root.join(".gitignore"),
        "/.kingdom/\n/target/\n/Cargo.lock\n",
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='trial'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), SOURCE).unwrap();
    for i in 0..FILES {
        let dir = root.join(format!("data/{}", i / 32));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{i}.txt")), "a".repeat(4096)).unwrap();
    }
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Trial",
        "-c",
        "user.email=trial@example.invalid",
        "commit",
        "-qm",
        "fixture",
    ]);
    let head = git(&["rev-parse", "HEAD"]);
    let tree = root.join(WORKTREE_DIR).join("order one");
    let path = tree.to_str().unwrap();
    git(&fresh_worktree("trial", path, "HEAD"));
    assert!(search(&tree).contains("lib.rs:2:"));
    let mut edited = SOURCE.replace("2 + 2", "3 + 1");
    // The cancellation test waits for this real Cargo test process to start.
    if env::args().any(|arg| arg == "--slow-test") {
        edited.push_str(
            r#"#[test]
fn slow() {
    std::fs::write("running", std::process::id().to_string()).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(30));
}
"#,
        );
    }
    fs::write(tree.join("src/lib.rs"), edited).unwrap();
    let bash = shell();
    let output = run(
        &tree,
        &bash,
        &[
            "--noprofile",
            "--norc",
            "-ec",
            "rustc -vV; cargo test --lib --offline",
        ],
    );
    assert!(output.contains("1 passed"));
    let host = output
        .lines()
        .find(|line| line.starts_with("host:"))
        .unwrap();
    assert!(host.contains(env::consts::OS), "{host}");
    let code = fixture_command(&bash)
        .current_dir(&tree)
        .args(["--noprofile", "--norc", "-c", "exit 37"])
        .stdin(Stdio::null())
        .status()
        .unwrap()
        .code();
    assert_eq!(code, Some(37));
    let diff = run(&tree, git_path, &["diff", "--", "src/lib.rs"]);
    assert!(diff.contains("3 + 1"));
    git(&["worktree", "remove", "--force", path]);
    assert!(!tree.exists());
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert!(git(&["status", "--porcelain"]).is_empty());
    assert_eq!(fs::read_to_string(root.join("src/lib.rs")).unwrap(), SOURCE);
    json!({"cwd":tree,"bash":bash,"host":host,"exit":code,"diff":diff,"files":FILES,"bytes":FILES*4096})
}

// Keep the owner of the temporary directory *outside* the job. The worker
// waits for a start message so it cannot spawn anything before assignment.
#[cfg(windows)]
fn supervise_job(child: &std::process::Child) -> impl FnOnce() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: unnamed, non-inheritable job; both handles remain live for
    // assignment. Each information buffer matches its class and size.
    let job = unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        assert!(!raw.is_null(), "{}", io::Error::last_os_error());
        let job = OwnedHandle::from_raw_handle(raw);
        assert_ne!(
            SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                std::mem::size_of_val(&limits) as u32
            ),
            0,
            "{}",
            io::Error::last_os_error()
        );
        assert_ne!(
            AssignProcessToJobObject(raw, child.as_raw_handle()),
            0,
            "{}",
            io::Error::last_os_error()
        );
        job
    };
    move || unsafe {
        // SAFETY: the job is still owned here. Wait for all descendants,
        // not only the worker, to release their files before deleting them.
        let raw = job.as_raw_handle();
        assert_ne!(
            TerminateJobObject(raw, 1),
            0,
            "{}",
            io::Error::last_os_error()
        );
        let start = Instant::now();
        loop {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            assert_ne!(
                QueryInformationJobObject(
                    raw,
                    JobObjectBasicAccountingInformation,
                    std::ptr::from_mut(&mut info).cast(),
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut()
                ),
                0,
                "{}",
                io::Error::last_os_error()
            );
            if info.ActiveProcesses == 0 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "job did not stop");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn main() -> io::Result<()> {
    let mounted = env::args().any(|arg| arg == "--mounted");
    if env::args().nth(1).as_deref() == Some("--worker") {
        return worker(mounted);
    }
    let temp = tempfile::Builder::new()
        .prefix("Trial space é ")
        .tempdir()?;
    let mut command = Command::new(env::current_exe()?);
    command
        .arg("--worker")
        .args(env::args_os().skip(1))
        .stdin(Stdio::piped());
    if !mounted {
        command.current_dir(temp.path());
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn()?;
    #[cfg(windows)]
    let stop = supervise_job(&child);
    #[cfg(unix)]
    let stop = {
        let group = child.id() as i32;
        // SAFETY: this child leads its own group and has not been reaped.
        move || unsafe {
            libc::kill(-group, libc::SIGKILL);
        }
    };
    let mut pipe = child.stdin.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if line == "cancel" || tx.send(line).is_err() {
                break;
            }
        }
    });
    let result = (|| {
        reply(
            json!({"version":1, "os":env::consts::OS, "pid":std::process::id(), "worker":child.id()}),
        )?;
        writeln!(pipe, "start")?;
        loop {
            use std::sync::mpsc::RecvTimeoutError::*;
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => writeln!(pipe, "{line}")?,
                Err(Disconnected) => break,
                Err(Timeout) => {
                    if let Some(status) = child.try_wait()? {
                        if !status.success() {
                            return Err(io::Error::other(status.to_string()));
                        }
                        break;
                    }
                }
            }
        }
        Ok(())
    })();
    if child.try_wait()?.is_none() {
        stop();
    }
    child.wait()?;
    temp.close()?;
    result
}

fn reply(value: Value) -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "{value}")?;
    output.flush()
}

fn worker(mounted: bool) -> io::Result<()> {
    let mut input = io::stdin().lock().lines();
    if input.next().transpose()?.as_deref() != Some("start") {
        return Ok(());
    }
    let git = git_path();
    let root = if mounted {
        env::current_dir()?
    } else {
        // Never prepare in an existing checkout, even if invoked by hand.
        let path = env::current_dir()?.join("fixture");
        fs::create_dir(&path)?;
        path
    };
    reply(json!({"root":root,"git":git}))?;
    for line in input {
        let line = line?;
        let start = Instant::now();
        let result = match line.as_str() {
            "prepare" if !mounted => prepare(&root, &git),
            "search" => json!(search(&root)),
            "git" => {
                assert!(run(
                    &root,
                    &git,
                    &["--no-optional-locks", "status", "--porcelain"]
                )
                .is_empty());
                json!(run(&root, &git, &["diff"]))
            }
            "build" => {
                let output = run(
                    &root,
                    Path::new("cargo"),
                    &[
                        "test",
                        "--lib",
                        "--offline",
                        "--target-dir",
                        if cfg!(windows) {
                            "target/windows"
                        } else {
                            "target/linux"
                        },
                    ],
                );
                json!(output.contains("1 passed"))
            }
            _ => panic!("unknown trial operation"),
        };
        reply(json!({"op":line,"us":start.elapsed().as_micros(),"result":result}))?;
    }
    Ok(())
}
