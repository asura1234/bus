//! Current session, owner and durable capture attestations remain messaging policy.
use std::path::Path;

use super::NativeResumeFacts;
use crate::agents::providers::{
    hook_json::{read_resume_json, HookContext},
    spool::Manifest,
};
use crate::messaging::{
    identity,
    model::{AgentId, BusState, RoomAgent},
};

pub(crate) const RETIRED_OWNER: &str = "Bus resume owner was deleted";

fn missing_owner_reason(
    state: &BusState,
    facts: &NativeResumeFacts,
    fallback: &'static str,
) -> &'static str {
    let retired_owner = || {
        let name = facts.agent_name.as_deref()?;
        let (_, id) = name.strip_prefix("bus-r")?.split_once("-a")?;
        let id = AgentId(id.parse().ok()?);
        let retired = state.retired_agent(id)?;
        (state.agent(id).is_none() && name == identity::managed_name(retired.room, id))
            .then_some(retired)
    };
    if retired_owner()
        .zip(facts.managed_agent.as_deref())
        .is_some_and(|(retired, managed)| {
            // Legacy retirement records did not save the provider.
            retired.provider.is_none_or(|provider| {
                crate::agents::same_detected_agent(
                    identity::provider_kind(provider).label(),
                    managed,
                )
            })
        })
    {
        return RETIRED_OWNER;
    }
    fallback
}

pub(super) fn unstarted_owner<'a>(
    state: &'a BusState,
    facts: &NativeResumeFacts,
) -> Result<&'a RoomAgent, String> {
    let mut owners = state.agents().filter(|agent| {
        facts.agent_name.as_deref()
            == Some(identity::managed_name(agent.room_id, agent.id).as_str())
            && facts.managed_agent.as_deref()
                == Some(identity::provider_kind(agent.provider).label())
            && (super::super::is_unstarted(state, agent)
                || super::super::claude_startup_only(state, agent)
                || super::super::agy_bootstrap_bound(state, agent))
    });
    let agent = owners.next().ok_or_else(|| {
        missing_owner_reason(
            state,
            facts,
            "Bus resume has no matching unstarted provider owner",
        )
    })?;
    if owners.next().is_some() {
        return Err("Bus resume unstarted ownership is ambiguous".into());
    }
    Ok(agent)
}

pub(super) fn has_claude_conversation(spool: &Path, session: &str) -> bool {
    use crate::agents::providers::{claude_code, spool as callbacks};

    let pending_turn = callbacks::evidence_records(spool).map_or(true, |mut records| records.any(|record| {
        !record.nested_provider && matches!(claude_code::hooks::parse(&record.value),
            Ok(callbacks::Parsed::Started { session: observed, .. }
                | callbacks::Parsed::Final { session: observed, .. }
                | callbacks::Parsed::Failure { session: observed, .. }
                | callbacks::Parsed::BackgroundPending { session: observed, .. }) if observed == session)
    }));
    pending_turn || claude_code::resume::has_transcript(session)
}

/// Inspect durable callback evidence (and any already-bound bootstrap session
/// in `state.json`) for an AGY launch whose terminal snapshot still holds a
/// bare unstarted plan. When exactly one verified conversation UUID belongs to
/// this launch and no other Bus agent owns it, resume that conversation instead
/// of launching bare `agy`.
pub(super) fn pending_agy_session(
    state: &BusState,
    agent: &RoomAgent,
    hooks: &HookContext,
) -> Result<Option<crate::agents::resume::catalog::PersistedAgentSession>, String> {
    use crate::agents::{
        providers::{agy, launch, spool as callbacks, ProviderKind},
        resume::catalog::{AgentSessionRef, PersistedAgentSession},
    };

    let mut found: Option<String> = agent
        .runtime_identity
        .session_id
        .as_deref()
        .filter(|id| launch::is_session_uuid(id))
        .map(str::to_owned);
    let records = callbacks::evidence_records(&hooks.spool)
        .map_err(|_| "Bus resume AGY callback evidence is unavailable")?;
    for record in records {
        if record.nested_provider {
            continue;
        }
        if record.manifest.routing_key.0 != agent.id.0
            || record.manifest.provider != ProviderKind::Agy
            || record.manifest.launch_id != hooks.launch_id
        {
            return Err("Bus resume AGY callback evidence does not match its saved owner".into());
        }
        let parsed = agy::hooks::parse(&record.value)
            .map_err(|_| "Bus resume AGY callback evidence is unreadable")?;
        let session = match parsed {
            callbacks::Parsed::Session { session, .. }
            | callbacks::Parsed::Started { session, .. }
            | callbacks::Parsed::ReconcileSession { session } => session,
            callbacks::Parsed::Ignore => continue,
            _ => continue,
        };
        if !launch::is_session_uuid(&session) {
            return Err("Bus resume AGY callback evidence has an invalid conversation ID".into());
        }
        if let Some(existing) = &found {
            if existing != &session {
                return Err("Bus resume AGY callback evidence has multiple conversations".into());
            }
        } else {
            found = Some(session);
        }
    }
    let Some(session) = found else {
        return Ok(None);
    };
    if state.agents().any(|other| {
        other.id != agent.id && other.runtime_identity.session_id.as_deref() == Some(&session)
    }) {
        return Err("Bus resume AGY conversation already belongs to another agent".into());
    }
    let session_ref = AgentSessionRef::id(&session)
        .ok_or("Bus resume AGY conversation is not a valid session ID")?;
    Ok(Some(PersistedAgentSession {
        source: "herdr:agy".into(),
        agent: "agy".into(),
        session_ref,
    }))
}

