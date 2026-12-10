//! Global settings the coordinator applies to its session: MASTER's sound, the
//! All rooms sound, which new work rooms start with, and the compaction and
//! idle-agent limits behind Bus's notices (see `bus::settings`).
use super::{mpsc, BusEvent, BusState, Room, RoomId, RoomKind, Worker};
#[cfg(test)]
use super::{BusCommand, Method, Path, PathBuf, ResponseResult, Transport};
use crate::messaging::prefs::settings::{self, BusSettings, SoundPref};

impl Worker {
    pub(super) fn set_developer_sound_enabled(
        &mut self,
        enabled: bool,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.developer_sound_enabled = enabled)?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    pub(super) fn set_developer_sound(
        &mut self,
        name: Option<String>,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let name = match name {
            Some(name) => Some(
                crate::platform::sound::find_sound(&self.system_sounds(), &name)
                    .ok_or_else(|| format!("Unknown system sound {name:?}"))?
                    .name
                    .clone(),
            ),
            None => None,
        };
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.developer_sound = name)?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    /// Each tick re-reads the limits, so a change made in any Bus applies here.
    pub(super) fn refresh_setting_notices(&mut self) -> Result<(), String> {
        let saved = self
            .settings_path
            .as_deref()
            .and_then(|path| settings::load(path).ok())
            .unwrap_or_default();
        let mut state = self.state.clone();
        let now = self.now_ms();
        let compactions = state
            .notify_compaction_limits(
                saved.max_compactions_per_agent,
                saved.max_compactions_per_agent_enabled,
                now,
            )
            .map_err(|error| error.to_string())?;
        let mut alerted = self.idle_alerted_rooms.clone();
        let idle = state
            .notify_idle_agents(
                saved
                    .idle_agents_alert_enabled
                    .then_some(saved.idle_agents_alert),
                saved
                    .idle_alert_minutes_enabled
                    .then_some(saved.idle_alert_minutes),
                now,
                &mut alerted,
            )
            .map_err(|error| error.to_string())?;
        if compactions || idle {
            self.save(state)?;
        }
        // Commit the in-memory edge only after the notice is saved successfully.
        self.idle_alerted_rooms = alerted;
        Ok(())
    }

    pub(super) fn set_idle_agents_alert(
        &mut self,
        limit: u32,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        settings::validate_idle_agents_alert(limit)?;
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.idle_agents_alert = limit)?;
        self.refresh_setting_notices()?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    pub(super) fn set_idle_agents_alert_enabled(
        &mut self,
        enabled: bool,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| {
            settings.idle_agents_alert_enabled = enabled;
        })?;
        self.refresh_setting_notices()?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    pub(super) fn set_idle_alert_minutes(
        &mut self,
        minutes: u32,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        settings::validate_idle_alert_minutes(minutes)?;
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.idle_alert_minutes = minutes)?;
        self.refresh_setting_notices()?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    pub(super) fn set_idle_alert_minutes_enabled(
        &mut self,
        enabled: bool,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| {
            settings.idle_alert_minutes_enabled = enabled;
        })?;
        self.refresh_setting_notices()?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    fn apply_compaction_limit(&mut self, limit: u32, enabled: bool) -> Result<(), String> {
        let mut state = self.state.clone();
        if state
            .notify_compaction_limits(limit, enabled, crate::messaging::storage::io::now_ms())
            .map_err(|error| error.to_string())?
        {
            self.save(state)?;
        }
        Ok(())
    }

