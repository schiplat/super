//! Shared validation for create/update program API bodies.
//! Called by the Manager before persist so CLI, HTTP, and the dashboard share one rule set.
//!
//! Error strings always name the JSON field (and, when known, the service index / program name)
//! so operators can find the bad value without grepping the payload.

use crate::security::resolve_confined_log_path;
use crate::{
    ArtifactConfig, CreateProgramRequest, HealthCheck, ResourceLimits, StackApplyRequest,
    UpdateProgramRequest,
};
use anyhow::{Context, bail};
use std::collections::HashMap;
use std::path::Path;

/// Display mask emitted by `security::mask_env_map` (API/CLI/export output).
const ENV_MASK_SENTINEL: &str = "********";

/// Reject env values that look like masked export output. Re-applying an
/// export taken without admin rights would otherwise silently replace real
/// secrets with the literal mask string. Non-secret keys may legitimately
/// hold `********` and are not rejected.
fn validate_env_values(env: &HashMap<String, String>) -> anyhow::Result<()> {
    for (k, v) in env {
        if v == ENV_MASK_SENTINEL && crate::security::mask_secret_value(k, "x") == ENV_MASK_SENTINEL
        {
            bail!(
                "env: '{k}' carries the masked placeholder '{ENV_MASK_SENTINEL}' — this looks \
                 like export output taken without admin rights; supply the real value instead \
                 of re-applying masked output"
            );
        }
    }
    Ok(())
}

/// Prefix a field-level error with `services[i] (name=…)` or `program '…'`.
pub fn with_program_location(
    err: anyhow::Error,
    name: Option<&str>,
    service_index: Option<usize>,
) -> anyhow::Error {
    match program_location(name, service_index) {
        Some(loc) => anyhow::anyhow!("{loc}: {err}"),
        None => err,
    }
}

/// `file:line:col: {serde error}` for include JSON / request-body parse failures.
pub fn format_serde_json_error(source: &str, err: &serde_json::Error) -> String {
    format!("{source}:{}:{}: {err}", err.line(), err.column())
}

/// Parse a declarative stack file into `StackApplyRequest`.
///
/// Dispatch on extension: `.json` → JSON (legacy); anything else — including no
/// extension — → TOML (default). Both formats feed the same validation pipeline.
pub fn parse_stack_from_str(content: &str, path: &Path) -> anyhow::Result<StackApplyRequest> {
    let source = path.display().to_string();
    if path.extension().is_some_and(|ext| ext == "json") {
        serde_json::from_str::<StackApplyRequest>(content)
            .map_err(|e| anyhow::anyhow!(format_serde_json_error(&source, &e)))
    } else {
        toml::from_str::<StackApplyRequest>(content)
            .map_err(|e| anyhow::anyhow!(format_toml_error(&source, content, &e)))
    }
}

/// `file:line:col: {toml error}` mirroring `format_serde_json_error`.
pub fn format_toml_error(source: &str, input: &str, err: &toml::de::Error) -> String {
    match err.span().and_then(|span| line_col_at(input, span.start)) {
        Some((line, col)) => format!("{source}:{line}:{col}: {}", err.message()),
        None => format!("{source}: {}", err.message()),
    }
}

fn line_col_at(input: &str, byte: usize) -> Option<(usize, usize)> {
    let prefix = input.get(..byte)?;
    let line = prefix.bytes().filter(|b| *b == b'\n').count() + 1;
    let col = prefix[prefix.rfind('\n').map_or(0, |i| i + 1)..]
        .chars()
        .count()
        + 1;
    Some((line, col))
}

fn program_location(name: Option<&str>, service_index: Option<usize>) -> Option<String> {
    let name = name.map(str::trim).filter(|s| !s.is_empty());
    match (service_index, name) {
        (Some(i), Some(n)) => Some(format!("services[{i}] (name={n})")),
        (Some(i), None) => Some(format!("services[{i}]")),
        (None, Some(n)) => Some(format!("program '{n}'")),
        (None, None) => None,
    }
}

