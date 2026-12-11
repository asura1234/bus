//! Validate saved ownership before reconstructing a provider's capture extras.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::agents::{
    providers::{hook_json::HookContext, ProviderKind},
    resume::catalog::{AgentResumePlan, AgentSessionRefKind, PersistedAgentSession},
};
use crate::messaging::{identity, storage::state_store::JsonStore};

mod ownership;
pub(crate) use ownership::RETIRED_OWNER;

/// An immutable snapshot extracted by the server. No PTY/state handle crosses
/// this boundary, and the snapshot alone does not attest ownership.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct NativeResumeFacts {
    pub(crate) agent_name: Option<String>,
    pub(crate) managed_agent: Option<String>,
    pub(crate) session: Option<PersistedAgentSession>,
}

impl NativeResumeFacts {
    pub(crate) fn is_bus_owned(&self) -> bool {
        self.agent_name
            .as_deref()
            .is_some_and(|name| name.starts_with("bus-r"))
    }
}

/// Caller-captured native server context; providers do not read ambient room,
/// session or CLI configuration themselves.
#[derive(Clone, Debug)]
pub(crate) struct NativeResumeContext {
    pub(crate) root: Option<PathBuf>,
    pub(crate) session_name: Option<String>,
    pub(crate) config_root: PathBuf,
    pub(crate) project: PathBuf,
    pub(crate) binary: PathBuf,
}

