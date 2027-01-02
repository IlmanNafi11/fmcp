//! `visible_tools` matcher benchmark (measured-only; CONSTRAINTS.md).
//!
//! Times the pure grant matcher at three production-shaped scales.
//! Glob compilation stays inside the timed region because production
//! compiles patterns per call (`visible_tools` owns compilation), and
//! inputs are prebuilt outside it so only the matcher is measured.
//!
//! Scales mirror the grant shapes pinned by `direct_grant_is_union`
//! and the `bench_medium_shape_exposed_count` unit test; the medium
//! builders are the normative shapes the inbound e2e bench (T4) seeds
//! via SQLite. Per-scale exposed-count assertions run before timing
//! so a broken fixture can never report a vacuously fast number.
//!
//! Criterion config: sample_size(100), measurement_time(3 s) — the
//! matcher is µs-scale, so 100 samples fit comfortably in 3 s.

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use fmcp_core::grants::{
    GrantMode, GrantTarget, ResolvedGrant, ResolvedVmcpRule, ToolDef, UpstreamTools, visible_tools,
};

fn tool(name: &str) -> ToolDef {
    ToolDef {
        name: name.to_owned(),
        title: None,
        description: None,
        input_schema: serde_json::json!({ "type": "object" }),
    }
}

/// Cyclic naming family shared with the inbound e2e bench seed:
/// `get_*` / `list_*` / `admin_reset_*` / `create_*` per index.
fn tools(n: usize) -> Vec<ToolDef> {
    (0..n)
        .map(|i| {
            let name = match i % 4 {
                0 => format!("get_{i}"),
                1 => format!("list_{i}"),
                2 => format!("admin_reset_{i}"),
                _ => format!("create_{i}"),
            };
            tool(&name)
        })
        .collect()
}

/// Large-scale naming: every 10th tool gets a longer underscore-heavy
/// name (`get_user_profile_{i}`), the rest follow the cyclic family.
fn large_tools(n: usize) -> Vec<ToolDef> {
    (0..n)
        .map(|i| {
            if i % 10 == 0 {
                tool(&format!("get_user_profile_{i}"))
            } else {
                match i % 4 {
                    0 => tool(&format!("get_{i}")),
                    1 => tool(&format!("list_{i}")),
                    2 => tool(&format!("admin_reset_{i}")),
                    _ => tool(&format!("create_{i}")),
                }
            }
        })
        .collect()
}

fn grant(
    target: GrantTarget,
    server_id: Option<&str>,
    pattern: Option<&str>,
    mode: GrantMode,
) -> ResolvedGrant {
    ResolvedGrant {
        target,
        server_id: server_id.map(str::to_owned),
        account_id: None,
        tool_pattern: pattern.map(str::to_owned),
        mode,
    }
}

fn rule(
    vmcp_id: &str,
    server_id: &str,
    pattern: Option<&str>,
    mode: GrantMode,
) -> ResolvedVmcpRule {
    ResolvedVmcpRule {
        vmcp_id: vmcp_id.to_owned(),
        vmcp_slug: vmcp_id.to_owned(),
        server_id: server_id.to_owned(),
        account_id: None,
        tool_pattern: pattern.map(str::to_owned),
        mode,
    }
}

type Shape = (
    Vec<ResolvedGrant>,
    Vec<ResolvedVmcpRule>,
    Vec<UpstreamTools>,
);

/// 1 upstream (`svc-small`), 5 tools, one direct `All` grant. The
/// `my_u_service` slug carries the `_u_` escaping bait.
fn small() -> Shape {
    let upstreams = vec![UpstreamTools {
        server_id: "svc-small".to_owned(),
        slug: "my_u_service".to_owned(),
        account_id: "svc-small".to_owned(),
        account_name: String::new(),
        account_handle: "my_u_service".to_owned(),
        account_is_primary: true,
        multi_account: false,
        tools: tools(5),
    }];
    let grants = vec![grant(
        GrantTarget::Server("svc-small".to_owned()),
        None,
        None,
        GrantMode::All,
    )];
    (grants, Vec::new(), upstreams)
}

/// 6 upstreams (`svc-0`..=`svc-5`) × 40 tools. Grants: direct `All`
/// on svc-0/svc-1, scoped `get_*` include on svc-2, VMCP `bench-vmcp`
/// `All` + `admin_*` exclude. Rules: include-all on svc-0/svc-2,
/// `*` + `admin_*` exclude on svc-1.
fn medium() -> Shape {
    let upstreams: Vec<UpstreamTools> = (0..6)
        .map(|n| {
            let id = format!("svc-{n}");
            UpstreamTools {
                server_id: id.clone(),
                slug: id.clone(),
                account_id: id.clone(),
                account_name: String::new(),
                account_handle: id,
                account_is_primary: true,
                multi_account: false,
                tools: tools(40),
            }
        })
        .collect();
    let grants = vec![
        grant(
            GrantTarget::Server("svc-0".to_owned()),
            None,
            None,
            GrantMode::All,
        ),
        grant(
            GrantTarget::Server("svc-1".to_owned()),
            None,
            None,
            GrantMode::All,
        ),
        grant(
            GrantTarget::Server("svc-2".to_owned()),
            Some("svc-2"),
            Some("get_*"),
            GrantMode::Include,
        ),
        grant(
            GrantTarget::Vmcp("bench-vmcp".to_owned()),
            None,
            None,
            GrantMode::All,
        ),
        grant(
            GrantTarget::Vmcp("bench-vmcp".to_owned()),
            None,
            Some("admin_*"),
            GrantMode::Exclude,
        ),
    ];
    let rules = vec![
        rule("bench-vmcp", "svc-0", Some("*"), GrantMode::Include),
        rule("bench-vmcp", "svc-1", Some("*"), GrantMode::Include),
        rule("bench-vmcp", "svc-1", Some("admin_*"), GrantMode::Exclude),
        rule("bench-vmcp", "svc-2", Some("*"), GrantMode::Include),
    ];
    (grants, rules, upstreams)
}

