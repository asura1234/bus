//! Optimistic room entries for Add submissions, reconciled by command ID.
use super::{forms::Form, BusUi, Effect};
use crate::{
    agents::providers::launch::SetupNotice,
    messaging::{
        coordinator::{agents::AddAgent, BusCommand},
        model::{AgentId, LaunchKind, LaunchOutcome, RoomId},
        orchestration::OrchestratorSpec,
    },
};

pub(super) struct AgentCreation {
    pub(super) room: RoomId,
    pub(super) name: String,
    pub(super) state: CreationState,
    pub(super) roster_agent: Option<AgentId>,
    form_generation: u64,
    deferred: Option<DeferredCreation>,
}

struct DeferredCreation {
    command: BusCommand,
    origin_form_generation: Option<u64>,
}

pub(super) struct DismissedAgentCreation {
    pub(super) room: RoomId,
    pub(super) name: String,
    pub(super) agent: Option<AgentId>,
    pub(super) delete_command_id: Option<u64>,
    pub(super) add_settled: bool,
    pub(super) setup_required: bool,
}

pub(super) enum CreationState {
    Launching,
    NeedsConsent(Box<Form>),
    Failed(String),
}

impl BusUi {
    pub(super) fn is_dismissed_roster_agent(&self, agent: AgentId) -> bool {
        self.dismissed_agent_creations
            .values()
            .any(|dismissed| dismissed.agent == Some(agent))
    }

    /// Only the snapshot's roster entries can receive messages or open terminals.
    pub(super) fn provisional_agents(&self) -> impl Iterator<Item = (&u64, &AgentCreation)> {
        self.agent_creations.iter().filter(|(_, creation)| {
            Some(creation.room) == self.room
                && creation
                    .roster_agent
                    .is_none_or(|id| self.snapshot.state.agent(id).is_none())
                && (creation.deferred.is_some()
                    || !self.snapshot.state.agents().any(|agent| {
                        agent.room_id == creation.room
                            && agent.name == creation.name
                            && !self.is_dismissed_roster_agent(agent.id)
                    }))
        })
    }

    pub(super) fn agent_creation_errors(&self, room: RoomId) -> impl Iterator<Item = (&str, &str)> {
        let refused =
            self.agent_creations
                .values()
                .rev()
                .filter_map(move |creation| match &creation.state {
                    CreationState::Failed(error) if creation.room == room => {
                        Some((creation.name.as_str(), error.as_str()))
                    }
                    _ => None,
                });
        let state = &self.snapshot.state;
        let failed_startups = state.agents().filter_map(move |agent| {
            if agent.room_id != room
                || self
                    .agent_creations
                    .values()
                    .any(|creation| creation.roster_agent == Some(agent.id))
                || self.is_dismissed_roster_agent(agent.id)
            {
                return None;
            }
            let launch = state.current_launch_attempt(agent.id)?;
            (launch.kind == LaunchKind::Create && launch.outcome == LaunchOutcome::Failed)
                .then_some((agent.name.as_str(), agent.actionable_error.as_deref()?))
        });
        refused.chain(failed_startups)
    }

    pub(super) fn validate_agent_form_name(&self, name: &str) -> Result<String, String> {
        self.validate_agent_name(name, None)
    }