/// Structural checks for `POST /api/v1/programs` (and stack apply / include JSON).
pub fn validate_create_program_request(
    req: &CreateProgramRequest,
    log_dir: &Path,
) -> anyhow::Result<()> {
    validate_source_label(req.source.as_deref())?;
    if req.numprocs > crate::MAX_NUMPROCS_CAP {
        bail!(
            "numprocs: must be ≤ {} (got {})",
            crate::MAX_NUMPROCS_CAP,
            req.numprocs
        );
    }
    validate_env_values(&req.env)?;
    if req.command.trim().is_empty() {
        bail!("command: must not be empty");
    }
    if let Some(name) = &req.name
        && name.trim().is_empty()
    {
        bail!("name: must not be empty");
    }
    validate_health_check(req.health_check.as_ref())?;
    validate_program_log_paths(
        log_dir,
        req.stdout_logfile.as_deref(),
        req.stderr_logfile.as_deref(),
    )?;
    if let Some(artifact) = &req.artifact {
        validate_artifact_config(artifact)?;
        validate_signal_restart_requires_health_probe(Some(artifact), req.health_check.as_ref())?;
    }
    if let Some(limits) = &req.resource_limits {
        validate_resource_limits_create(limits)?;
    }
    validate_cron_concurrency(req.max_concurrent, req.max_queued)?;
    validate_jitter_sec(req.jitter_sec)?;
    Ok(())
}

/// Structural checks for `PUT /api/v1/programs/{id}` (only fields that are present).
pub fn validate_update_program_request(
    req: &UpdateProgramRequest,
    log_dir: &Path,
) -> anyhow::Result<()> {
    validate_source_label(req.source.as_deref())?;
    if let Some(env) = &req.env {
        validate_env_values(env)?;
    }
    if let Some(command) = &req.command
        && command.trim().is_empty()
    {
        bail!("command: must not be empty");
    }
    if let Some(name) = &req.name
        && name.trim().is_empty()
    {
        bail!("name: must not be empty");
    }
    validate_health_check(req.health_check.as_ref())?;
    validate_program_log_paths(
        log_dir,
        req.stdout_logfile.as_deref(),
        req.stderr_logfile.as_deref(),
    )?;
    // Empty `source` is the update clear-sentinel (omit field = no change; empty = remove).
    if let Some(artifact) = &req.artifact
        && !artifact.source.trim().is_empty()
    {
        validate_artifact_config(artifact)?;
        // Full create-style check when both fields are in the same request.
        // Updates that only touch one side are validated after merge in Manager.
        if req.health_check.is_some() {
            validate_signal_restart_requires_health_probe(
                Some(artifact),
                req.health_check.as_ref(),
            )?;
        }
    }
    validate_cron_concurrency(req.max_concurrent, req.max_queued)?;
    validate_jitter_sec(req.jitter_sec)?;
    Ok(())
}

/// `restart_policy=signal*` does not exec a new process, so a live health probe is
/// required to verify the hot-reload. Synthetic Healthy / `startsecs` alone is not enough.
pub fn validate_signal_restart_requires_health_probe(
    artifact: Option<&ArtifactConfig>,
    health_check: Option<&HealthCheck>,
) -> anyhow::Result<()> {
    if signal_restart_missing_health_probe(artifact, health_check) {
        bail!(
            "artifact.restart_policy: signal* requires an enabled health_check \
             (tcp/http/exec) so the hot-reload can be verified; configure health_check \
             or use restart_policy=immediate|manual"
        );
    }
    Ok(())
}

/// `true` when `restart_policy` is `signal*` and there is no enabled health probe.
///
/// Used by startup / `super check` warnings for legacy configs that predate the
/// create-time rejection. Invalid `restart_policy` strings return `false`.
pub fn signal_restart_missing_health_probe(
    artifact: Option<&ArtifactConfig>,
    health_check: Option<&HealthCheck>,
) -> bool {
    let Some(artifact) = artifact else {
        return false;
    };
    let Ok(policy) = parse_artifact_restart_policy(&artifact.restart_policy) else {
        return false;
    };
    if !matches!(policy, ArtifactRestartPolicy::Signal { .. }) {
        return false;
    }
    !health_check.is_some_and(|h| h.is_enabled())
}

/// `true` for exec health commands that always succeed and never verify a hot-reload.
///
/// Recognized (trim + ASCII lowercase): `true`, `:`, `/bin/true`, `/usr/bin/true`.
pub fn trivial_exec_health_probe(health_check: Option<&HealthCheck>) -> bool {
    match health_check {
        Some(HealthCheck::Exec { command, .. }) => matches!(
            command.trim().to_ascii_lowercase().as_str(),
            "true" | ":" | "/bin/true" | "/usr/bin/true"
        ),
        _ => false,
    }
}