/// 12 upstreams (`big-0`..=`big-11`) × 100 tools, 3 VMCPs with
/// excludes on two of them; every upstream carries at least one
/// scoped grant (direct `All` or scoped `get_*` include).
fn large() -> Shape {
    let upstreams: Vec<UpstreamTools> = (0..12)
        .map(|n| {
            let id = format!("big-{n}");
            UpstreamTools {
                server_id: id.clone(),
                slug: id.clone(),
                account_id: id.clone(),
                account_name: String::new(),
                account_handle: id,
                account_is_primary: true,
                multi_account: false,
                tools: large_tools(100),
            }
        })
        .collect();
    let mut grants = Vec::new();
    for n in 0..12 {
        let id = format!("big-{n}");
        if n % 3 == 2 {
            // Scoped include: only get_* tools (30 of 100: 20 get_{i}
            // plus 10 get_user_profile_{i}, all matching get_*).
            grants.push(grant(
                GrantTarget::Server(id.clone()),
                Some(&id),
                Some("get_*"),
                GrantMode::Include,
            ));
        } else {
            grants.push(grant(GrantTarget::Server(id), None, None, GrantMode::All));
        }
    }
    // VMCP grants (target-wide + one scoped include on big-8).
    grants.push(grant(
        GrantTarget::Vmcp("bench-vmcp".to_owned()),
        None,
        None,
        GrantMode::All,
    ));
    grants.push(grant(
        GrantTarget::Vmcp("bench-vmcp".to_owned()),
        None,
        Some("admin_*"),
        GrantMode::Exclude,
    ));
    grants.push(grant(
        GrantTarget::Vmcp("bench-vmcp-2".to_owned()),
        None,
        None,
        GrantMode::All,
    ));
    grants.push(grant(
        GrantTarget::Vmcp("bench-vmcp-2".to_owned()),
        None,
        Some("list_*"),
        GrantMode::Exclude,
    ));
    grants.push(grant(
        GrantTarget::Vmcp("bench-vmcp-3".to_owned()),
        Some("big-8"),
        Some("get_*"),
        GrantMode::Include,
    ));
    // bench-vmcp views big-0 and big-1; bench-vmcp-2 views big-2 and
    // big-3 (get_* only); bench-vmcp-3 scoped include on big-8 only.
    // A2 names include the server segment, so views never collapse across
    // servers.
    let rules = vec![
        rule("bench-vmcp", "big-0", Some("*"), GrantMode::Include),
        rule("bench-vmcp", "big-1", Some("*"), GrantMode::Include),
        rule("bench-vmcp", "big-1", Some("admin_*"), GrantMode::Exclude),
        rule("bench-vmcp-2", "big-2", Some("*"), GrantMode::Include),
        rule("bench-vmcp-2", "big-3", Some("get_*"), GrantMode::Include),
        rule("bench-vmcp-3", "big-8", Some("*"), GrantMode::Include),
    ];
    (grants, rules, upstreams)
}

fn bench_shape(c: &mut Criterion, name: &str, shape: Shape, expected: usize) {
    let (grants, rules, upstreams) = shape;
    let exposed = visible_tools(&grants, &rules, &upstreams);
    assert_eq!(
        exposed.len(),
        expected,
        "{name} exposed count mismatch (fixture must never be vacuous)"
    );
    let mut group = c.benchmark_group("visible_tools");
    group.sample_size(100);
    group.measurement_time(Duration::from_secs(3));
    group.bench_function(name, |b| {
        b.iter_batched(
            || (),
            |()| black_box(visible_tools(&grants, &rules, &upstreams)),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn benches(c: &mut Criterion) {
    // small: 5 tools, one direct All grant → 5.
    bench_shape(c, "visible_tools/small", small(), 5);
    // medium: direct 40+40+10 = 90; VMCP 30 non-admin per server × 3
    // server segments = 90. Total 180.
    bench_shape(c, "visible_tools/medium", medium(), 180);
    // large (per upstream of 100: get_* 30 incl. 10 profiles, list_* 25,
    // admin_* 20, create_* 25): direct 8×100 (All) + 4×30 (scoped get_*)
    // = 920. VMCP views keep one name per server segment: bench-vmcp
    // big-0 80 + big-1 80, bench-vmcp-2 big-2 75 + big-3 30,
    // bench-vmcp-3 big-8 30 = 295. Total 920 + 295 = 1215.
    bench_shape(c, "visible_tools/large", large(), 1215);
}

criterion_group!(bench_group, benches);
criterion_main!(bench_group);
