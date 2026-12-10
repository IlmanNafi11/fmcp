//! `fmcp health` subcommand (plan 04, task 6): GET `<url>/health`, exit 0
//! when healthy, exit 1 otherwise (Docker HEALTHCHECK contract).
//!
//! The live case drives the real `serve` binary; failure cases use stub
//! loopback TCP servers. Exit codes are asserted exactly (0/1), so a clap
//! parse error (exit 2) cannot masquerade as a health failure.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use assert_cmd::prelude::*;

fn fmcp() -> Command {
    Command::cargo_bin("fmcp").unwrap()
}

/// Spawn `serve` on an ephemeral port; returns the child and bound address.
fn spawn_serve(dir: &Path) -> (Child, String) {
    let cfg_path = dir.join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = \"127.0.0.1:0\"\n").unwrap();
    let mut child = fmcp()
        .env("FMCP_DATA_DIR", dir)
        .args(["serve", "--config"])
        .arg(&cfg_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("[serve stderr] {line}");
        }
    });
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(addr) = line.strip_prefix("listening on ") {
                let _ = tx.send(addr.trim().to_owned());
                return;
            }
        }
    });
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(addr) => (child, addr),
        Err(_) => {
            let _ = child.kill();
            panic!("serve did not print a listening line within 30s");
        }
    }
}

/// One-shot loopback stub: accepts one connection, optionally replies with
/// `response`, then closes. `None` hangs until the client gives up.
fn stub_server(response: Option<&'static str>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            match response {
                Some(resp) => {
                    let _ = stream.write_all(resp.as_bytes());
                }
                None => {
                    let _ = stream.read(&mut buf);
                }
            }
        }
    });
    addr
}

fn run_health(url: &str) -> std::process::Output {
    fmcp().args(["health", "--url", url]).output().unwrap()
}

#[test]
fn health_exit_zero_when_server_healthy() {
    let dir = tempfile::tempdir().unwrap();
    let (mut child, addr) = spawn_serve(dir.path());

    let bare = run_health(&format!("http://{addr}"));
    let with_path = run_health(&format!("http://{addr}/health"));

    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(
        bare.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&bare.stderr)
    );
    assert_eq!(
        with_path.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&with_path.stderr)
    );
}

#[test]
fn health_exit_one_when_connection_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let out = run_health(&format!("http://{addr}"));
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn health_exit_one_on_http_500() {
    let addr = stub_server(Some(
        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ));
    let out = run_health(&format!("http://{addr}"));
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn health_exit_one_promptly_when_server_hangs() {
    let addr = stub_server(None);
    let start = Instant::now();
    let out = run_health(&format!("http://{addr}"));
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        start.elapsed() < Duration::from_secs(15),
        "health check took {:?}",
        start.elapsed()
    );
}
