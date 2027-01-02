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

/// Split a canonical exposed name into its unescaped parts.
///
/// Token-aware scan after the leading `__`: `_u_` is a literal underscore
/// inside a part, while a bare `__` (an underscore not starting `_u_`) is a
/// part separator. A leftover bare separator inside a part, an empty part or
/// a missing leading `__` makes the name malformed (`None`).
pub fn split_exposed_parts(exposed: &str) -> Option<Vec<String>> {
    let rest = exposed.strip_prefix("__")?;
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut remainder = rest;
    while !remainder.is_empty() {
        if let Some(stripped) = remainder.strip_prefix("_u_") {
            current.push('_');
            remainder = stripped;
        } else if let Some(stripped) = remainder.strip_prefix("__") {
            if current.is_empty() {
                return None;
            }
            parts.push(std::mem::take(&mut current));
            remainder = stripped;
        } else {
            let ch = remainder.chars().next()?;
            current.push(ch);
            remainder = &remainder[ch.len_utf8()..];
        }
    }
    if current.is_empty() {
        return None;
    }
    parts.push(current);
    Some(parts)
}

/// Parse a legacy two-part exposed name (`__<slug>__<tool>`) back into a
/// [`ToolRef`] (roundtrip); `None` when malformed or not two parts.
pub fn parse_exposed(exposed: &str) -> Option<ToolRef> {
    let parts = split_exposed_parts(exposed)?;
    if parts.len() != 2 {
        return None;
    }
    Some(ToolRef {
        server_slug: parts[0].clone(),
        tool: parts[1].clone(),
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
    /// Originating account this grant is scoped to (ADR-013/Q5). `None`
    /// applies to every account of the applicable server; `Some(a)` only
    /// evaluates account `a`, so an account grant never widens to siblings.
    pub account_id: Option<String>,
    pub tool_pattern: Option<String>,
    pub mode: GrantMode,
}

/// One VMCP rule over one upstream server. `All` rules act as include-all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedVmcpRule {
    pub vmcp_id: String,
    pub vmcp_slug: String,
    pub server_id: String,
    /// Account this rule targets (ADR-013/Q4). `None` applies to every
    /// account of the server (legacy unscoped rule); `Some(a)` only
    /// evaluates account `a`, so rules never leak across sibling accounts.
    pub account_id: Option<String>,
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

/// One account's cached tool snapshot under a server (ADR-013). The
/// naming contract is driven by `multi_account` (the server's total account
/// count, not the key's grant set).
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamTools {
    pub server_id: String,
    pub slug: String,
    pub account_id: String,
    pub account_handle: String,
    /// Display name of the account, carried so gateway telemetry can freeze
    /// the label without a per-call database read.
    pub account_name: String,
    pub account_is_primary: bool,
    pub multi_account: bool,
    pub tools: Vec<ToolDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolSource {
    /// Directly granted upstream account: (server_id, account_id, raw tool).
    Server(String, String, String),
    /// Via a virtual MCP: (vmcp_id, server_id, account_id, raw tool).
    Vmcp(String, String, String, String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExposedTool {
    pub exposed_name: String,
    pub source: ToolSource,
    pub account_id: String,
    pub account_handle: String,
    /// Display name of the owning account at view-build time; the gateway
    /// telemetry row freezes this instead of re-reading the account row.
    pub account_label: String,
    pub multi_account: bool,
    /// Hidden legacy names that resolve to this tool (never listed by
    /// `tools/list`): direct `__<server>__<tool>` for a multi-account
    /// primary, VMCP `__<vmcp>__<tool>` for the first attached server's
    /// primary account.
    pub legacy_aliases: Vec<String>,
    pub tool_def: ToolDef,
}

/// Target exposed-name length (OpenAI/Claude client budget). Longer names
/// are deterministically truncated with a short hash suffix.
pub const EXPOSED_NAME_TARGET_LEN: usize = 64;
/// Hard upper bound every exposed name must stay under.
pub const EXPOSED_NAME_HARD_LEN: usize = 128;

fn build_exposed_name(parts: &[&str]) -> String {
    let escaped: Vec<String> = parts.iter().map(|part| escape_name(part)).collect();
    let full = format!("__{}", escaped.join("__"));
    if full.len() <= EXPOSED_NAME_TARGET_LEN {
        return full;
    }
    let digest = crate::crypto::sha256_hex(&full);
    let suffix = format!("__h{}", &digest[..8]);
    let keep = EXPOSED_NAME_TARGET_LEN.saturating_sub(suffix.len());
    let mut cut = keep.min(full.len());
    while cut > 0 && !full.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut prefix = &full[..cut];
    while prefix.ends_with('_') && prefix.len() > 2 {
        prefix = &prefix[..prefix.len() - 1];
    }
    format!("{prefix}{suffix}")
}

/// Canonical direct name: `__<server>__<tool>` for a single-account server,
/// `__<server>__<account>__<tool>` when the server has multiple accounts.
pub fn direct_exposed_name(
    server_slug: &str,
    account_handle: &str,
    multi_account: bool,
    tool: &str,
) -> String {
    if multi_account {
        build_exposed_name(&[server_slug, account_handle, tool])
    } else {
        build_exposed_name(&[server_slug, tool])
    }
}

/// Canonical VMCP name: `__<vmcp>__<server>__<tool>` for a single-account
/// server, `__<vmcp>__<server>__<account>__<tool>` when it has multiple
/// accounts.
pub fn vmcp_exposed_name(
    vmcp_slug: &str,
    server_slug: &str,
    account_handle: &str,
    multi_account: bool,
    tool: &str,
) -> String {
    if multi_account {
        build_exposed_name(&[vmcp_slug, server_slug, account_handle, tool])
    } else {
        build_exposed_name(&[vmcp_slug, server_slug, tool])
    }
}

/// Resolution of a hidden legacy two-part alias to its account + raw tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAlias {
    pub server_id: String,
    pub account_id: String,
    pub tool: String,
}

/// Resolve a hidden legacy alias (`__<server>__<tool>` or
/// `__<vmcp>__<tool>`) to the primary account of that server / the first
/// attached server of that VMCP. Canonical multi-segment names and malformed
/// names return `None`. Callers must still verify the resolved account/tool
/// is visible for the key; aliases are never listed by `visible_tools`.
pub fn resolve_legacy_alias(
    exposed: &str,
    upstreams: &[UpstreamTools],
    vmcp_rules: &[ResolvedVmcpRule],
) -> Option<LegacyAlias> {
    let parts = split_exposed_parts(exposed)?;
    if parts.len() != 2 {
        return None;
    }
    let slug = &parts[0];
    let tool = &parts[1];
    let primary_upstream = |server_id: &str| {
        upstreams
            .iter()
            .filter(|u| u.server_id == server_id)
            .find(|u| u.account_is_primary)
            .or_else(|| upstreams.iter().find(|u| u.server_id == server_id))
    };
    for upstream in upstreams.iter().filter(|u| u.slug == *slug) {
        let chosen = if upstream.account_is_primary {
            Some(upstream)
        } else {
            primary_upstream(&upstream.server_id)
        };
        if let Some(chosen) = chosen
            && chosen.tools.iter().any(|t| t.name == *tool)
        {
            return Some(LegacyAlias {
                server_id: chosen.server_id.clone(),
                account_id: chosen.account_id.clone(),
                tool: tool.clone(),
            });
        }
    }
    for rule in vmcp_rules.iter().filter(|r| r.vmcp_slug == *slug) {
        let Some(chosen) = primary_upstream(&rule.server_id) else {
            continue;
        };
        if chosen.tools.iter().any(|t| t.name == *tool) {
            return Some(LegacyAlias {
                server_id: chosen.server_id.clone(),
                account_id: chosen.account_id.clone(),
                tool: tool.clone(),
            });
        }
    }
    None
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
/// evaluated for tools originating from `server_id`/`account_id` (D2,
/// ADR-013/Q5), per (target, server, account):
/// - Account-scoped grants only evaluate their own account. An account with
///   no grant applicable to it (no unscoped grant and no grant naming it)
///   is hidden, so an exclude-only grant for account A never exposes B.
/// - Within the account-applicable grants, only grants applicable to
///   `server_id` (unscoped, or scoped to this server) may *match* the tool:
///   a scoped include/exclude for server A never applies to server B's
///   same-named tool.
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
    account_id: &str,
    tool: &str,
) -> bool {
    let account_applicable =
        |g: &ResolvedGrant| g.account_id.is_none() || g.account_id.as_deref() == Some(account_id);
    let account_grants: Vec<(&ResolvedGrant, &CompiledPattern)> = grants
        .iter()
        .filter(|(g, _)| account_applicable(g))
        .map(|(g, p)| (*g, *p))
        .collect();
    if account_grants.is_empty() {
        return false;
    }
    let applicable =
        |g: &ResolvedGrant| g.server_id.is_none() || g.server_id.as_deref() == Some(server_id);
    let mut has_include = false;
    let mut has_all = false;
    let mut has_scoped_grant_elsewhere = false;
    for (g, compiled) in &account_grants {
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
    !account_grants.iter().any(|(g, compiled)| {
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
    let mut first_server_by_vmcp: HashMap<&str, &str> = HashMap::new();
    for r in vmcp_rules {
        rules_by_vmcp
            .entry(r.vmcp_id.as_str())
            .or_default()
            .push((r, compile_pattern(&r.tool_pattern)));
        first_server_by_vmcp
            .entry(r.vmcp_id.as_str())
            .or_insert(r.server_id.as_str());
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
                        .filter(|(r, _)| {
                            r.server_id == upstream.server_id
                                && (r.account_id.is_none()
                                    || r.account_id.as_deref()
                                        == Some(upstream.account_id.as_str()))
                        })
                        .map(|(r, p)| (*r, p))
                        .collect()
                })
                .unwrap_or_default();
            if rules.is_empty() {
                continue;
            }
            let first_server = first_server_by_vmcp.get(vmcp_id).copied();
            for tool in &upstream.tools {
                if rules_visible(&rules, &tool.name)
                    && key_grant_visible(
                        &grants,
                        &upstream.server_id,
                        &upstream.account_id,
                        &tool.name,
                    )
                {
                    let exposed_name = vmcp_exposed_name(
                        &vmcp_slug,
                        &upstream.slug,
                        &upstream.account_handle,
                        upstream.multi_account,
                        &tool.name,
                    );
                    let mut legacy_aliases = Vec::new();
                    if upstream.account_is_primary
                        && first_server == Some(upstream.server_id.as_str())
                    {
                        let alias = build_exposed_name(&[&vmcp_slug, &tool.name]);
                        if alias != exposed_name {
                            legacy_aliases.push(alias);
                        }
                    }
                    // Built only when the name is still vacant: duplicates
                    // clone nothing (C7).
                    by_name
                        .entry(exposed_name)
                        .or_insert_with_key(|name| ExposedTool {
                            exposed_name: name.clone(),
                            source: ToolSource::Vmcp(
                                vmcp_id.to_owned(),
                                upstream.server_id.clone(),
                                upstream.account_id.clone(),
                                tool.name.clone(),
                            ),
                            account_id: upstream.account_id.clone(),
                            account_handle: upstream.account_handle.clone(),
                            account_label: upstream.account_name.clone(),
                            multi_account: upstream.multi_account,
                            legacy_aliases,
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
            if key_grant_visible(
                &grants,
                &upstream.server_id,
                &upstream.account_id,
                &tool.name,
            ) {
                let exposed_name = direct_exposed_name(
                    &upstream.slug,
                    &upstream.account_handle,
                    upstream.multi_account,
                    &tool.name,
                );
                let mut legacy_aliases = Vec::new();
                if upstream.multi_account && upstream.account_is_primary {
                    let alias = build_exposed_name(&[&upstream.slug, &tool.name]);
                    if alias != exposed_name {
                        legacy_aliases.push(alias);
                    }
                }
                by_name
                    .entry(exposed_name)
                    .or_insert_with_key(|name| ExposedTool {
                        exposed_name: name.clone(),
                        source: ToolSource::Server(
                            upstream.server_id.clone(),
                            upstream.account_id.clone(),
                            tool.name.clone(),
                        ),
                        account_id: upstream.account_id.clone(),
                        account_handle: upstream.account_handle.clone(),
                        account_label: upstream.account_name.clone(),
                        multi_account: upstream.multi_account,
                        legacy_aliases,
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
            account_id: server_id.to_owned(),
            account_handle: slug.to_owned(),
            account_name: slug.to_owned(),
            account_is_primary: true,
            multi_account: false,
            tools: names.iter().map(|n| tool(n)).collect(),
        }
    }

    fn upstream_account(
        server_id: &str,
        slug: &str,
        account_id: &str,
        handle: &str,
        is_primary: bool,
        multi_account: bool,
        names: &[&str],
    ) -> UpstreamTools {
        UpstreamTools {
            server_id: server_id.to_owned(),
            slug: slug.to_owned(),
            account_id: account_id.to_owned(),
            account_handle: handle.to_owned(),
            account_name: handle.to_owned(),
            account_is_primary: is_primary,
            multi_account,
            tools: names.iter().map(|n| tool(n)).collect(),
        }
    }

    fn grant(target: GrantTarget, pattern: Option<&str>, mode: GrantMode) -> ResolvedGrant {
        ResolvedGrant {
            target,
            server_id: None,
            account_id: None,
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
            account_id: None,
            tool_pattern: pattern.map(str::to_owned),
            mode,
        }
    }

    fn grant_account_scoped(
        target: GrantTarget,
        server_id: Option<&str>,
        account_id: &str,
        pattern: Option<&str>,
        mode: GrantMode,
    ) -> ResolvedGrant {
        ResolvedGrant {
            target,
            server_id: server_id.map(str::to_owned),
            account_id: Some(account_id.to_owned()),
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
            account_id: None,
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
    fn account_scoped_grants_only_expose_their_account() {
        let upstreams = [
            upstream_account("s1", "svc", "a1", "main", true, true, &["echo"]),
            upstream_account("s1", "svc", "a2", "work", false, true, &["echo"]),
        ];
        let only_primary = [grant_account_scoped(
            Server("s1".to_owned()),
            None,
            "a1",
            None,
            All,
        )];
        let out = visible_tools(&only_primary, &[], &upstreams);
        assert_eq!(sorted(&out), ["__svc__main__echo"]);
        assert_eq!(out[0].account_id, "a1");
        assert_eq!(out[0].legacy_aliases, vec!["__svc__echo".to_owned()]);

        let only_secondary = [grant_account_scoped(
            Server("s1".to_owned()),
            None,
            "a2",
            Some("echo"),
            Include,
        )];
        let out = visible_tools(&only_secondary, &[], &upstreams);
        assert_eq!(sorted(&out), ["__svc__work__echo"]);
        assert!(out[0].legacy_aliases.is_empty());

        let both = [grant(Server("s1".to_owned()), None, All)];
        let out = visible_tools(&both, &[], &upstreams);
        assert_eq!(sorted(&out), ["__svc__main__echo", "__svc__work__echo"]);
        let primary = out
            .iter()
            .find(|e| e.exposed_name == "__svc__main__echo")
            .expect("primary exposed");
        assert_eq!(primary.legacy_aliases, vec!["__svc__echo".to_owned()]);
        let secondary = out
            .iter()
            .find(|e| e.exposed_name == "__svc__work__echo")
            .expect("secondary exposed");
        assert!(secondary.legacy_aliases.is_empty());
    }

    #[test]
    fn account_scoped_exclude_grants_do_not_widen_to_siblings() {
        let upstreams = [
            upstream_account("s1", "svc", "a1", "main", true, true, &["list", "secret"]),
            upstream_account("s1", "svc", "a2", "work", false, true, &["list", "secret"]),
        ];
        let direct = [grant_account_scoped(
            Server("s1".to_owned()),
            Some("s1"),
            "a1",
            Some("secret"),
            Exclude,
        )];
        let out = visible_tools(&direct, &[], &upstreams);
        assert_eq!(sorted(&out), ["__svc__main__list"]);

        let rules = [
            ResolvedVmcpRule {
                vmcp_id: "v1".to_owned(),
                vmcp_slug: "vm1".to_owned(),
                server_id: "s1".to_owned(),
                account_id: Some("a1".to_owned()),
                tool_pattern: Some("*".to_owned()),
                mode: Include,
            },
            ResolvedVmcpRule {
                vmcp_id: "v1".to_owned(),
                vmcp_slug: "vm1".to_owned(),
                server_id: "s1".to_owned(),
                account_id: Some("a2".to_owned()),
                tool_pattern: Some("*".to_owned()),
                mode: Include,
            },
        ];
        let vmcp = [grant_account_scoped(
            Vmcp("v1".to_owned()),
            Some("s1"),
            "a1",
            Some("secret"),
            Exclude,
        )];
        let out = visible_tools(&vmcp, &rules, &upstreams);
        assert_eq!(sorted(&out), ["__vm1__svc__main__list"]);

        let both = [
            grant_account_scoped(
                Server("s1".to_owned()),
                Some("s1"),
                "a1",
                Some("secret"),
                Exclude,
            ),
            grant_account_scoped(Server("s1".to_owned()), Some("s1"), "a2", None, All),
        ];
        let out = visible_tools(&both, &[], &upstreams);
        assert_eq!(
            sorted(&out),
            [
                "__svc__main__list",
                "__svc__work__list",
                "__svc__work__secret"
            ]
        );
    }

    #[test]
    fn vmcp_legacy_alias_targets_first_attached_server_primary_only() {
        let upstreams = [
            upstream_account("s1", "svc_a", "a1", "main", true, false, &["echo"]),
            upstream_account("s2", "svc_b", "b1", "main", true, false, &["echo"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", None, All),
            rule("v1", "vm1", "s2", None, All),
        ];
        let grants = [grant(Vmcp("v1".to_owned()), None, All)];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(
            sorted(&out),
            ["__vm1__svc_u_a__echo", "__vm1__svc_u_b__echo"]
        );
        let first = out
            .iter()
            .find(|e| e.exposed_name == "__vm1__svc_u_a__echo")
            .expect("first server exposed");
        assert_eq!(first.legacy_aliases, vec!["__vm1__echo".to_owned()]);
        let second = out
            .iter()
            .find(|e| e.exposed_name == "__vm1__svc_u_b__echo")
            .expect("second server exposed");
        assert!(second.legacy_aliases.is_empty());
    }

    #[test]
    fn vmcp_rules_are_account_scoped() {
        let upstreams = [
            upstream_account("s1", "svc", "a1", "main", true, true, &["echo", "other"]),
            upstream_account("s1", "svc", "a2", "work", false, true, &["echo", "other"]),
        ];
        let rules = [
            ResolvedVmcpRule {
                vmcp_id: "v1".to_owned(),
                vmcp_slug: "vm1".to_owned(),
                server_id: "s1".to_owned(),
                account_id: Some("a1".to_owned()),
                tool_pattern: Some("echo".to_owned()),
                mode: Include,
            },
            ResolvedVmcpRule {
                vmcp_id: "v1".to_owned(),
                vmcp_slug: "vm1".to_owned(),
                server_id: "s1".to_owned(),
                account_id: Some("a2".to_owned()),
                tool_pattern: Some("other".to_owned()),
                mode: Include,
            },
        ];
        let grants = [grant(Vmcp("v1".to_owned()), None, All)];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(
            sorted(&out),
            ["__vm1__svc__main__echo", "__vm1__svc__work__other"]
        );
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
        assert_eq!(sorted(&out), ["__vm1__svc__get_u_users"]);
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
        assert_eq!(
            sorted(&out),
            ["__svc__get_u_users", "__vm1__svc__post_u_issue"]
        );
        let get_users = out
            .iter()
            .find(|e| e.exposed_name == "__svc__get_u_users")
            .expect("get_users exposed");
        assert_eq!(
            get_users.source,
            ToolSource::Server("s1".to_owned(), "s1".to_owned(), "get_users".to_owned())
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
        assert_eq!(sorted(&out), ["__vm1__svc__get_u_users"]);
    }

    #[test]
    fn key_include_and_exclude_narrow_vmcp_view() {
        let upstreams = [upstream("s1", "svc", &["a1", "a2", "a3"])];
        let rules = [rule("v1", "vm1", "s1", Some("*"), Include)];
        let include = [grant(Vmcp("v1".to_owned()), Some("a1"), Include)];
        assert_eq!(
            sorted(&visible_tools(&include, &rules, &upstreams)),
            ["__vm1__svc__a1"]
        );
        let exclude = [grant(Vmcp("v1".to_owned()), Some("a2"), Exclude)];
        assert_eq!(
            sorted(&visible_tools(&exclude, &rules, &upstreams)),
            ["__vm1__svc__a1", "__vm1__svc__a3"]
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
            ToolSource::Vmcp(
                "v1".to_owned(),
                "s1".to_owned(),
                "s1".to_owned(),
                "get_users".to_owned()
            )
        );
    }

    /// D2 legacy compatibility: an unscoped (pre-D2) include still
    /// applies VMCP-wide. Both servers' same-named tools match the
    /// pattern; A2 naming keeps them distinct by server segment.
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
        assert_eq!(
            sorted(&out),
            ["__vm1__svc1__get_u_users", "__vm1__svc2__get_u_users"]
        );
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp(
                "v1".to_owned(),
                "s1".to_owned(),
                "s1".to_owned(),
                "get_users".to_owned()
            )));
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp(
                "v1".to_owned(),
                "s2".to_owned(),
                "s2".to_owned(),
                "get_users".to_owned()
            )));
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
        // A2 VMCP names include the server slug; assert on ToolSource
        // as well to pin the originating account.
        assert!(
            out.iter().any(|t| t.source
                == ToolSource::Vmcp(
                    "v1".to_owned(),
                    "s2".to_owned(),
                    "s2".to_owned(),
                    "get_users".to_owned()
                )),
            "s2 same-named tool must stay visible: {out:?}"
        );
        assert!(
            !out.iter().any(|t| t.source
                == ToolSource::Vmcp(
                    "v1".to_owned(),
                    "s1".to_owned(),
                    "s1".to_owned(),
                    "get_users".to_owned()
                )),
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
        assert_eq!(
            sorted(&out),
            ["__vm1__svc1__get_u_users", "__vm1__svc2__get_u_users"],
            "invalid scoped exclude must hide nothing: {out:?}"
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
            ToolSource::Vmcp(
                "v1".to_owned(),
                "s2".to_owned(),
                "s2".to_owned(),
                "get_users".to_owned()
            )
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
            ToolSource::Vmcp(
                "v1".to_owned(),
                "s1".to_owned(),
                "s1".to_owned(),
                "get_users".to_owned()
            )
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
                "__vm1__svc1__get_u_users",
                "__vm1__svc2__delete_u_order",
                "__vm1__svc2__get_u_users",
                "__vm1__svc2__list_u_orders",
            ]
        );
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp(
                "v1".to_owned(),
                "s2".to_owned(),
                "s2".to_owned(),
                "delete_order".to_owned()
            )));
        // The scoped include still narrows its own server: s1's
        // unmatched tool stays hidden; s2's same-named tool is the
        // one that surfaces.
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp(
                "v1".to_owned(),
                "s2".to_owned(),
                "s2".to_owned(),
                "list_orders".to_owned()
            )));
        assert!(!out.iter().any(|t| t.source
            == ToolSource::Vmcp(
                "v1".to_owned(),
                "s1".to_owned(),
                "s1".to_owned(),
                "list_orders".to_owned()
            )));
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
            ToolSource::Vmcp(
                "v1".to_owned(),
                "s2".to_owned(),
                "s2".to_owned(),
                "get_users".to_owned()
            )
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
            ["__vm1__svc1__a_u_tool", "__vm1__svc1__b_u_tool"],
            "only s1 tools under a scoped All: {out:?}"
        );
        assert!(
            out.iter()
                .all(|t| matches!(t.source, ToolSource::Vmcp(_, ref s, _, _) if s == "s1"))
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
            ToolSource::Server("s1".to_owned(), "s1".to_owned(), "get_users".to_owned())
        );
    }

    #[test]
    fn duplicate_exposed_name_vmcp_wins() {
        let upstreams = [upstream("s1", "svc", &["t1"])];
        let grants = [
            grant(Server("s1".to_owned()), None, All),
            grant(Vmcp("v1".to_owned()), None, All),
        ];
        let rules = [rule("v1", "vm1", "s1", Some("*"), Include)];
        let out = visible_tools(&grants, &rules, &upstreams);
        assert_eq!(
            out.len(),
            2,
            "A2 names keep direct and VMCP distinct: {out:?}"
        );
        let names = sorted(&out);
        assert_eq!(names, ["__svc__t1", "__vm1__svc__t1"]);
        assert!(
            out.iter().any(|t| t.source
                == ToolSource::Server("s1".to_owned(), "s1".to_owned(), "t1".to_owned()))
        );
        assert!(out.iter().any(|t| t.source
            == ToolSource::Vmcp(
                "v1".to_owned(),
                "s1".to_owned(),
                "s1".to_owned(),
                "t1".to_owned()
            )));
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
            8,
            "medium shape shrunk to N=2: 5 direct + 3 VMCP (one per server segment)"
        );
        assert_eq!(
            sorted(&out),
            [
                "__bench-vmcp__svc-0__get_u_0",
                "__bench-vmcp__svc-1__get_u_0",
                "__bench-vmcp__svc-2__get_u_0",
                "__svc-0__admin_u_reset_u_0",
                "__svc-0__get_u_0",
                "__svc-1__admin_u_reset_u_0",
                "__svc-1__get_u_0",
                "__svc-2__get_u_0",
            ]
        );
    }
    #[test]
    fn a2_direct_single_and_multi_account_names() {
        let single = [upstream("s1", "svc", &["get_users"])];
        let grants = [grant(Server("s1".to_owned()), None, All)];
        let out = visible_tools(&grants, &[], &single);
        assert_eq!(sorted(&out), ["__svc__get_u_users"]);
        assert_eq!(out[0].account_id, "s1");
        assert!(!out[0].multi_account);
        assert_eq!(
            out[0].source,
            ToolSource::Server("s1".into(), "s1".into(), "get_users".into())
        );

        let multi = [
            upstream_account("s1", "svc", "a1", "aaaa1111", true, true, &["get_users"]),
            upstream_account("s1", "svc", "a2", "bbbb2222", false, true, &["get_users"]),
        ];
        let out = visible_tools(&grants, &[], &multi);
        assert_eq!(
            sorted(&out),
            [
                "__svc__aaaa1111__get_u_users",
                "__svc__bbbb2222__get_u_users"
            ],
            "multi-account direct names carry the immutable account handle"
        );
        let a1 = out
            .iter()
            .find(|t| t.account_id == "a1")
            .expect("primary account exposed");
        assert_eq!(a1.account_handle, "aaaa1111");
        assert!(a1.multi_account);
        assert_eq!(
            a1.source,
            ToolSource::Server("s1".into(), "a1".into(), "get_users".into())
        );
        assert!(
            !out.iter().any(|t| t.exposed_name == "__svc__get_u_users"),
            "the hidden legacy alias is never listed"
        );
    }

    #[test]
    fn a2_vmcp_names_distinguish_servers_and_accounts() {
        let servers = [
            upstream("s1", "svc1", &["get_users"]),
            upstream("s2", "svc2", &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s1", Some("*"), Include),
            rule("v1", "vm1", "s2", Some("*"), Include),
        ];
        let grants = [grant(Vmcp("v1".into()), None, All)];
        let out = visible_tools(&grants, &rules, &servers);
        assert_eq!(
            sorted(&out),
            ["__vm1__svc1__get_u_users", "__vm1__svc2__get_u_users"]
        );
        assert_eq!(
            out.iter()
                .find(|t| t.exposed_name == "__vm1__svc1__get_u_users")
                .unwrap()
                .source,
            ToolSource::Vmcp("v1".into(), "s1".into(), "s1".into(), "get_users".into())
        );
        assert_eq!(
            out.iter()
                .find(|t| t.exposed_name == "__vm1__svc2__get_u_users")
                .unwrap()
                .source,
            ToolSource::Vmcp("v1".into(), "s2".into(), "s2".into(), "get_users".into())
        );

        let accounts = [
            upstream_account("s1", "svc", "a1", "aaaa1111", true, true, &["get_users"]),
            upstream_account("s1", "svc", "a2", "bbbb2222", false, true, &["get_users"]),
        ];
        let rules = [rule("v1", "vm1", "s1", Some("*"), Include)];
        let out = visible_tools(&grants, &rules, &accounts);
        assert_eq!(
            sorted(&out),
            [
                "__vm1__svc__aaaa1111__get_u_users",
                "__vm1__svc__bbbb2222__get_u_users"
            ]
        );
        assert!(out.iter().all(|t| t.multi_account));
        assert_eq!(
            out.iter()
                .find(|t| t.exposed_name == "__vm1__svc__bbbb2222__get_u_users")
                .unwrap()
                .source,
            ToolSource::Vmcp("v1".into(), "s1".into(), "a2".into(), "get_users".into())
        );
    }

    #[test]
    fn a2_long_names_are_truncated_deterministically_within_budget() {
        let long_server = "very-long-server-slug-that-keeps-going-and-going";
        let long_tool =
            "a_very_long_tool_name_that_definitely_exceeds_the_sixty_four_character_budget";
        let first = direct_exposed_name(long_server, "acct1234", true, long_tool);
        let second = direct_exposed_name(long_server, "acct1234", true, long_tool);
        assert_eq!(first, second, "truncation is deterministic");
        assert!(
            first.len() <= EXPOSED_NAME_TARGET_LEN,
            "len {}",
            first.len()
        );
        assert!(first.len() <= EXPOSED_NAME_HARD_LEN);
        assert!(first.starts_with("__very-long-server-slug"));
        assert!(first.contains("__h"), "hash suffix present: {first}");

        let other = direct_exposed_name(long_server, "acct1234", true, &format!("{long_tool}_x"));
        assert_ne!(
            first, other,
            "distinct full names keep distinct truncated names"
        );

        let vmcp = vmcp_exposed_name(
            "a_very_long_virtual_mcp_slug_that_also_exceeds_budget",
            long_server,
            "acct1234",
            true,
            long_tool,
        );
        assert!(vmcp.len() <= EXPOSED_NAME_TARGET_LEN, "len {}", vmcp.len());
        assert_eq!(
            vmcp,
            vmcp_exposed_name(
                "a_very_long_virtual_mcp_slug_that_also_exceeds_budget",
                long_server,
                "acct1234",
                true,
                long_tool,
            )
        );

        let short = direct_exposed_name("svc", "acct1234", false, "get_users");
        assert_eq!(
            short, "__svc__get_u_users",
            "short names stay byte-identical"
        );
    }

    #[test]
    fn legacy_aliases_resolve_primary_account_and_first_attached_server() {
        let accounts = [
            upstream_account("s1", "svc", "a1", "aaaa1111", true, true, &["get_users"]),
            upstream_account(
                "s1",
                "svc",
                "a2",
                "bbbb2222",
                false,
                true,
                &["get_users", "other"],
            ),
        ];
        let alias = resolve_legacy_alias("__svc__get_u_users", &accounts, &[])
            .expect("legacy direct alias resolves");
        assert_eq!(alias.server_id, "s1");
        assert_eq!(
            alias.account_id, "a1",
            "legacy alias targets the primary account"
        );
        assert_eq!(alias.tool, "get_users");
        assert_eq!(
            resolve_legacy_alias("__svc__bbbb2222__get_u_users", &accounts, &[]),
            None,
            "canonical multi-account names are not legacy aliases"
        );
        assert_eq!(resolve_legacy_alias("__svc__missing", &accounts, &[]), None);

        let servers = [
            upstream_account("s1", "svc1", "a1", "aaaa1111", true, true, &["get_users"]),
            upstream_account("s2", "svc2", "b1", "cccc3333", true, false, &["get_users"]),
        ];
        let rules = [
            rule("v1", "vm1", "s2", Some("*"), Include),
            rule("v1", "vm1", "s1", Some("*"), Include),
        ];
        let vmcp_alias = resolve_legacy_alias("__vm1__get_u_users", &servers, &rules)
            .expect("legacy vmcp alias resolves");
        assert_eq!(vmcp_alias.server_id, "s2", "first attached server wins");
        assert_eq!(vmcp_alias.account_id, "b1");
        assert_eq!(vmcp_alias.tool, "get_users");
        assert_eq!(
            resolve_legacy_alias("__vm1__svc1__get_u_users", &servers, &rules),
            None,
            "canonical VMCP names are not aliases"
        );
        assert_eq!(
            resolve_legacy_alias("__vm1__missing", &servers, &rules),
            None
        );
    }
}
