#![allow(clippy::panic, clippy::unwrap_used, reason = "test code")]

use std::fs;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use keel_dotnet::{Dotnet, Task, listening_ports};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("keel {name} {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Right after a stop, a port may take a moment to be released.
fn assert_free(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpListener::bind(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "port {port} is still taken");
        thread::sleep(Duration::from_millis(100));
    }
}

/// Collects lines until one contains `wanted`.
fn wait_for(lines: &Receiver<String>, wanted: &str) -> Vec<String> {
    let mut seen = Vec::new();
    while let Ok(line) = lines.recv_timeout(Duration::from_secs(60)) {
        let found = line.contains(wanted);
        seen.push(line);
        if found {
            return seen;
        }
    }
    panic!("no line with {wanted:?} in {seen:#?}");
}

fn ports(task: &Task) -> Vec<u16> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let group = task.group();
        let mut found = listening_ports(std::slice::from_ref(&group)).unwrap();
        if let Some(ports) = found.remove(&group.id()) {
            return ports.into_iter().collect();
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("nothing is listening");
}

/// A stand-in for the SDK whose "app" is a child of its own, as with `dotnet run`,
/// and needs a moment to shut down.
#[cfg(unix)]
#[test]
fn builds_runs_finds_the_port_and_lets_the_app_shut_down() {
    use std::os::unix::fs::PermissionsExt;

    let dir = folder("fake dotnet");
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let script = dir.join("dotnet");
    fs::write(
        &script,
        r#"#!/bin/sh
if [ "$1" = build ]; then echo "built $MSBUILDTERMINALLOGGER"; exit 0; fi
(
    trap 'sleep 1; echo "app shut down"; kill $server; exit 0' TERM
    /usr/bin/nc -l 127.0.0.1 "$PORT" &
    server=$!
    echo "app started" >&2
    wait
) &
wait
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let dotnet = Dotnet::new(&script, vec![("PORT".into(), port.to_string().into())]);
    let project = dir.join("app.csproj");
    let (output, lines) = channel();

    let mut build = dotnet.build(&project, output.clone()).unwrap();
    wait_for(&lines, "built off");
    while build.try_wait().unwrap().is_none() {
        thread::sleep(Duration::from_millis(10));
    }

    let run = dotnet.run(&project, output).unwrap();
    wait_for(&lines, "app started");
    assert_eq!(ports(&run), [port]);
    run.stop().unwrap();
    wait_for(&lines, "app shut down");
    assert_free(port);
    fs::remove_dir_all(dir).unwrap();
}

/// The same with the real SDK: `cargo test -p keel-dotnet -- --ignored`.
#[test]
#[ignore = "needs the .NET SDK"]
fn runs_a_real_web_app() {
    let dir = folder("real dotnet");
    let project = dir.join("app.csproj");
    fs::write(
        &project,
        r#"<Project Sdk="Microsoft.NET.Sdk.Web">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings>
    <RollForward>Major</RollForward>
  </PropertyGroup>
</Project>
"#,
    )
    .unwrap();
    fs::write(
        dir.join("Program.cs"),
        "var app = WebApplication.Create(args);\napp.Run();\n",
    )
    .unwrap();
    let env = vec![("ASPNETCORE_URLS".into(), "http://127.0.0.1:0".into())];
    let dotnet = Dotnet::new("dotnet", env);
    let (output, lines) = channel();

    let mut build = dotnet.build(&project, output.clone()).unwrap();
    let status = loop {
        if let Some(status) = build.try_wait().unwrap() {
            break status;
        }
        thread::sleep(Duration::from_millis(100));
    };
    assert!(
        status.success(),
        "{:#?}",
        lines.try_iter().collect::<Vec<_>>()
    );

    let run = dotnet.run(&project, output).unwrap();
    let started = wait_for(&lines, "Now listening on");
    // Windows may strip the colors without a console, and only kills.
    if cfg!(unix) {
        assert!(
            started.iter().any(|line| line.contains('\u{1b}')),
            "no color codes: {started:#?}"
        );
    }
    // Found by the group or job of `dotnet run`, so the app is in it.
    let port = ports(&run)[0];
    run.stop().unwrap();
    if cfg!(unix) {
        wait_for(&lines, "Application is shutting down");
    }
    assert_free(port);
    fs::remove_dir_all(dir).unwrap();
}
