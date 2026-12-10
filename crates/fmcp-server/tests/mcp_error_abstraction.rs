//! T18 acceptance: client-facing MCP errors are abstracted by category.
//!
//! 1. Each `UpstreamError` category maps to the fixed JSON-RPC code/message
//!    with `data: None`; the raw secret-laden detail never appears in the
//!    message (asserted structurally + by serialization).
//! 2. Source scan of the client path (`fmcp-mcp/src/inbound/**` +
//!    `fmcp-server/src/**`): `client_rpc_error` is the only client-path
//!    constructor of `ErrorData` (the `-32601` sentinel in the handler is
//!    the single allowed `method_not_found`), and no module there formats
//!    `{e}`/`{err}` into a client error message.
//!
//! `fmcp-mcp/src/connect.rs` is deliberately out of scan scope: its
//! `RelayClient` answers upstream-initiated requests, so its errors go to
//! the upstream peer, not to the FMCP client. `inbound/relay.rs` (T19) is
//! the same: its decline errors answer the upstream peer. Both are
//! exempted by basename below; every other inbound module stays scanned.

use fmcp_mcp::error::UpstreamError;
use fmcp_server::handlers::mcp_errormap::client_rpc_error;
use std::path::{Path, PathBuf};

const SECRET: &str = "secret detail: token=sk-live-12345 internal-host=db.internal";

fn assert_abstract(err: UpstreamError, code: i32, message: &str) {
    let mapped = client_rpc_error(&err);
    assert_eq!(mapped.code.0, code, "code for {:?}", mapped.message);
    assert_eq!(mapped.message.as_ref(), message);
    assert!(mapped.data.is_none(), "client error must carry no data");
    let json = serde_json::to_string(&mapped).expect("serialize ErrorData");
    assert!(
        !json.contains(SECRET) && !json.contains("sk-live-12345"),
        "raw detail leaked to client: {json}"
    );
}

#[test]
fn unavailable_maps_to_fixed_message_without_detail() {
    assert_abstract(
        UpstreamError::Unavailable(SECRET.into()),
        -32603,
        "upstream unavailable",
    );
}

#[test]
fn auth_required_maps_to_fixed_message_without_detail() {
    assert_abstract(
        UpstreamError::AuthRequired(SECRET.into()),
        -32603,
        "upstream authorization required",
    );
}

#[test]
fn protocol_maps_to_fixed_message_without_detail() {
    assert_abstract(
        UpstreamError::Protocol(SECRET.into()),
        -32603,
        "upstream protocol error",
    );
}

#[test]
fn config_maps_to_fixed_message_without_detail() {
    assert_abstract(
        UpstreamError::Config(SECRET.into()),
        -32603,
        "upstream configuration error",
    );
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Strip `//` line comments so doc prose cannot trip (or hide) the scan.
fn code_lines(src: &str) -> Vec<(usize, String)> {
    src.lines()
        .enumerate()
        .map(|(i, l)| {
            let code = match l.find("//") {
                Some(pos) => &l[..pos],
                None => l,
            };
            (i + 1, code.trim().to_owned())
        })
        .filter(|(_, l)| !l.is_empty())
        .collect()
}

#[test]
fn client_error_construction_is_confined_to_errormap_module() {
    let root = workspace_root();
    // Client path only: inbound handler/transport + server mounts.
    // connect.rs RelayClient errors answer the upstream peer (T19).
    let mut files = Vec::new();
    collect_rs(&root.join("crates/fmcp-mcp/src/inbound"), &mut files);
    collect_rs(&root.join("crates/fmcp-server/src"), &mut files);
    assert!(!files.is_empty());

    let errormap = root.join("crates/fmcp-mcp/src/inbound/errormap.rs");
    let handler = root.join("crates/fmcp-mcp/src/inbound/handler.rs");
    // T19 relay errors answer the upstream peer (like connect.rs), never
    // the FMCP client; exempted by exact path so new inbound modules stay
    // scanned by default.
    let relay_exempt = root.join("crates/fmcp-mcp/src/inbound/relay.rs");
    assert!(errormap.exists(), "errormap module must exist");
    assert!(handler.exists(), "inbound handler must exist");
    assert!(relay_exempt.exists(), "relay module must exist");

    // T18 single exit point: ErrorData::new / internal_error(...) only in errormap.rs.
    let constructed = [
        "ErrorData::new",
        "::internal_error(",
        "ErrorData::internal_error",
    ];
    // Single allowed sentinel there: -32601 for unlisted tools.
    let allowed_sentinel = ["method_not_found"];

    let mut violations: Vec<String> = Vec::new();
    for file in &files {
        let is_errormap = file == &errormap;
        let is_handler = file == &handler;
        let is_relay = file == &relay_exempt;
        let src = std::fs::read_to_string(file).expect("read source");
        for (lineno, line) in code_lines(&src) {
            for needle in constructed {
                if line.contains(needle) && !is_errormap && !is_relay {
                    violations.push(format!(
                        "{}:{}: client error constructed outside errormap: {line}",
                        file.display(),
                        lineno
                    ));
                }
            }
            for needle in allowed_sentinel {
                let bad = line.contains(needle) && !(is_errormap || is_handler || is_relay);
                if bad {
                    violations.push(format!(
                        "{}:{}: method_not_found sentinel outside handler/errormap: {line}",
                        file.display(),
                        lineno
                    ));
                }
            }
            // handler.rs must not build its own -32603; it calls client_rpc_error.
            if is_handler && (line.contains("ErrorData::new") || line.contains("INTERNAL_ERROR")) {
                violations.push(format!(
                    "{}:{}: handler constructs client error directly, use client_rpc_error: {line}",
                    file.display(),
                    lineno
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "client error abstraction violated:\n{}",
        violations.join("\n")
    );

    // errormap.rs itself must construct exactly the fixed mapping.
    let errormap_src = std::fs::read_to_string(&errormap).expect("read errormap");
    assert!(
        errormap_src.contains("pub fn client_rpc_error"),
        "errormap must expose client_rpc_error"
    );
    assert!(
        errormap_src.contains("ErrorData::new"),
        "errormap must be the ErrorData constructor site"
    );
}

#[test]
fn no_formatted_error_detail_reaches_client_messages() {
    let root = workspace_root();
    let mut files = Vec::new();
    collect_rs(&root.join("crates/fmcp-mcp/src/inbound"), &mut files);
    collect_rs(&root.join("crates/fmcp-server/src"), &mut files);
    assert!(!files.is_empty());

    let mut violations: Vec<String> = Vec::new();
    for file in &files {
        let src = std::fs::read_to_string(file).expect("read source");
        for (lineno, line) in code_lines(&src) {
            // A client message embedding the raw error: format!("...{e}...")
            // / {err} / detail() interpolated into a string literal.
            let looks_like_client_msg = line.contains("internal_error(")
                || line.contains("ErrorData::new")
                || line.contains("message");
            let leaks_detail =
                (line.contains("{e}") || line.contains("{err}")) && looks_like_client_msg;
            if leaks_detail {
                violations.push(format!(
                    "{}:{}: formatted error detail in client message: {line}",
                    file.display(),
                    lineno
                ));
            }
            if line.contains("ErrorData::new")
                && (line.contains("{e}") || line.contains("{err}") || line.contains(".detail()"))
            {
                violations.push(format!(
                    "{}:{}: ErrorData::new interpolates raw detail: {line}",
                    file.display(),
                    lineno
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "raw error detail formatted into a client message:\n{}",
        violations.join("\n")
    );
}