impl NativeResumeContext {
    pub(crate) fn is_bus_server(&self) -> bool {
        self.root
            .as_ref()
            .is_some_and(|root| root.is_absolute() && self.config_root == root.join("herdr-config"))
            && self.session_name.as_deref() == Some(super::super::DEFAULT_SESSION)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchExtras {
    pub(crate) env: Vec<(String, String)>,
    pub(crate) args: Vec<String>,
    /// Use the conversation Bus hooks bound when the terminal kept a stale one.
    pub(crate) session: Option<PersistedAgentSession>,
    pub(crate) discard_session: Option<String>,
    pub(crate) claude_evidence_stamp: Option<SystemTime>,
}

impl LaunchExtras {
    pub(crate) fn apply_fresh_plan(&self, plan: &mut AgentResumePlan) {
        if self.discard_session.is_some() {
            plan.argv.truncate(1);
        }
    }
}

pub(crate) fn for_native_resume(
    context: &NativeResumeContext,
    facts: &NativeResumeFacts,
    plan: &AgentResumePlan,
) -> Result<LaunchExtras, String> {
    // Reserved names or inherited data-root variables do not opt another
    // native server into Bus lifecycle ownership.
    if !facts.is_bus_owned() || !context.is_bus_server() {
        return Ok(LaunchExtras::default());
    }
    load(context, facts, plan)
}

pub(crate) fn load(
    context: &NativeResumeContext,
    facts: &NativeResumeFacts,
    plan: &AgentResumePlan,
) -> Result<LaunchExtras, String> {
    if !facts.is_bus_owned() {
        return Ok(LaunchExtras::default());
    }
    let state = load_state(context)?;
    let owner = verified_owner(context, facts, plan, &state)?;
    // The coordinator commits a newly bound session to state.json before
    // unlinking the callback file (`finish_batch`). If `load_state` ran just
    // before that commit and the spool scan ran just after unlink, re-reading
    // state.json once observes the newly bound AGY conversation UUID instead of
    // returning a stale bare launch that would later fail revalidation.
    let recheck_state = (facts.session.is_none()
        && owner.corrected.is_none()
        && owner.agent.provider == crate::messaging::model::Provider::Agy)
        .then(|| load_state(context))
        .transpose()?;
    let (
        CapturedOwner {
            agent,
            corrected,
            hooks,
            discard_session,
        },
        _owner_state,
    ) = match &recheck_state {
        Some(fresh) => (verified_owner(context, facts, plan, fresh)?, fresh),
        None => (owner, &state),
    };
    let mut extras = prepare_capture(context, facts, agent, corrected, &hooks)?;
    if let Some(session) = discard_session {
        let stamp = spool_stamp(&hooks.spool)?;
        if !ownership::has_claude_conversation(&hooks.spool, &session) {
            extras.claude_evidence_stamp = Some(stamp);
            extras.discard_session = Some(session);
        } else if facts.session.is_none() {
            return Err("Bus resume cannot discard a saved provider conversation".into());
        }
    }
    Ok(extras)
}

pub(crate) fn revalidate(
    context: &NativeResumeContext,
    facts: &NativeResumeFacts,
    plan: &AgentResumePlan,
    session: Option<&PersistedAgentSession>,
    discard_session: Option<&str>,
    claude_evidence_stamp: Option<SystemTime>,
    env: &[(String, String)],
) -> Result<(), String> {
    let state = load_state(context)?;
    let owner = verified_owner(context, facts, plan, &state)?;
    if owner.corrected.as_ref() != session
        || discard_session.is_some_and(|session| owner.discard_session.as_deref() != Some(session))
        || match claude_evidence_stamp {
            Some(expected) => spool_stamp(&owner.hooks.spool)? != expected,
            None => {
                discard_session.is_some()
                    || facts.session.is_none() && owner.discard_session.is_some()
            }
        }
        || !env
            .iter()
            .any(|(key, value)| key == "BUS_LAUNCH_ID" && *value == owner.hooks.launch_id)
    {
        return Err("Bus resume owner changed during preparation".into());
    }
    Ok(())
}

fn spool_stamp(spool: &Path) -> Result<SystemTime, String> {
    std::fs::metadata(spool)
        .and_then(|metadata| metadata.modified())
        .map_err(|_| "Bus resume callback evidence is unavailable".into())
}

fn load_state(context: &NativeResumeContext) -> Result<crate::messaging::model::BusState, String> {
    let root = context
        .root
        .as_deref()
        .filter(|root| root.is_absolute())
        .ok_or("Bus resume data root unavailable")?;
    if !context.is_bus_server() {
        return Err("Bus resume context belongs to another server session".into());
    }
    JsonStore::new(root.join("state.json"))
        .load()
        .map_err(|error| {
            let (stage, raw_os_error, _) = error.diagnostic();
            tracing::warn!(event = "bus.resume.state_unreadable", stage, raw_os_error = ?raw_os_error,
                "Bus resume state load failed");
            "Bus resume state is unreadable"
        })?
        .ok_or_else(|| "Bus resume state is missing".into())
}

struct CapturedOwner<'a> {
    agent: &'a crate::messaging::model::RoomAgent,
    corrected: Option<PersistedAgentSession>,
    hooks: HookContext,
    discard_session: Option<String>,
}

fn verified_owner<'a>(
    context: &NativeResumeContext,
    facts: &NativeResumeFacts,
    plan: &AgentResumePlan,
    state: &'a crate::messaging::model::BusState,
) -> Result<CapturedOwner<'a>, String> {
    let (agent, mut corrected) = if facts.session.is_none() {
        if super::unstarted_plan(facts, Some(&plan.argv)).as_ref() != Some(plan) {
            return Err("Bus resume has no saved provider session".into());
        }
        (ownership::unstarted_owner(state, facts)?, None)
    } else {
        ownership::resume_owner(state, facts, saved_session(facts, plan)?)?
    };
    if agent.deletion_pending
        || state
            .room(agent.room_id)
            .is_none_or(|room| room.deletion_pending)
        || agent.session_binding_invalidated
    {
        return Err("Bus resume is suspended by deletion or invalidated identity".into());
    }
    let root = context
        .root
        .as_deref()
        .ok_or("Bus resume data root unavailable")?;
    let hooks = ownership::verified_capture(root, agent, &context.binary)?;
    let adopted = crate::agents::providers::launch::reserved_session(&hooks.spool).is_some();
    if facts.session.is_none() && adopted {
        return Err("Bus resume cannot replace an adopted session with an empty launch".into());
    }
    let discard_session =
        (corrected.is_none() && !adopted && super::claude_startup_only(state, agent))
            .then_some(agent.runtime_identity.session_id.as_ref())
            .flatten()
            .cloned();
    if facts.session.is_none()
        && corrected.is_none()
        && agent.provider == crate::messaging::model::Provider::Agy
    {
        corrected = ownership::pending_agy_session(state, agent, &hooks)?;
    }
    if facts.session.is_none()
        && agent.runtime_identity.session_id.is_some()
        && discard_session.is_none()
        && corrected.is_none()
    {
        return Err("Bus resume cannot discard a saved provider conversation".into());
    }
    Ok(CapturedOwner {
        agent,
        corrected,
        hooks,
        discard_session,
    })
}