pub(super) fn verified_capture(
    root: &Path,
    agent: &RoomAgent,
    binary: &Path,
) -> Result<HookContext, String> {
    let launch = agent
        .runtime_identity
        .launch_id
        .as_deref()
        .filter(|launch| {
            !launch.is_empty()
                && launch
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        .ok_or("Bus resume launch identity is missing or invalid")?;
    let spool = root.join("callbacks").join(launch);
    let canonical_root = root
        .canonicalize()
        .map_err(|_| "Bus resume root unavailable")?;
    if spool
        .canonicalize()
        .map_err(|_| "Bus resume callback directory missing")?
        != canonical_root.join("callbacks").join(launch)
    {
        return Err("Bus resume callback directory escaped its saved root".into());
    }
    let manifest: Manifest =
        serde_json::from_value(read_resume_json(&spool.join("manifest.json"))?)
            .map_err(|_| "Bus resume callback manifest is invalid")?;
    if manifest.routing_key.0 != agent.id.0
        || manifest.provider != identity::provider_kind(agent.provider)
        || manifest.launch_id != launch
    {
        return Err("Bus resume callback manifest does not match its saved owner".into());
    }
    Ok(HookContext {
        binary: binary.to_path_buf(),
        spool,
        launch_id: launch.into(),
    })
}

pub(super) fn resume_owner<'a>(
    state: &'a BusState,
    facts: &NativeResumeFacts,
    session: &crate::agents::resume::catalog::PersistedAgentSession,
) -> Result<
    (
        &'a RoomAgent,
        Option<crate::agents::resume::catalog::PersistedAgentSession>,
    ),
    String,
> {
    let owns = |agent: &&RoomAgent, value: &str| {
        identity::provider_kind(agent.provider).label() == session.agent
            && agent.runtime_identity.session_id.as_deref() == Some(value)
    };
    let mut candidates = state
        .agents()
        .filter(|agent| owns(agent, &session.session_ref.value));
    let mut corrected = None;
    let agent = match candidates.next() {
        Some(agent) => {
            if candidates.next().is_some()
                || facts.agent_name.as_deref()
                    != Some(identity::managed_name(agent.room_id, agent.id).as_str())
            {
                return Err("Bus resume ownership is ambiguous or mismatched".into());
            }
            agent
        }
        // The terminal kept a conversation Bus moved away from, as an older
        // server did for a Cursor new chat after `agent clear`. The agent
        // this terminal was launched for, by name and provider, resumes the
        // conversation its own hooks bound, never one another agent owns.
        None => {
            let mut named = state.agents().filter(|agent| {
                identity::provider_kind(agent.provider).label() == session.agent
                    && facts.agent_name.as_deref()
                        == Some(identity::managed_name(agent.room_id, agent.id).as_str())
            });
            let agent = named.next().ok_or_else(|| {
                missing_owner_reason(state, facts, "Bus resume has no matching saved owner")
            })?;
            let bound = agent
                .runtime_identity
                .session_id
                .as_deref()
                .ok_or("Bus resume has no matching saved owner")?;
            if named.next().is_some()
                || state.agents().filter(|other| owns(other, bound)).count() != 1
            {
                return Err("Bus resume ownership is ambiguous or mismatched".into());
            }
            let session_ref = crate::agents::resume::catalog::AgentSessionRef::id(bound)
                .ok_or("Bus resume session is not a provider session ID")?;
            corrected = Some(crate::agents::resume::catalog::PersistedAgentSession {
                source: session.source.clone(),
                agent: session.agent.clone(),
                session_ref,
            });
            agent
        }
    };
    Ok((agent, corrected))
}