/// Validate that `depends_on` entries reference known services, and that the
/// dependency graph formed by `graph` is acyclic.
///
/// `known` is the set of service names the reference may resolve against:
/// for a stack apply this is (existing registry programs ∪ this batch's
/// services); for single-program create/update it is just the registry.
/// A dangling name means the dependent would sit in the WAITING queue
/// forever, so it is rejected up front instead.
///
/// `graph` maps each service name to its `depends_on` list **for the whole
/// entity being validated** — for a stack apply that is every service in the
/// batch; for single-program create/update it is just the one program. A
/// cycle among these edges is rejected up front: at runtime the cycle makes
/// every member park in WAITING forever (each side sees the other as "busy",
/// so neither is ever auto-started and nothing breaks the deadlock).
pub fn validate_depends_on_refs(
    known: &std::collections::HashSet<String>,
    depends_on: &[String],
) -> anyhow::Result<()> {
    validate_dependency_graph(known, &[(current_service_name(depends_on), depends_on)])
}

/// Service name for cycle-reporting when only a flat `depends_on` is given.
fn current_service_name(depends_on: &[String]) -> String {
    format!("<program with {} depends_on>", depends_on.len())
}

/// Reference + cycle validation over a name→depends_on graph.
///
/// `known`: all resolvable names (registry ∪ batch). Entries are
/// `(service_name, depends_on)` pairs; the service name is only used for
/// error messages. Kahn's algorithm: anything left with a non-zero in-degree
/// after peeling is on (or downstream of) a cycle.
pub fn validate_dependency_graph(
    known: &std::collections::HashSet<String>,
    graph: &[(String, &[String])],
) -> anyhow::Result<()> {
    // 1. Reference check (existing behavior, unchanged error text).
    for (_, depends_on) in graph {
        let unknown: Vec<&String> = depends_on.iter().filter(|d| !known.contains(*d)).collect();
        if !unknown.is_empty() {
            let mut sorted: Vec<&str> = unknown.iter().map(|s| s.as_str()).collect();
            sorted.sort_unstable();
            bail!("depends_on: unknown service(s): {}", sorted.join(", "));
        }
    }

    // 2. Cycle check only — dangling references in the *registry* part of a
    //    proposed graph are legitimate (a WAITING dependent recovers when the
    //    missing service is recreated), so callers that overlay the request on
    //    the live registry should use `validate_dependency_cycles` directly.
    validate_dependency_cycles(graph)
}

/// Cycle-only check over a name→depends_on graph (no reference validation).
pub fn validate_dependency_cycles(graph: &[(String, &[String])]) -> anyhow::Result<()> {
    // 2. Cycle check via Kahn's algorithm over the batch-scoped graph.
    //    Nodes are service names; edges dep -> dependent. Referenced services
    //    that are not nodes of the validated batch (e.g. pre-existing registry
    //    programs referenced by a single-program request) are registered as
    //    zero-degree nodes: they cannot close a cycle, and leaving them out
    //    would strand the referencing node at in-degree > 0 and false-positive
    //    as a cycle.
    let mut in_degree: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut dependents: std::collections::HashMap<&str, Vec<&str>> =
        std::collections::HashMap::new();
    let mut self_cycles: Vec<&str> = Vec::new();

    for (name, depends_on) in graph {
        in_degree.entry(name.as_str()).or_insert(0);
        for dep in *depends_on {
            if dep == name {
                self_cycles.push(name.as_str());
                continue;
            }
            in_degree.entry(dep.as_str()).or_insert(0);
            *in_degree
                .get_mut(name.as_str())
                .expect("name inserted above") += 1;
            dependents
                .entry(dep.as_str())
                .or_default()
                .push(name.as_str());
        }
    }

    if !self_cycles.is_empty() {
        let mut sorted: Vec<&str> = self_cycles.clone();
        sorted.sort_unstable();
        bail!(
            "depends_on: service(s) depend on themselves: {}",
            sorted.join(", ")
        );
    }

    let mut queue: Vec<&str> = in_degree
        .iter()
        .filter(|&(_, deg)| *deg == 0)
        .map(|(name, _)| *name)
        .collect();
    queue.sort_unstable();

    let mut visited = 0usize;
    let mut idx = 0usize;
    while idx < queue.len() {
        let node = queue[idx];
        idx += 1;
        visited += 1;
        if let Some(children) = dependents.get(node) {
            for child in children {
                let deg = in_degree.get_mut(child).expect("edge source in graph");
                *deg -= 1;
                if *deg == 0 {
                    queue.push(child);
                }
            }
        }
    }

    if visited < in_degree.len() {
        let mut cycle: Vec<&str> = in_degree
            .iter()
            .filter(|&(_, deg)| *deg > 0)
            .map(|(name, _)| *name)
            .collect();
        cycle.sort_unstable();
        bail!(
            "depends_on: dependency cycle detected involving: {}",
            cycle.join(" -> ")
        );
    }

    Ok(())
}

