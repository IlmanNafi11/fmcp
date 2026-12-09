//! Architecture guard (plan 02 T7): the pinned `rmcp` SDK may only be used
//! inside crate `fmcp-mcp`. Scans every other crate's `src/` for `rmcp::`
//! (assistant-chat-file exclusion is unnecessary here: scan hits are
//! violations by definition of the constraint).

use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    // CARGO_MANIFEST_DIR = crates/fmcp-server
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

#[test]
fn no_rmcp_outside_fmcp_mcp_crate() {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    let mut violations: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&crates_dir)
        .expect("read crates/")
        .flatten()
    {
        let crate_path = entry.path();
        if !crate_path.is_dir() || crate_path.file_name().is_some_and(|n| n == "fmcp-mcp") {
            continue;
        }
        let mut files = Vec::new();
        collect_rs(&crate_path.join("src"), &mut files);
        for file in files {
            let src = std::fs::read_to_string(&file).expect("read source");
            for (i, line) in src.lines().enumerate() {
                let trimmed = line.trim();
                // Doc comments mentioning the SDK name are not usage; code
                // references (`use ` or path `::`) are.
                if trimmed.contains("rmcp::") || trimmed.starts_with("use rmcp") {
                    violations.push(format!("{}:{}: {}", file.display(), i + 1, trimmed));
                }
            }
        }
    }
    assert!(
        violations.is_empty(),
        "rmcp must stay inside fmcp-mcp; violations:\n{}",
        violations.join("\n")
    );
}
