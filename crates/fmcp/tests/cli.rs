//! Binary integration tests: `fmcp admin create` + `fmcp serve` (plan 01, task 7).
//!
//! Each test owns a tempdir data dir and drives the real binary. `serve` binds
//! `127.0.0.1:0` and reports the actual address on stdout, so the tests never
//! depend on a fixed port.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use assert_cmd::prelude::*;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

fn fmcp() -> Command {
    Command::cargo_bin("fmcp").unwrap()
}

/// Run `admin create --password-stdin`, feeding the password on stdin.
fn create_admin(dir: &Path, email: &str, password: &str) -> std::process::Output {
    let mut child = fmcp()
        .env("FMCP_DATA_DIR", dir)
        .args(["admin", "create", "--email", email, "--password-stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{password}\n").as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn create_admin_ok(dir: &Path, email: &str, password: &str) {
    let output = create_admin(dir, email, password);
    assert!(
        output.status.success(),
        "admin create failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Running `fmcp serve` bound to an ephemeral port.
struct Serve {
    child: Child,
    addr: String,
}

impl Drop for Serve {
    fn drop(&mut self) {
        // SIGTERM exercises the same graceful path production uses, so the
        // child flushes and exits 0 instead of dying mid-write on SIGKILL.
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawn `serve` with a config file binding port 0 and wait for the reported
/// address. Log lines on stderr are forwarded so a failed boot is visible.
fn spawn_serve(dir: &Path, env: &[(&str, &str)]) -> Serve {
    let cfg_path = dir.join("fmcp.toml");
    std::fs::write(&cfg_path, "http_listen = \"127.0.0.1:0\"\n").unwrap();

    let mut cmd = fmcp();
    cmd.env("FMCP_DATA_DIR", dir)
        .args(["serve", "--config"])
        .arg(&cfg_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        cmd.env(key, value);
    }

    let mut child = cmd.spawn().unwrap();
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
        Ok(addr) => Serve { child, addr },
        Err(_) => {
            let _ = child.kill();
            panic!("serve did not print a listening line within 30s");
        }
    }
}

/// Minimal HTTP/1.1 client: `Connection: close`, so the body ends at EOF.
fn request(addr: &str, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let body = body.unwrap_or("");
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let status = raw
        .split_whitespace()
        .nth(1)
        .expect("HTTP status line")
        .parse()
        .unwrap();
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    (status, body)
}

fn login(addr: &str, email: &str, password: &str) -> (u16, String) {
    let body = format!(r#"{{"email":"{email}","password":"{password}"}}"#);
    request(addr, "POST", "/api/login", Some(&body))
}

#[test]
fn admin_create_then_login_works() {
    let dir = tempfile::tempdir().unwrap();
    create_admin_ok(dir.path(), EMAIL, PASSWORD);

    let serve = spawn_serve(dir.path(), &[]);
    let (status, body) = request(&serve.addr, "GET", "/health", None);
    assert_eq!(status, 200, "body: {body}");

    let (status, body) = login(&serve.addr, EMAIL, PASSWORD);
    assert_eq!(status, 200, "body: {body}");
    assert!(body.contains(EMAIL), "body: {body}");
}

#[test]
fn boot_seeds_admin_from_env_when_store_empty() {
    let dir = tempfile::tempdir().unwrap();
    let serve = spawn_serve(
        dir.path(),
        &[
            ("FMCP_ADMIN_EMAIL", "seed@b.c"),
            ("FMCP_ADMIN_PASSWORD", PASSWORD),
        ],
    );
    let (status, body) = login(&serve.addr, "seed@b.c", PASSWORD);
    assert_eq!(status, 200, "body: {body}");
}

#[test]
fn boot_does_not_seed_when_an_admin_exists() {
    let dir = tempfile::tempdir().unwrap();
    create_admin_ok(dir.path(), EMAIL, PASSWORD);

    let serve = spawn_serve(
        dir.path(),
        &[
            ("FMCP_ADMIN_EMAIL", "seed@b.c"),
            ("FMCP_ADMIN_PASSWORD", PASSWORD),
        ],
    );
    let (status, _) = login(&serve.addr, "seed@b.c", PASSWORD);
    assert_eq!(status, 401, "seeding must not run when an admin exists");
    let (status, _) = login(&serve.addr, EMAIL, PASSWORD);
    assert_eq!(status, 200);
}

#[test]
fn admin_create_allows_extra_admins_but_rejects_duplicate_email() {
    let dir = tempfile::tempdir().unwrap();
    create_admin_ok(dir.path(), EMAIL, PASSWORD);
    create_admin_ok(dir.path(), "second@b.c", PASSWORD);

    let output = create_admin(dir.path(), EMAIL, PASSWORD);
    assert!(!output.status.success(), "duplicate email must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.to_lowercase().contains("conflict"),
        "stderr: {stderr}"
    );
}