/// Provenance label sanity: non-empty when present, bounded length, and no
/// newlines/control characters (it is echoed in CLI output and stored in the
/// snapshot). Format is free-form `<kind>:<detail>` by convention, not
/// enforced — callers may use any short opaque label.
fn validate_source_label(source: Option<&str>) -> anyhow::Result<()> {
    const MAX_SOURCE_LEN: usize = 128;
    if let Some(s) = source {
        if s.chars().count() > MAX_SOURCE_LEN {
            bail!("source: must be at most {MAX_SOURCE_LEN} characters");
        }
        if s.chars().any(|c| c.is_control()) {
            bail!("source: must not contain control characters or newlines");
        }
    }
    Ok(())
}

/// Shared bounds for cron concurrency fields (create and update).
fn validate_cron_concurrency(
    max_concurrent: Option<u32>,
    max_queued: Option<u32>,
) -> anyhow::Result<()> {
    if let Some(c) = max_concurrent {
        if c == 0 {
            // 0 means "use the default" — allowed, same as unset.
        } else if c > crate::MAX_CONCURRENT_CAP {
            bail!(
                "max_concurrent: must be ≤ {} (got {c})",
                crate::MAX_CONCURRENT_CAP
            );
        }
    }
    if let Some(q) = max_queued
        && q > crate::MAX_QUEUED_CAP
    {
        bail!("max_queued: must be ≤ {} (got {q})", crate::MAX_QUEUED_CAP);
    }
    Ok(())
}

/// Bound cron jitter so a huge value cannot reach `chrono::Duration::seconds`
/// (which panics past `i64::MAX / 1000`) inside the manager actor.
fn validate_jitter_sec(jitter_sec: Option<u64>) -> anyhow::Result<()> {
    if let Some(j) = jitter_sec
        && j > crate::MAX_JITTER_SEC
    {
        bail!(
            "jitter_sec: must be ≤ {} seconds (got {j})",
            crate::MAX_JITTER_SEC
        );
    }
    Ok(())
}

pub fn validate_program_log_paths(
    log_dir: &Path,
    stdout_logfile: Option<&str>,
    stderr_logfile: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(path) = stdout_logfile.filter(|s| !s.trim().is_empty()) {
        resolve_confined_log_path(log_dir, path)
            .with_context(|| format!("stdout_logfile ({path})"))?;
    }
    if let Some(path) = stderr_logfile.filter(|s| !s.trim().is_empty()) {
        resolve_confined_log_path(log_dir, path)
            .with_context(|| format!("stderr_logfile ({path})"))?;
    }
    Ok(())
}

pub fn validate_artifact_config(artifact: &ArtifactConfig) -> anyhow::Result<()> {
    if artifact.source.trim().is_empty() {
        bail!("artifact.source: must not be empty");
    }
    if artifact.destination.trim().is_empty() {
        bail!("artifact.destination: must not be empty");
    }
    let sum = artifact.checksum.trim();
    if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(
            "artifact.checksum: must be a 64-char hex SHA256 digest (got {} chars)",
            sum.len()
        );
    }
    parse_artifact_restart_policy(&artifact.restart_policy)
        .map_err(|e| anyhow::anyhow!("artifact.restart_policy: {e}"))?;
    Ok(())
}

/// Parsed OTA restart policy after a successful binary swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactRestartPolicy {
    /// SIGTERM restart (or spawn if stopped) + verification timer.
    Immediate,
    /// Commit the swap immediately; do not restart or verify.
    Manual,
    /// Deliver `signal` without marking restart_requested; keep WAL + verify timer.
    /// `signal` is a lowercase name: hup, int, term, quit, usr1, usr2.
    Signal { signal: &'static str },
}

