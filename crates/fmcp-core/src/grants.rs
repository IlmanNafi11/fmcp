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

/// Escape a slug/tool name for an exposed name: every `_` becomes `_u_`, so
/// escaped parts never contain a bare `__` separator and distinct raw names
/// (`a__b` vs `a_u_b`) always produce distinct exposed names.
pub fn escape_name(name: &str) -> String {
    name.replace('_', "_u_")
}

/// Unescape one already-split part; a leftover bare `__` separator inside the
/// part makes the whole exposed name malformed (`None`).
fn unescape_name(name: &str) -> Option<String> {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while !rest.is_empty() {
        if let Some(stripped) = rest.strip_prefix("_u_") {
            out.push('_');
            rest = stripped;
        } else if rest.starts_with("__") {
            return None;
        } else {
            let ch = rest.chars().next()?;
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    Some(out)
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
///
/// Token-aware scan after the leading `__`: `_u_` is a literal underscore
/// inside a part, while a bare `__` (an underscore not starting `_u_`) is the
/// slug/tool separator. No separator, or a leftover separator inside the tool
/// part, is malformed.
pub fn parse_exposed(exposed: &str) -> Option<ToolRef> {
    let rest = exposed.strip_prefix("__")?;
    let mut slug = String::new();
    let mut remainder = rest;
    loop {
        if remainder.is_empty() {
            return None;
        }
        if let Some(stripped) = remainder.strip_prefix("_u_") {
            slug.push('_');
            remainder = stripped;
        } else if let Some(stripped) = remainder.strip_prefix("__") {
            remainder = stripped;
            break;
        } else {
            let ch = remainder.chars().next()?;
            slug.push(ch);
            remainder = &remainder[ch.len_utf8()..];
        }
    }
    Some(ToolRef {
        server_slug: slug,
        tool: unescape_name(remainder)?,
    })
}

/// Key grant target id (same shape as `fmcp_store`'s `GrantTarget`; the
/// matcher lives in the bottom crate, so it owns its copy).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    /// Originating upstream server this grant is scoped to (D2).
    /// `None` = target-wide legacy grant: applies to every server of the
    /// target. `Some(s)` applies only when evaluating server `s`'s tools,
    /// so an include can never leak a same-named tool from another server.
    pub server_id: Option<String>,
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

/// Compiled form of an optional tool pattern: `None` pattern matches all,
/// `Some(None)` is an invalid glob that never matches.
type CompiledPattern = Option<Option<Pattern>>;

fn compile_pattern(pattern: &Option<String>) -> CompiledPattern {
    pattern.as_ref().map(|p| Pattern::parse(p).ok())
}

fn pattern_matches(pattern: &CompiledPattern, name: &str) -> bool {
    match pattern {
        None => true,
        Some(Some(pat)) => pat.matches(name),
        Some(None) => false,
    }
}

/// Key-level visibility for one target's tool under a grant set,
/// evaluated for tools originating from `server_id` (D2), per
/// (target, server):
/// - Only grants applicable to `server_id` (unscoped, or scoped to this
///   server) may *match* the tool: a scoped include/exclude for server A
///   never applies to server B's same-named tool.
/// - An applicable include that does not match hides the tool
///   (fail-closed within the scope).
/// - With no applicable include, an `All` applicable grant keeps tools
///   visible (modulo excludes) even when another server has a scoped
///   include — evaluating server B must not inherit server A's
///   narrowing.
/// - But a scoped grant (include or `All`) for ANOTHER server with
///   no applicable include/`All` here still hides: the target is in
///   scoped mode, and defaulting to visible would leak that other
///   server's tools (first-wins dedupe would even attribute them to
///   this server). A scoped *exclude* elsewhere does not trigger
///   this — it narrows its own server only.
/// - `All` never narrows within its scope.
fn key_grant_visible(
    grants: &[(&ResolvedGrant, &CompiledPattern)],
    server_id: &str,
    tool: &str,
) -> bool {
    let applicable =
        |g: &ResolvedGrant| g.server_id.is_none() || g.server_id.as_deref() == Some(server_id);
    let mut has_include = false;
    let mut has_all = false;
    let mut has_scoped_grant_elsewhere = false;
    for (g, compiled) in grants {
        match g.mode {
            GrantMode::Include if applicable(g) => {
                has_include = true;
                if pattern_matches(compiled, tool) {
                    return true;
                }
            }
            GrantMode::Include | GrantMode::All if !applicable(g) => {
                // Scoped to a different server (unscoped would be
                // applicable): counted for the fail-closed rule below.
                has_scoped_grant_elsewhere = true;
            }
            GrantMode::All => {
                has_all = true;
            }
            _ => {}
        }
    }
    if has_include {
        return false;
    }
    if !has_all && has_scoped_grant_elsewhere {
        return false;
    }
    !grants.iter().any(|(g, compiled)| {
        g.mode == GrantMode::Exclude && applicable(g) && pattern_matches(compiled, tool)
    })
}

/// VMCP rule visibility for one server's tool: include beats exclude.
fn rules_visible(rules: &[(&ResolvedVmcpRule, &CompiledPattern)], tool: &str) -> bool {
    let mut has_include = false;
    for (r, compiled) in rules {
        if r.mode != GrantMode::Exclude {
            has_include = true;
            if r.mode == GrantMode::All || pattern_matches(compiled, tool) {
                return true;
            }
        }
    }
    if has_include {
        return false;
    }
    !rules
        .iter()
        .any(|(r, compiled)| r.mode == GrantMode::Exclude && pattern_matches(compiled, tool))
}

/// Pure, I/O-free visibility rule. VMCP-wins dedupe guarantees unique
/// `exposed_name`s; output is sorted by exposed name.
pub fn visible_tools(
    key_grants: &[ResolvedGrant],
    vmcp_rules: &[ResolvedVmcpRule],
    upstreams: &[UpstreamTools],
) -> Vec<ExposedTool> {
    // Group once by borrowed key: every lookup below compares `&str` and so
    // allocates nothing per check (C7).
    let mut grants_by_vmcp: HashMap<&str, Vec<(&ResolvedGrant, CompiledPattern)>> = HashMap::new();
    let mut grants_by_server: HashMap<&str, Vec<(&ResolvedGrant, CompiledPattern)>> =
        HashMap::new();
    for g in key_grants {
        match &g.target {
            GrantTarget::Vmcp(id) => grants_by_vmcp.entry(id).or_default(),
            GrantTarget::Server(id) => grants_by_server.entry(id).or_default(),
        }
        .push((g, compile_pattern(&g.tool_pattern)));
    }
    let mut rules_by_vmcp: HashMap<&str, Vec<(&ResolvedVmcpRule, CompiledPattern)>> =
        HashMap::new();
    for r in vmcp_rules {
        rules_by_vmcp
            .entry(r.vmcp_id.as_str())
            .or_default()
            .push((r, compile_pattern(&r.tool_pattern)));
    }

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
        let grants: Vec<(&ResolvedGrant, &CompiledPattern)> = grants_by_vmcp
            .get(vmcp_id)
            .map(|v| v.iter().map(|(g, p)| (*g, p)).collect())
            .unwrap_or_default();
        let vmcp_slug = vmcp_rules
            .iter()
            .find(|r| r.vmcp_id == vmcp_id)
            .map(|r| r.vmcp_slug.clone());
        let Some(vmcp_slug) = vmcp_slug else {
            continue;
        };
        let vmcp_rules_for_id = rules_by_vmcp.get(vmcp_id);
        for upstream in upstreams {
            let rules: Vec<(&ResolvedVmcpRule, &CompiledPattern)> = vmcp_rules_for_id
                .map(|v| {
                    v.iter()
                        .filter(|(r, _)| r.server_id == upstream.server_id)
                        .map(|(r, p)| (*r, p))
                        .collect()
                })
                .unwrap_or_default();
            if rules.is_empty() {
                continue;
            }
            for tool in &upstream.tools {
                if rules_visible(&rules, &tool.name)
                    && key_grant_visible(&grants, &upstream.server_id, &tool.name)
                {
                    let exposed_name =
                        format!("__{}__{}", escape_name(&vmcp_slug), escape_name(&tool.name));
                    // Built only when the name is still vacant: duplicates
                    // clone nothing (C7).
                    by_name
                        .entry(exposed_name)
                        .or_insert_with_key(|name| ExposedTool {
                            exposed_name: name.clone(),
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
        let grants: Vec<(&ResolvedGrant, &CompiledPattern)> = grants_by_server
            .get(upstream.server_id.as_str())
            .map(|v| v.iter().map(|(g, p)| (*g, p)).collect())
            .unwrap_or_default();
        if grants.is_empty() {
            continue;
        }
        for tool in &upstream.tools {
            if key_grant_visible(&grants, &upstream.server_id, &tool.name) {
                let exposed_name = format!(
                    "__{}__{}",
                    escape_name(&upstream.slug),
                    escape_name(&tool.name)
                );
                by_name
                    .entry(exposed_name)
                    .or_insert_with_key(|name| ExposedTool {
                        exposed_name: name.clone(),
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
            server_id: None,
            tool_pattern: pattern.map(str::to_owned),
            mode,
        }
    }

    fn grant_scoped(
        target: GrantTarget,
        server_id: &str,
        pattern: Option<&str>,
        mode: GrantMode,
    ) -> ResolvedGrant {
        ResolvedGrant {
            target,
            server_id: Some(server_id.to_owned()),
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
                &[
                    "__svc__admin_u_reset",
                    "__svc__get_u_users",
                    "__svc__list_u_all",
                ],
            ),
            (
                "include_whitelists",
                vec![grant(Server("s1".to_owned()), Some("get_*"), Include)],
                &["__svc__get_u_users"],
            ),
            (
                "exclude_blacklists",
                vec![grant(Server("s1".to_owned()), Some("admin_*"), Exclude)],
                &["__svc__get_u_users", "__svc__list_u_all"],
            ),
            (
                "include_beats_exclude",
                vec![
                    grant(Server("s1".to_owned()), Some("get_*"), Include),
                    grant(Server("s1".to_owned()), Some("get_users"), Exclude),
                ],
                &["__svc__get_u_users"],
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
        assert_eq!(sorted(&out), ["__vm1__get_u_users"]);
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
        assert_eq!(sorted(&out), ["__svc__get_u_users", "__vm1__post_u_issue"]);
        let get_users = out
            .iter()
            .find(|e| e.exposed_name == "__svc__get_u_users")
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
        assert_eq!(sorted(&out), ["__vm1__get_u_users"]);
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

    /// D2 regression: a server-scoped include must never expose the
    /// same-named tool from another server inside the same VMCP. The
    /// visible set is computed per (target, tool); the matching server's
    /// `ToolSource` is asserted so a collision cannot hide behind equal
    /// exposed names.
    #[test]
    fn scoped_include_does_not_leak_across_servers() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [grant_scoped(
            Vmcp("v1".to_owned()),
            "s1",
            Some("get_users"),
            Include,
        )];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "get_users".to_owned())
        );
    }

    /// D2 legacy compatibility: an unscoped (pre-D2) include still
    /// applies VMCP-wide. Both servers' same-named tools match the
    /// pattern, but they share one exposed name (`__vm1__get_u_users`),
    /// so the VMCP-wins dedupe keeps exactly one — first server wins,
    /// the pre-existing collision semantics outside D2's scope.
    #[test]
    fn unscoped_include_still_applies_vmcp_wide() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [grant(Vmcp("v1".to_owned()), Some("get_users"), Include)];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "get_users".to_owned())
        );
    }

    /// /ship I3 regression: a scoped EXCLUDE alone must not put the
    /// other server in scoped mode. The existing cross-server exclude
    /// test also carries an unscoped `All`, whose `has_all` masks the
    /// scoped-grant-elsewhere branch — pin that branch directly:
    /// counting excludes there would hide s2 behind s1's exclude.
    #[test]
    fn scoped_exclude_alone_does_not_hide_other_server() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users", "ping"]),
            upstream("s2", "svc2", &["get_users", "ping"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [grant_scoped(
            Vmcp("v1".to_owned()),
            "s1",
            Some("get_users"),
            Exclude,
        )];
        let out = visible_tools(&grants, &rules, &upstreams);
        // VMCP exposed names carry no server slug (both servers'
        // get_users share one), so assert on ToolSource instead.
        assert!(
            out.iter().any(|t| t.source
                == ToolSource::Vmcp("v1".to_owned(), "s2".to_owned(), "get_users".to_owned())),
            "s2 same-named tool must stay visible: {out:?}"
        );
        assert!(
            !out.iter().any(|t| t.source
                == ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "get_users".to_owned())),
            "s1 excluded tool must hide: {out:?}"
        );
    }

    /// /ship Minor: malformed globs in SCOPED grants stay fail-closed
    /// per (target, server) — an invalid scoped include hides its own
    /// server's tools and must not leak/visible the other server's
    /// same-named tool; an invalid scoped exclude hides nothing.
    #[test]
    fn invalid_glob_scoped_grants_stay_fail_closed() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        // Invalid scoped include on s1: s1 hidden; s2 must not leak in
        // under s1's (unmatched) grant either — scoped mode hides it.
        let grants = [grant_scoped(
            Vmcp("v1".to_owned()),
            "s1",
            Some("a["),
            Include,
        )];
        assert!(
            visible_tools(&grants, &rules, &upstreams).is_empty(),
            "invalid scoped include must expose nothing on any server"
        );
        // Invalid scoped exclude on s1 with unscoped All: hides nothing.
        let grants = [
            grant(Vmcp("v1".to_owned()), None, All),
            grant_scoped(Vmcp("v1".to_owned()), "s1", Some("["), Exclude),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        // VMCP exposed names dedupe on the shared `__vm1__` prefix, so
        // two servers' same-named tool collapses to ONE entry — the
        // invalid exclude hides neither source (s1 wins the slot).
        assert_eq!(
            out.len(),
            1,
            "invalid scoped exclude must hide nothing: {out:?}"
        );
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "get_users".to_owned())
        );
    }

    /// D2: a server-scoped exclude removes only that server's matching
    /// tool; the other server's same-named tool stays visible.
    #[test]
    fn scoped_exclude_does_not_cross_servers() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [
            grant(Vmcp("v1".to_owned()), None, All),
            grant_scoped(Vmcp("v1".to_owned()), "s1", Some("get_users"), Exclude),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s2".to_owned(), "get_users".to_owned())
        );
    }

    /// D2: include wins inside its own server scope — a scoped include
    /// plus an unscoped exclude leaves the included tool visible on the
    /// scoped server and hidden on the other server.
    #[test]
    fn scoped_include_beats_unscoped_exclude_in_its_server() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [
            grant_scoped(Vmcp("v1".to_owned()), "s1", Some("get_users"), Include),
            grant(Vmcp("v1".to_owned()), Some("get_users"), Exclude),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "get_users".to_owned())
        );
    }

    /// D2 /ship regression: `has_include` is per (target, server). An
    /// unscoped `All` grant plus an s1-scoped include must leave s2's
    /// tools fully visible — counting the s1 include toward s2's
    /// fail-closed check would hide every unmatched s2 tool.
    #[test]
    fn scoped_include_does_not_hide_other_server_under_unscoped_all() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users", "list_orders"]),
            upstream("s2", "svc2", &["get_users", "list_orders", "delete_order"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [
            grant(Vmcp("v1".to_owned()), None, All),
            grant_scoped(Vmcp("v1".to_owned()), "s1", Some("get_users"), Include),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        let names: Vec<String> = out
            .iter()
            .map(|t| t.exposed_name.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        assert_eq!(
            names,
            [
                "__vm1__delete_u_order",
                "__vm1__get_u_users",
                "__vm1__list_u_orders",
            ]
        );
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp("v1".to_owned(), "s2".to_owned(), "delete_order".to_owned())));
        // The scoped include still narrows its own server: s1's
        // unmatched tool stays hidden; s2's same-named tool is the
        // one that surfaces.
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp("v1".to_owned(), "s2".to_owned(), "list_orders".to_owned())));
        assert!(!out.iter().any(|t| t.source
            == ToolSource::Vmcp("v1".to_owned(), "s1".to_owned(), "list_orders".to_owned())));
    }

    /// D2 leak regression (found by the inbound fingerprint pin test):
    /// a scoped include for s2 ALONE must hide s1's same-named tool.
    /// Counting `has_include` only from applicable grants makes s1
    /// fall through to visible, and first-wins dedupe then attributes
    /// s1's tool to the s2-scoped grant. Upstream order matters: the
    /// wrong server iterates first, so a leak cannot hide behind
    /// dedupe the way it did in the s1-scoped test above.
    #[test]
    fn scoped_include_alone_does_not_leak_other_server_first() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [grant_scoped(
            Vmcp("v1".to_owned()),
            "s2",
            Some("get_users"),
            Include,
        )];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(out.len(), 1, "exactly one tool, from s2: {out:?}");
        assert_eq!(
            out[0].source,
            ToolSource::Vmcp("v1".to_owned(), "s2".to_owned(), "get_users".to_owned())
        );
    }

    /// D2: a server-scoped `All` grant exposes every tool of ITS server
    /// only — `All` targets the scope, it does not become target-wide.
    #[test]
    fn scoped_all_exposes_only_its_server() {
        let upstreams = [
            upstream("s1", "svc1", &["a_tool", "b_tool"]),
            upstream("s2", "svc2", &["c_tool"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [grant_scoped(Vmcp("v1".to_owned()), "s1", None, All)];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(
            sorted(&out),
            ["__vm1__a_u_tool", "__vm1__b_u_tool"],
            "only s1 tools under a scoped All: {out:?}"
        );
        assert!(
            out.iter()
                .all(|t| matches!(t.source, ToolSource::Vmcp(_, ref s, _) if s == "s1"))
        );
    }

    /// D2: server-target grants in the matcher — a scoped include on
    /// `Server(s1)` (the shape the handler always stores) exposes only
    /// s1's matching tool, never s2's same-named one.
    #[test]
    fn server_target_scoped_include_stays_on_its_server() {
        let upstreams = [
            upstream("s1", "svc1", &["get_users", "ping"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let grants = [grant_scoped(
            Server("s1".to_owned()),
            "s1",
            Some("get_*"),
            Include,
        )];
        let out = visible_tools(&grants, &[], &upstreams);
        assert_eq!(out.len(), 1, "only s1 get_users: {out:?}");
        assert_eq!(
            out[0].source,
            ToolSource::Server("s1".to_owned(), "get_users".to_owned())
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
        assert_eq!(exposed, "__svc___u__u_x");
        let back = parse_exposed(&exposed).expect("exposed name parses back");
        assert_eq!(back, r);
        assert_eq!(back.exposed_name(), exposed);

        let plain = ToolRef {
            server_slug: "svc".to_owned(),
            tool: "get_users".to_owned(),
        };
        assert_eq!(plain.exposed_name(), "__svc__get_u_users");
        assert_eq!(parse_exposed("__svc__get_u_users"), Some(plain));
    }

    #[test]
    fn escape_collision_a_double_b_vs_a_u_b() {
        // Under the old `__` -> `_u_` scheme both raw names collapsed to the
        // same exposed name; the new every-`_`-escapes scheme keeps them apart.
        let double = ToolRef {
            server_slug: "svc".to_owned(),
            tool: "a__b".to_owned(),
        };
        let u_form = ToolRef {
            server_slug: "svc".to_owned(),
            tool: "a_u_b".to_owned(),
        };
        assert_eq!(double.exposed_name(), "__svc__a_u__u_b");
        assert_eq!(u_form.exposed_name(), "__svc__a_u_u_u_b");
        assert_ne!(double.exposed_name(), u_form.exposed_name());
        assert_eq!(parse_exposed(&double.exposed_name()), Some(double));
        assert_eq!(parse_exposed(&u_form.exposed_name()), Some(u_form));
    }

    #[test]
    fn parse_exposed_rejects_malformed() {
        assert_eq!(parse_exposed("svc__t"), None);
        assert_eq!(parse_exposed("__svct"), None);
        assert_eq!(
            parse_exposed("__svc__a__b"),
            None,
            "leftover separator in tool"
        );
        assert_eq!(parse_exposed("__svc__get__users"), None);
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

    #[test]
    fn invalid_glob_never_matches_and_never_panics() {
        let upstreams = [upstream("s1", "svc", &["get_users", "admin_reset"])];
        // A malformed include pattern matches nothing (fail-closed), even
        // though `Pattern::parse` alone already rejected it at compile.
        let grants = [grant(Server("s1".to_owned()), Some("a["), Include)];
        assert_eq!(
            sorted(&visible_tools(&grants, &[], &upstreams)),
            Vec::<&str>::new(),
            "invalid include glob must expose nothing"
        );
        // A malformed exclude pattern hides nothing.
        let grants = [
            grant(Server("s1".to_owned()), None, All),
            grant(Server("s1".to_owned()), Some("["), Exclude),
        ];
        assert_eq!(
            sorted(&visible_tools(&grants, &[], &upstreams)),
            ["__svc__admin_u_reset", "__svc__get_u_users"]
        );
        // A malformed VMCP rule pattern matches nothing in the VMCP view.
        let grants = [grant(Vmcp("v1".to_owned()), None, All)];
        let rules = [rule("v1", "vm1", "s1", Some("a["), Include)];
        assert!(
            visible_tools(&grants, &rules, &upstreams).is_empty(),
            "invalid rule glob must expose nothing"
        );
    }

    /// Count pin for the `visible_tools` bench medium shape, shrunk to
    /// N=2 tools per upstream (same cyclic naming: `get_0`,
    /// `admin_reset_0`). Hand computation:
    /// - Direct: svc-0 `All` (2) + svc-1 `All` (2) + svc-2 scoped
    ///   `get_*` (1 of 2) = 5 distinct exposed names.
    /// - VMCP `bench-vmcp`: grants `All` minus `admin_*` exclude;
    ///   rules include-all on svc-0/svc-2 and `*`+exclude `admin_*`
    ///   on svc-1 → only `get_0` survives on each of svc-0/svc-1/svc-2,
    ///   deduped VMCP-wins to 1 exposed name.
    /// - Total = 5 + 1 = 6.
    #[test]
    fn bench_medium_shape_exposed_count() {
        let names = ["get_0", "admin_reset_0"];
        let upstreams: Vec<UpstreamTools> = (0..6)
            .map(|n| {
                let id = format!("svc-{n}");
                upstream(&id, &id, &names)
            })
            .collect();
        let grants = vec![
            grant(Server("svc-0".to_owned()), None, All),
            grant(Server("svc-1".to_owned()), None, All),
            grant_scoped(Server("svc-2".to_owned()), "svc-2", Some("get_*"), Include),
            grant(Vmcp("bench-vmcp".to_owned()), None, All),
            grant(Vmcp("bench-vmcp".to_owned()), Some("admin_*"), Exclude),
        ];
        let star = Some("*");
        let rules = vec![
            rule("bench-vmcp", "bench-vmcp", "svc-0", star, Include),
            rule("bench-vmcp", "bench-vmcp", "svc-1", star, Include),
            rule(
                "bench-vmcp",
                "bench-vmcp",
                "svc-1",
                Some("admin_*"),
                Exclude,
            ),
            rule("bench-vmcp", "bench-vmcp", "svc-2", star, Include),
        ];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(
            out.len(),
            6,
            "medium shape shrunk to N=2: 5 direct + 1 VMCP (deduped)"
        );
        assert_eq!(
            sorted(&out),
            [
                "__bench-vmcp__get_u_0",
                "__svc-0__admin_u_reset_u_0",
                "__svc-0__get_u_0",
                "__svc-1__admin_u_reset_u_0",
                "__svc-1__get_u_0",
                "__svc-2__get_u_0",
            ]
        );
    }
}
