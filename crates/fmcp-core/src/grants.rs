//! Pure grant/visibility matcher (SPEC.md §Code Style; plan-03 T15).
//!
use std::collections::HashMap;

use glob::Pattern as GlobPattern;

use crate::error::FmcpError;

/// Glob over raw tool names: full-match, case-sensitive, `*`/`?` wildcards
/// (`*` also matches `__`). Invalid patterns never match.
#[derive(Debug, Clone)]
pub struct Pattern(GlobPattern);

impl Pattern {
    pub fn parse(pattern: &str) -> Result<Self, FmcpError> {
        GlobPattern::new(pattern)
            .map(Pattern)
            .map_err(|e| FmcpError::Config(format!("invalid tool pattern {pattern:?}: {e}")))
    }

    pub fn matches(&self, name: &str) -> bool {
        self.0.matches(name)
    }
}

/// A literal `__` in a name escapes to `_u_` inside exposed names.
pub fn escape_name(name: &str) -> String {
    name.replace("__", "_u_")
}

fn unescape_name(name: &str) -> String {
    name.replace("_u_", "__")
}

/// Reference to a raw upstream tool: server slug + raw tool name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRef {
    pub server_slug: String,
    pub tool: String,
}

impl ToolRef {
    /// `__<slug>__<tool>` with both parts escaped.
    pub fn exposed_name(&self) -> String {
        format!(
            "__{}__{}",
            escape_name(&self.server_slug),
            escape_name(&self.tool)
        )
    }
}

/// Parse an exposed name back into a [`ToolRef`] (roundtrip); `None` when
/// malformed.
pub fn parse_exposed(exposed: &str) -> Option<ToolRef> {
    let rest = exposed.strip_prefix("__")?;
    let (slug, tool) = rest.split_once("__")?;
    // Escaped parts never contain `__`; a leftover one means malformed input.
    if slug.contains("__") || tool.contains("__") {
        return None;
    }
    Some(ToolRef {
        server_slug: unescape_name(slug),
        tool: unescape_name(tool),
    })
}

/// Key grant target id (same shape as `fmcp_store`'s `GrantTarget`; the
/// matcher lives in the bottom crate, so it owns its copy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantTarget {
    Server(String),
    Vmcp(String),
}

/// Key grant / VMCP rule mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantMode {
    All,
    Include,
    Exclude,
}

/// One key grant, resolved to its target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGrant {
    pub target: GrantTarget,
    pub tool_pattern: Option<String>,
    pub mode: GrantMode,
}

/// One VMCP rule over one upstream server. `All` rules act as include-all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedVmcpRule {
    pub vmcp_id: String,
    pub vmcp_slug: String,
    pub server_id: String,
    pub tool_pattern: Option<String>,
    pub mode: GrantMode,
}

/// Raw tool definition as served by an upstream (same shape as
/// `fmcp_mcp::types::ToolDef`; core stays dependency-free).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub input_schema: serde_json::Value,
}