    pub(super) fn validate_agent_name(
        &self,
        name: &str,
        except: Option<AgentId>,
    ) -> Result<String, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("Name is required.".into());
        }
        let effective_except = except.or_else(|| {
            self.dismissed_agent_creations
                .values()
                .find_map(|dismissed| (dismissed.name == trimmed).then_some(dismissed.agent)?)
        });
        let name = self
            .snapshot
            .state
            .available_agent_name(name, effective_except)
            .map_err(|error| error.to_string())?;
        let unchanged = except
            .and_then(|id| self.snapshot.state.agent(id))
            .is_some_and(|agent| agent.name == name);
        if !unchanged
            && self.agent_creations.values().any(|creation| {
                creation.name == name
                    && except.is_none_or(|id| creation.roster_agent != Some(id))
                    && !matches!(creation.state, CreationState::Failed(_))
            })
        {
            return Err(format!("Agent name {name:?} already has a pending launch."));
        }
        Ok(name)
    }

    fn has_dismissed_creation_named(&self, name: &str) -> bool {
        self.dismissed_agent_creations
            .values()
            .any(|dismissed| dismissed.name == name)
    }

    pub(super) fn submit_agent_creation(
        &mut self,
        command: BusCommand,
        room: RoomId,
        name: String,
    ) {
        let (id, deferred) = if self.has_dismissed_creation_named(&name) {
            let origin_form_generation = self.form.is_some().then_some(self.form_generation);
            let id = self.next_id;
            self.next_id += 1;
            (
                id,
                Some(DeferredCreation {
                    command,
                    origin_form_generation,
                }),
            )
        } else {
            (self.queue(command, Effect::None), None)
        };
        self.open_room(room);
        self.agent_creations.retain(|_, creation| {
            creation.room != room
                || creation.name != name
                || !matches!(creation.state, CreationState::Failed(_))
        });
        self.agent_creations.insert(
            id,
            AgentCreation {
                room,
                name,
                state: CreationState::Launching,
                roster_agent: None,
                form_generation: self.form_generation,
                deferred,
            },
        );
    }

    pub(super) fn receive_agent_setup(
        &mut self,
        command_id: u64,
        input: AddAgent,
        orchestrator: Option<OrchestratorSpec>,
        notice: SetupNotice,
    ) {
        if let Some(dismissed) = self.dismissed_agent_creations.get_mut(&command_id) {
            dismissed.setup_required = true;
            if dismissed.add_settled && dismissed.delete_command_id.is_none() {
                self.dismissed_agent_creations.remove(&command_id);
                self.flush_deferred_agent_creations();
            }
            return;
        }
        let Some(creation) = self.agent_creations.get_mut(&command_id) else {
            return;
        };
        creation.state = CreationState::NeedsConsent(Box::new(Form::Consent {
            command_id,
            input,
            orchestrator,
            notice,
        }));
        if self.room == Some(creation.room)
            && self.form.is_none()
            && self.rename.is_none()
            && self.terminal.is_none()
            && self.form_generation == creation.form_generation
        {
            self.review_agent_setup(command_id);
        }
    }

    pub(super) fn review_agent_setup(&mut self, command_id: u64) {
        let Some(CreationState::NeedsConsent(form)) = self
            .agent_creations
            .get(&command_id)
            .map(|creation| &creation.state)
        else {
            return;
        };
        self.open_form((**form).clone());
    }

    pub(super) fn dismiss_provisional_agent(&mut self, command_id: u64) {
        let removed = self.agent_creations.remove(&command_id);
        self.creation_origins
            .retain(|origin| origin.id != command_id);
        if matches!(
            self.form,
            Some(Form::Consent {
                command_id: open_id,
                ..
            }) if open_id == command_id
        ) {
            if let Some(room) = self.room {
                self.open_room(room);
            } else {
                self.clear_form();
            }
        }
        let Some(creation) = removed else {
            return;
        };
        if !matches!(creation.state, CreationState::Launching) || creation.deferred.is_some() {
            return;
        }
        // Drop unsent add commands before dispatch so they never reach the server.
        if let Some(index) = self
            .pending
            .iter()
            .position(|pending| pending.id == command_id)
        {
            if !self.pending[index].enqueued {
                self.pending.remove(index);
                return;
            }
        }
        let add_settled = !self.pending.iter().any(|pending| pending.id == command_id);
        if let Some(agent) = creation.roster_agent {
            self.pending.retain(|pending| {
                pending.enqueued
                    || !matches!(pending.command, BusCommand::FocusTerminal(id) if id == agent)
            });
            let delete_id = self.queue(BusCommand::DeleteAgent(agent), Effect::None);
            self.dismissed_agent_creations.insert(
                command_id,
                DismissedAgentCreation {
                    room: creation.room,
                    name: creation.name,
                    agent: Some(agent),
                    delete_command_id: Some(delete_id),
                    add_settled,
                    setup_required: false,
                },
            );
            if self.terminal == Some(agent) {
                self.open_room(creation.room);
            }
        } else if !add_settled {
            self.dismissed_agent_creations.insert(
                command_id,
                DismissedAgentCreation {
                    room: creation.room,
                    name: creation.name,
                    agent: None,
                    delete_command_id: None,
                    add_settled: false,
                    setup_required: false,
                },
            );
        }
    }

    pub(super) fn handle_dismissed_agent_creation(
        &mut self,
        command_id: u64,
        agent: AgentId,
    ) -> bool {
        let Some(needs_delete) = self
            .dismissed_agent_creations
            .get(&command_id)
            .map(|dismissed| dismissed.agent.is_none())
        else {
            return false;
        };
        if needs_delete {
            let delete_id = self.queue(BusCommand::DeleteAgent(agent), Effect::None);
            if let Some(dismissed) = self.dismissed_agent_creations.get_mut(&command_id) {
                dismissed.agent = Some(agent);
                dismissed.delete_command_id = Some(delete_id);
            }
        }
        true
    }

    pub(super) fn receive_agent_added(&mut self, command_id: u64, agent: AgentId) -> bool {
        if self.handle_dismissed_agent_creation(command_id, agent) {
            return true;
        }
        if let Some(creation) = self.agent_creations.get_mut(&command_id) {
            creation.roster_agent = Some(agent);
        }
        false
    }

    pub(super) fn receive_agent_launch_failed(&mut self, command_id: u64, agent: AgentId) {
        if self.handle_dismissed_agent_creation(command_id, agent) {
            return;
        }
        if let Some(creation) = self.agent_creations.get_mut(&command_id) {
            creation.roster_agent = Some(agent);
        }
    }

    pub(super) fn settle_dismissed_agent_creation(
        &mut self,
        settled_id: u64,
        result: &Result<(), String>,
    ) {
        if let Some(dismissed) = self.dismissed_agent_creations.get_mut(&settled_id) {
            dismissed.add_settled = true;
        }
        let pending = &self.pending;
        self.dismissed_agent_creations.retain(|&cmd_id, dismissed| {
            if dismissed.delete_command_id == Some(settled_id) {
                dismissed.delete_command_id = None;
                let add_done =
                    dismissed.add_settled || !pending.iter().any(|pending| pending.id == cmd_id);
                return !add_done;
            }
            if cmd_id == settled_id {
                let confirmed_no_pending_ack =
                    result.is_err() || dismissed.setup_required || dismissed.agent.is_some();
                return !(dismissed.delete_command_id.is_none() && confirmed_no_pending_ack);
            }
            true
        });
        self.flush_deferred_agent_creations();
    }

    pub(super) fn flush_deferred_agent_creations(&mut self) {
        let ready: Vec<u64> = self
            .agent_creations
            .iter()
            .filter_map(|(&id, creation)| {
                (creation.deferred.is_some() && !self.has_dismissed_creation_named(&creation.name))
                    .then_some(id)
            })
            .collect();
        for old_id in ready {
            let Some(mut creation) = self.agent_creations.remove(&old_id) else {
                continue;
            };
            let Some(deferred) = creation.deferred.take() else {
                self.agent_creations.insert(old_id, creation);
                continue;
            };
            let new_id = self.queue(deferred.command, Effect::None);
            if let Some(origin) = self
                .creation_origins
                .iter_mut()
                .rev()
                .find(|origin| origin.id == new_id)
            {
                origin.form_generation = deferred.origin_form_generation;
            }
            self.agent_creations.insert(new_id, creation);
        }
    }

    pub(super) fn settle_agent_creation(&mut self, command_id: u64, result: &Result<(), String>) {
        self.settle_dismissed_agent_creation(command_id, result);
        let Some(creation) = self.agent_creations.get_mut(&command_id) else {
            return;
        };
        match result {
            Ok(()) if matches!(creation.state, CreationState::Launching) => {
                self.agent_creations.remove(&command_id);
            }
            Ok(()) => {}
            Err(error) => {
                // A native refusal can arrive after Bus saved the roster entry.
                // Bind its notice to that exact agent so rename or deletion
                // cannot turn it back into a provisional row.
                creation.roster_agent = creation.roster_agent.or_else(|| {
                    self.snapshot.state.agents().find_map(|agent| {
                        (agent.room_id == creation.room
                            && agent.name == creation.name
                            && agent.actionable_error.as_deref() == Some(error.as_str()))
                        .then_some(agent.id)
                    })
                });
                creation.state = CreationState::Failed(error.clone());
            }
        }
    }
}