    pub(super) fn set_max_compactions_per_agent(
        &mut self,
        limit: u32,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        settings::validate_compaction_limit(limit)?;
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.max_compactions_per_agent = limit)?;
        self.apply_compaction_limit(limit, saved.max_compactions_per_agent_enabled)?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    pub(super) fn set_max_compactions_per_agent_enabled(
        &mut self,
        enabled: bool,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| {
            settings.max_compactions_per_agent_enabled = enabled;
        })?;
        self.apply_compaction_limit(
            saved.max_compactions_per_agent,
            saved.max_compactions_per_agent_enabled,
        )?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    /// The sidebar width is global like the other settings; the UI redraws
    /// from the `SettingsChanged` it gets back.
    pub(super) fn set_sidebar_width(
        &mut self,
        width: u16,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let width = settings::clamp_sidebar_width(width);
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.sidebar_width = width)?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        Ok(())
    }

    pub(super) fn set_feishu_recipient(
        &mut self,
        recipient: String,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        crate::messaging::feishu::validate_recipient(&recipient)?;
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.feishu_recipient = recipient)?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        self.pump_feishu(events, crate::messaging::storage::io::now_ms())
    }

    pub(super) fn set_feishu_cli_path(
        &mut self,
        program: Option<String>,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let path = self
            .settings_path
            .as_deref()
            .ok_or("Bus settings location unavailable")?;
        let saved = settings::update(path, |settings| settings.feishu_bridge_path = program)?;
        let _ = events.send(BusEvent::SettingsChanged(saved));
        self.pump_feishu(events, crate::messaging::storage::io::now_ms())
    }

    /// At launch, MASTER takes the global sound.
    pub(super) fn apply_global_settings(&mut self) -> Result<(), String> {
        let Some(path) = self.settings_path.clone() else {
            return Ok(());
        };
        let Some(id) = self.state.master_room().map(|master| master.id) else {
            return Ok(());
        };
        let pref = settings::load(&path).unwrap_or_default().master_sound;
        let mut state = self.state.clone();
        state
            .set_room_sound(id, pref.enabled)
            .and_then(|()| state.set_room_sound_name(id, pref.name))
            .map_err(|e| e.to_string())?;
        self.save(state)
    }

    /// A new work room starts with the global All rooms sound.
    pub(super) fn apply_new_room_sound(&self, state: &mut BusState, room: RoomId) {
        let Some(path) = &self.settings_path else {
            return;
        };
        let pref = settings::load(path).unwrap_or_default().room_sound;
        let applied = state
            .set_room_sound(room, pref.enabled)
            .and_then(|()| state.set_room_sound_name(room, pref.name));
        if let Err(error) = applied {
            tracing::warn!(%error, "new room sound not applied");
        }
    }

    /// MASTER's sound changed in this session; it is global, so save it.
    pub(super) fn record_master_sound(&self, state: &BusState, room: RoomId) -> Result<(), String> {
        let (Some(path), Some(master)) = (&self.settings_path, state.master_room()) else {
            return Ok(());
        };
        if master.id != room {
            return Ok(());
        }
        let pref = room_sound(master);
        settings::update(path, |settings| settings.master_sound = pref).map(|_| ())
    }

    /// The All rooms sound: sets the changed part (on/off, the sound, or both)
    /// on every work room, and saves it as what new rooms start with. A room's
    /// other part stays, so a room can still differ afterwards.
    pub(super) fn set_all_rooms_sound(
        &mut self,
        enabled: Option<bool>,
        name: Option<Option<String>>,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<BusSettings, String> {
        // Checked first so a missing settings file changes no room.
        let path = self
            .settings_path
            .clone()
            .ok_or("Bus settings location unavailable")?;
        let mut state = self.state.clone();
        let rooms: Vec<RoomId> = state
            .rooms()
            .filter(|room| room.kind == RoomKind::Work)
            .map(|room| room.id)
            .collect();
        for room in rooms {
            if let Some(on) = enabled {
                state.set_room_sound(room, on).map_err(|e| e.to_string())?;
            }
            if let Some(name) = &name {
                state
                    .set_room_sound_name(room, name.clone())
                    .map_err(|e| e.to_string())?;
            }
        }
        self.save(state)?;
        let saved = settings::update(&path, |settings| {
            if let Some(on) = enabled {
                settings.room_sound.enabled = on;
            }
            if let Some(name) = name {
                settings.room_sound.name = name;
            }
        })?;
        let _ = events.send(BusEvent::SettingsChanged(saved.clone()));
        Ok(saved)
    }
}

/// A room's effective sound, as the Settings screen shows it.
fn room_sound(room: &Room) -> SoundPref {
    SoundPref {
        enabled: room.sound_enabled(),
        name: room.sound_name.clone(),
    }
}

#[cfg(test)]
#[path = "tests/settings_test.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/idle_agents_test.rs"]
mod idle_agents_tests;