/// Parse and validate `artifact.restart_policy`.
///
/// Accepted values:
/// - `""` / `immediate` → [`ArtifactRestartPolicy::Immediate`]
/// - `manual`
/// - `signal` (defaults to `hup`)
/// - `signal:<name>` where name ∈ hup|int|term|quit|usr1|usr2
pub fn parse_artifact_restart_policy(raw: &str) -> anyhow::Result<ArtifactRestartPolicy> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() || s == "immediate" {
        return Ok(ArtifactRestartPolicy::Immediate);
    }
    if s == "manual" {
        return Ok(ArtifactRestartPolicy::Manual);
    }
    if s == "signal" {
        return Ok(ArtifactRestartPolicy::Signal { signal: "hup" });
    }
    if let Some(rest) = s.strip_prefix("signal:") {
        let name = rest.trim();
        let signal = match name {
            "hup" | "sighup" => "hup",
            "int" | "sigint" => "int",
            "term" | "sigterm" => "term",
            "quit" | "sigquit" => "quit",
            "usr1" | "sigusr1" => "usr1",
            "usr2" | "sigusr2" => "usr2",
            _ => bail!(
                "unknown signal {name:?}; expected hup|int|term|quit|usr1|usr2 (or signal:<name>)"
            ),
        };
        return Ok(ArtifactRestartPolicy::Signal { signal });
    }
    bail!(
        "must be immediate, manual, signal, or signal:<hup|int|term|quit|usr1|usr2> (got {raw:?})"
    );
}

fn validate_resource_limits_create(limits: &ResourceLimits) -> anyhow::Result<()> {
    if let Some(c) = limits.cpu_quota
        && c <= 0.0
    {
        bail!("resource_limits.cpu_quota: must be > 0 cores (got {c})");
    }
    if let Some(m) = limits.memory_limit
        && m == 0
    {
        bail!("resource_limits.memory_limit: must be > 0 MB");
    }
    if let Some(w) = limits.memory_warn_percent
        && w > 100
    {
        bail!("resource_limits.memory_warn_percent: must be 0–100 (got {w})");
    }
    if let Some(h) = limits.memory_warn_headroom
        && h > 0
        && limits.memory_limit.is_none()
    {
        bail!("resource_limits.memory_warn_headroom: requires memory_limit");
    }
    if let Some(h) = limits.memory_high
        && h == 0
    {
        bail!("resource_limits.memory_high: must be > 0 MB");
    }
    Ok(())
}

fn validate_health_check(hc: Option<&HealthCheck>) -> anyhow::Result<()> {
    match hc {
        None | Some(HealthCheck::Disabled) => Ok(()),
        Some(check @ HealthCheck::Tcp { host, port, .. }) => {
            if host.trim().is_empty() {
                bail!("health_check.host: must not be empty");
            }
            if *port == 0 {
                bail!("health_check.port: must not be 0");
            }
            validate_health_tuning(check)
        }
        Some(check @ HealthCheck::Http { url, method, .. }) => {
            let u = url.trim();
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                bail!("health_check.url: must start with http:// or https:// (got {u:?})");
            }
            if let Some(m) = method {
                let m = m.to_ascii_uppercase();
                if !matches!(m.as_str(), "GET" | "HEAD" | "POST") {
                    bail!("health_check.method: must be GET, HEAD, or POST (got {method:?})");
                }
            }
            validate_health_tuning(check)
        }
        Some(check @ HealthCheck::Exec { command, .. }) => {
            if command.trim().is_empty() {
                bail!("health_check.command: must not be empty");
            }
            validate_health_tuning(check)
        }
    }
}

/// Shared bounds for the health probe tuning knobs.
fn validate_health_tuning(hc: &HealthCheck) -> anyhow::Result<()> {
    let interval = hc.interval_secs();
    if interval == 0 || interval > crate::MAX_HEALTH_INTERVAL_SECS {
        bail!(
            "health_check.interval_secs: must be 0 (default) or 1..={} (got {interval})",
            crate::MAX_HEALTH_INTERVAL_SECS
        );
    }
    let timeout = hc.timeout_secs();
    if timeout == 0 || timeout > crate::MAX_HEALTH_TIMEOUT_SECS {
        bail!(
            "health_check.timeout_secs: must be 0 (default) or 1..={} (got {timeout})",
            crate::MAX_HEALTH_TIMEOUT_SECS
        );
    }
    let start_period = hc.start_period_secs();
    if start_period > crate::MAX_HEALTH_INTERVAL_SECS {
        bail!(
            "health_check.start_period_secs: must be 0 (default) or 1..={} (got {start_period})",
            crate::MAX_HEALTH_INTERVAL_SECS
        );
    }
    if hc.max_failures() > crate::MAX_HEALTH_MAX_FAILURES {
        bail!(
            "health_check.max_failures: must be 0 (disabled) or 1..={} (got {})",
            crate::MAX_HEALTH_MAX_FAILURES,
            hc.max_failures()
        );
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/program_validate_tests.rs"]
mod tests;