fn prepare_capture(
    context: &NativeResumeContext,
    facts: &NativeResumeFacts,
    agent: &crate::messaging::model::RoomAgent,
    corrected: Option<PersistedAgentSession>,
    hooks: &HookContext,
) -> Result<LaunchExtras, String> {
    let mut args = crate::agents::providers::launch::saved_options(
        identity::provider_kind(agent.provider),
        &hooks.spool,
    )?;
    if facts.session.is_some() || corrected.is_some() {
        args = crate::agents::providers::launch::resumable_options(
            identity::provider_kind(agent.provider),
            &args,
        );
    } else {
        args = crate::agents::providers::launch::unstarted_options(
            identity::provider_kind(agent.provider),
            &args,
        );
    }
    crate::agents::providers::launch::apply_run_permissions(
        identity::provider_kind(agent.provider),
        &mut args,
    );
    if agent.provider == ProviderKind::Kimi {
        crate::agents::providers::kimi::launch::validate_run_permissions(&args)?;
    }
    let project = if agent.provider == ProviderKind::Codex {
        // Saved --cd paths are relative to the launch cwd, not the restored
        // shell's project root. Resume must validate the hooks Codex loads.
        let directory =
            crate::agents::providers::codex::launch::project_directory(&agent.cwd, &args)?;
        crate::agents::providers::launch::project_root(&directory)
    } else {
        context.project.clone()
    };
    let (path, capture, rebound) = capture_args(agent.provider, hooks, &project)?;
    crate::agents::providers::launch::extend_generated_args(
        identity::provider_kind(agent.provider),
        &mut args,
        capture,
    );
    if rebound {
        tracing::info!(event = "bus.resume.hooks_rebound", agent_id = agent.id.0,
            path = %path.display(), "Bus hooks moved back to this executable for resume");
    }
    // Prompt policy stays with messaging; provider-specific argv stays below it.
    let prompt = if agent.provider == ProviderKind::Kimi && facts.session.is_none() {
        crate::messaging::orchestration::prompt_args(
            agent.provider,
            &hooks
                .spool
                .join(crate::messaging::orchestration::PROMPT_FILE),
            false,
        )?
        .unwrap_or_default()
    } else {
        crate::messaging::orchestration::resume_prompt_args(agent.provider, &hooks.spool)?
    };
    crate::agents::providers::launch::extend_generated_args(
        identity::provider_kind(agent.provider),
        &mut args,
        prompt,
    );
    Ok(LaunchExtras {
        env: capture_environment(agent.provider, hooks)?,
        args,
        session: corrected,
        discard_session: None,
        claude_evidence_stamp: None,
    })
}

fn capture_environment(
    provider: ProviderKind,
    hooks: &HookContext,
) -> Result<Vec<(String, String)>, String> {
    match provider {
        ProviderKind::Grok => {
            return Ok(crate::agents::providers::grok::launch::environment(hooks)?
                .into_iter()
                .collect())
        }
        ProviderKind::Kimi => {
            return Ok(crate::agents::providers::kimi::launch::environment(hooks)?
                .into_iter()
                .collect())
        }
        _ => {}
    }
    let mut env = hooks.env();
    let mut env: Vec<_> = ["BUS_LAUNCH_ID", "BUS_CALLBACK_DIR"]
        .map(|key| {
            (
                key.to_owned(),
                env.remove(key)
                    .expect("HookContext sets both capture variables"),
            )
        })
        .into();
    env.extend(crate::agents::providers::launch::runtime_env(provider));
    // A new tab opts in through `codex::launch::environment`. Resume must
    // carry that same flag or the restored pane never binds the native port.
    #[cfg(unix)]
    if provider == ProviderKind::Codex {
        let native = crate::agents::providers::codex::launch::environment(hooks);
        if native
            .get("BUS_CODEX_NATIVE")
            .is_some_and(|value| value == "1")
        {
            if let Some(path) = native.get("PATH") {
                env.push(("PATH".to_owned(), path.clone()));
            }
            env.push(("BUS_CODEX_NATIVE".to_owned(), "1".to_owned()));
        }
    }
    Ok(env)
}

fn saved_session<'a>(
    facts: &'a NativeResumeFacts,
    plan: &AgentResumePlan,
) -> Result<&'a PersistedAgentSession, String> {
    let session = facts
        .session
        .as_ref()
        .ok_or("Bus resume has no saved provider session")?;
    // The server labels a managed terminal by AgentKind, which folds Claude wrappers
    // into Claude, while the saved session keeps the provider namespace. Compare
    // the parsed kind so one harness matches, and keep the official pair and
    // plan comparison below exact.
    let saved_kind = crate::agents::parse_agent_label(&session.agent);
    let managed_kind = facts
        .managed_agent
        .as_deref()
        .and_then(crate::agents::parse_agent_label);
    if session.session_ref.kind != AgentSessionRefKind::Id
        || saved_kind.is_none()
        || managed_kind != saved_kind
        || crate::agents::resume::catalog::plan(
            &session.source,
            &session.agent,
            &session.session_ref,
        )
        .as_ref()
            != Some(plan)
    {
        return Err("Bus resume plan does not match its official saved provider session".into());
    }
    Ok(session)
}

fn capture_args(
    provider: crate::messaging::model::Provider,
    hooks: &HookContext,
    project: &Path,
) -> Result<(PathBuf, Vec<String>, bool), String> {
    use crate::agents::providers::{agy, claude_code, codex, cursor, grok, kimi};
    match identity::provider_kind(provider) {
        ProviderKind::ClaudeCode
        | ProviderKind::ClaudeDs
        | ProviderKind::ClaudeArgon
        | ProviderKind::ClaudeGpt => claude_code::resume::capture_args(hooks, project),
        ProviderKind::Codex => codex::resume::capture_args(hooks, project),
        ProviderKind::Cursor => cursor::resume::capture_args(hooks, project),
        ProviderKind::Grok => grok::resume::capture_args(hooks, project),
        ProviderKind::Kimi => kimi::resume::capture_args(hooks, project),
        ProviderKind::Agy => agy::resume::capture_args(hooks, project),
        #[cfg(feature = "dev-tools")]
        ProviderKind::Fake => Ok((hooks.spool.clone(), Vec::new(), false)),
    }
}