/// A server's cached tool snapshot, keyed by id and slug.
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamTools {
    pub server_id: String,
    pub slug: String,
    pub tools: Vec<ToolDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolSource {
    /// Directly granted upstream server: (server_id, raw tool name).
    Server(String, String),
    /// Via a virtual MCP: (vmcp_id, server_id, raw tool name).
    Vmcp(String, String, String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExposedTool {
    pub exposed_name: String,
    pub source: ToolSource,
    pub tool_def: ToolDef,
}

fn pattern_matches(pattern: &Option<String>, name: &str) -> bool {
    match pattern {
        Some(p) => Pattern::parse(p)
            .map(|pat| pat.matches(name))
            .unwrap_or(false),
        None => true,
    }
}

/// Key-level visibility for one target's tool under a grant set:
/// include beats exclude; `All` never narrows.
fn key_grant_visible(grants: &[&ResolvedGrant], tool: &str) -> bool {
    let mut has_include = false;
    for g in grants {
        if g.mode == GrantMode::Include {
            has_include = true;
            if pattern_matches(&g.tool_pattern, tool) {
                return true;
            }
        }
    }
    if has_include {
        return false;
    }
    !grants
        .iter()
        .any(|g| g.mode == GrantMode::Exclude && pattern_matches(&g.tool_pattern, tool))
}

/// VMCP rule visibility for one server's tool: include beats exclude.
fn rules_visible(rules: &[&ResolvedVmcpRule], tool: &str) -> bool {
    let mut has_include = false;
    for r in rules {
        if r.mode != GrantMode::Exclude {
            has_include = true;
            if r.mode == GrantMode::All || pattern_matches(&r.tool_pattern, tool) {
                return true;
            }
        }
    }
    if has_include {
        return false;
    }
    !rules
        .iter()
        .any(|r| r.mode == GrantMode::Exclude && pattern_matches(&r.tool_pattern, tool))
}

/// Pure, I/O-free visibility rule. VMCP-wins dedupe guarantees unique
/// `exposed_name`s; output is sorted by exposed name.
pub fn visible_tools(
    key_grants: &[ResolvedGrant],
    vmcp_rules: &[ResolvedVmcpRule],
    upstreams: &[UpstreamTools],
) -> Vec<ExposedTool> {
    let mut by_name: HashMap<String, ExposedTool> = HashMap::new();

    // VMCP views first: duplicate exposed names resolve VMCP-wins.
    let mut vmcp_ids: Vec<&str> = Vec::new();
    for g in key_grants {
        if let GrantTarget::Vmcp(id) = &g.target
            && !vmcp_ids.contains(&id.as_str())
        {
            vmcp_ids.push(id);
        }
    }
    for vmcp_id in vmcp_ids {
        let grants: Vec<&ResolvedGrant> = key_grants
            .iter()
            .filter(|g| g.target == GrantTarget::Vmcp(vmcp_id.to_owned()))
            .collect();
        let vmcp_slug = vmcp_rules
            .iter()
            .find(|r| r.vmcp_id == vmcp_id)
            .map(|r| r.vmcp_slug.clone());
        let Some(vmcp_slug) = vmcp_slug else {
            continue;
        };
        for upstream in upstreams {
            let rules: Vec<&ResolvedVmcpRule> = vmcp_rules
                .iter()
                .filter(|r| r.vmcp_id == vmcp_id && r.server_id == upstream.server_id)
                .collect();
            if rules.is_empty() {
                continue;
            }
            for tool in &upstream.tools {
                if rules_visible(&rules, &tool.name) && key_grant_visible(&grants, &tool.name) {
                    let exposed_name =
                        format!("__{}__{}", escape_name(&vmcp_slug), escape_name(&tool.name));
                    by_name.entry(exposed_name.clone()).or_insert(ExposedTool {
                        exposed_name,
                        source: ToolSource::Vmcp(
                            vmcp_id.to_owned(),
                            upstream.server_id.clone(),
                            tool.name.clone(),
                        ),
                        tool_def: tool.clone(),
                    });
                }
            }
        }
    }

    // Direct server grants.
    for upstream in upstreams {
        let grants: Vec<&ResolvedGrant> = key_grants
            .iter()
            .filter(|g| g.target == GrantTarget::Server(upstream.server_id.clone()))
            .collect();
        if grants.is_empty() {
            continue;
        }
        for tool in &upstream.tools {
            if key_grant_visible(&grants, &tool.name) {
                let exposed_name = format!(
                    "__{}__{}",
                    escape_name(&upstream.slug),
                    escape_name(&tool.name)
                );
                by_name.entry(exposed_name.clone()).or_insert(ExposedTool {
                    exposed_name,
                    source: ToolSource::Server(upstream.server_id.clone(), tool.name.clone()),
                    tool_def: tool.clone(),
                });
            }
        }
    }

    let mut out: Vec<ExposedTool> = by_name.into_values().collect();
    out.sort_by(|a, b| a.exposed_name.cmp(&b.exposed_name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    use GrantMode::{All, Exclude, Include};
    use GrantTarget::{Server, Vmcp};

    fn tool(name: &str) -> ToolDef {
        ToolDef {
            name: name.to_owned(),
            title: None,
            description: None,
            input_schema: serde_json::json!({ "type": "object" }),
        }
    }

    fn upstream(server_id: &str, slug: &str, names: &[&str]) -> UpstreamTools {
        UpstreamTools {
            server_id: server_id.to_owned(),
            slug: slug.to_owned(),
            tools: names.iter().map(|n| tool(n)).collect(),
        }
    }

    fn grant(target: GrantTarget, pattern: Option<&str>, mode: GrantMode) -> ResolvedGrant {
        ResolvedGrant {
            target,
            tool_pattern: pattern.map(str::to_owned),
            mode,
        }
    }

    fn rule(
        vmcp_id: &str,
        vmcp_slug: &str,
        server_id: &str,
        pattern: Option<&str>,
        mode: GrantMode,
    ) -> ResolvedVmcpRule {
        ResolvedVmcpRule {
            vmcp_id: vmcp_id.to_owned(),
            vmcp_slug: vmcp_slug.to_owned(),
            server_id: server_id.to_owned(),
            tool_pattern: pattern.map(str::to_owned),
            mode,
        }
    }

    fn sorted(out: &[ExposedTool]) -> Vec<&str> {
        let mut names: Vec<&str> = out.iter().map(|e| e.exposed_name.as_str()).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn table_direct_grants() {
        let upstreams = [upstream(
            "s1",
            "svc",
            &["get_users", "admin_reset", "list_all"],
        )];
        let cases: &[(&str, Vec<ResolvedGrant>, &[&str])] = &[
            ("no_grant_sees_nothing", vec![], &[]),
            (
                "all_grant_exposes_all",
                vec![grant(Server("s1".to_owned()), None, All)],
                &["__svc__admin_reset", "__svc__get_users", "__svc__list_all"],
            ),
            (
                "include_whitelists",
                vec![grant(Server("s1".to_owned()), Some("get_*"), Include)],
                &["__svc__get_users"],
            ),
            (
                "exclude_blacklists",
                vec![grant(Server("s1".to_owned()), Some("admin_*"), Exclude)],
                &["__svc__get_users", "__svc__list_all"],
            ),
            (
                "include_beats_exclude",
                vec![
                    grant(Server("s1".to_owned()), Some("get_*"), Include),
                    grant(Server("s1".to_owned()), Some("get_users"), Exclude),
                ],
                &["__svc__get_users"],
            ),
            (
                "grant_for_other_server_ignores",
                vec![grant(Server("s2".to_owned()), None, All)],
                &[],
            ),
        ];
        for (name, grants, expected) in cases {
            let out = visible_tools(grants, &[], &upstreams);
            assert_eq!(sorted(&out), *expected, "case {name}");
        }
    }

    #[test]
    fn exclude_never_hidden_by_key_grant() {
        let upstreams = [upstream("s1", "svc", &["get_users", "admin_reset"])];
        let grants = [grant(Vmcp("v1".to_owned()), None, All)];
        let rules = [rule("v1", "vm1", "s1", Some("admin_*"), Exclude)];
        let out = visible_tools(&grants, &rules, &upstreams);
        // A key-level `all` grant cannot undo the VMCP's exclude.
        assert_eq!(sorted(&out), ["__vm1__get_users"]);
    }

    #[test]
    fn direct_grant_is_union() {
        let upstreams = [upstream(
            "s1",
            "svc",
            &["get_users", "post_issue", "admin_reset"],
        )];
        let grants = [
            grant(Server("s1".to_owned()), Some("get_*"), Include),
            grant(Vmcp("v1".to_owned()), None, All),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("get_*"), Exclude),
            rule("v1", "vm1", "s1", Some("admin_*"), Exclude),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        // get_users survives the VMCP excludes via the direct view;
        // post_issue arrives only through the VMCP view; admin_reset nowhere.
        assert_eq!(sorted(&out), ["__svc__get_users", "__vm1__post_issue"]);
        let get_users = out
            .iter()
            .find(|e| e.exposed_name == "__svc__get_users")
            .expect("get_users exposed");
        assert_eq!(
            get_users.source,
            ToolSource::Server("s1".to_owned(), "get_users".to_owned())
        );
    }

    #[test]
    fn vmcp_without_rule_for_server_shows_nothing() {
        let upstreams = [upstream("s1", "svc", &["t1"])];
        let grants = [grant(Vmcp("v1".to_owned()), None, All)];
        let out = visible_tools(&grants, &[], &upstreams);
        assert!(out.is_empty());
    }

    #[test]
    fn vmcp_include_beats_exclude() {
        let upstreams = [upstream("s1", "svc", &["get_users", "admin_reset"])];
        let grants = [grant(Vmcp("v1".to_owned()), None, All)];
        let rules = [
            rule("v1", "vm1", "s1", Some("get_*"), Include),
            rule("v1", "vm1", "s1", Some("*"), Exclude),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(sorted(&out), ["__vm1__get_users"]);
    }

    #[test]
    fn key_include_and_exclude_narrow_vmcp_view() {
        let upstreams = [upstream("s1", "svc", &["a1", "a2", "a3"])];
        let rules = [rule("v1", "vm1", "s1", Some("*"), Include)];
        let include = [grant(Vmcp("v1".to_owned()), Some("a1"), Include)];
        assert_eq!(
            sorted(&visible_tools(&include, &rules, &upstreams)),
            ["__vm1__a1"]
        );
        let exclude = [grant(Vmcp("v1".to_owned()), Some("a2"), Exclude)];
        assert_eq!(
            sorted(&visible_tools(&exclude, &rules, &upstreams)),
            ["__vm1__a1", "__vm1__a3"]
        );
    }

    #[test]
    fn duplicate_exposed_name_vmcp_wins() {
        let upstreams = [upstream("s1", "svc", &["t1"])];
        let grants = [
            grant(Server("s1".to_owned()), None, All),
            grant(Vmcp("v1".to_owned()), None, All),
        ];
        let rules = [rule("v1", "svc", "s1", Some("*"), Include)];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].exposed_name, "__svc__t1");
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "t1".to_owned())
        );
    }

    #[test]
    fn escaped_names_roundtrip() {
        let r = ToolRef {
            server_slug: "svc".to_owned(),
            tool: "__x".to_owned(),
        };
        let exposed = r.exposed_name();
        assert_eq!(exposed, "__svc___u_x");
        let back = parse_exposed(&exposed).expect("exposed name parses back");
        assert_eq!(back, r);
        assert_eq!(back.exposed_name(), exposed);

        let plain = ToolRef {
            server_slug: "svc".to_owned(),
            tool: "get_users".to_owned(),
        };
        assert_eq!(plain.exposed_name(), "__svc__get_users");
        assert_eq!(parse_exposed("__svc__get_users"), Some(plain));
    }

    #[test]
    fn parse_exposed_rejects_malformed() {
        assert_eq!(parse_exposed("svc__t"), None);
        assert_eq!(parse_exposed("__svct"), None);
    }

    #[test]
    fn pattern_full_match_case_sensitive_star() {
        let p = Pattern::parse("get_*").expect("valid glob");
        assert!(p.matches("get_users"));
        assert!(p.matches("get__users"), "`*` also matches `__`");
        assert!(!p.matches("xget_users"), "full match required");
        assert!(!p.matches("GET_USERS"), "case sensitive");
        assert!(Pattern::parse("a[").is_err(), "invalid glob rejected");
    }
}
