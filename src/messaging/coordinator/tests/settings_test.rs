use super::*;
use crate::messaging::control::{Request as ControlRequest, Response as ControlResponse};
use crate::messaging::model::RoomHistoryFilters;
use crate::messaging::native::TransportError;
use serde_json::{json, Value};

struct NoTerminals;
impl Transport for NoTerminals {
    fn request(&mut self, _method: Method) -> Result<ResponseResult, TransportError> {
        panic!("settings never reach the terminal server");
    }
}

fn root(label: &str) -> PathBuf {
    crate::utils::test_temp::unique_temp_path(&format!("bus-global-settings-{label}"))
}

/// A session in `root/name` sharing `root/settings.json`, as registry sessions do.
fn session(root: &Path, name: &str) -> Worker {
    let mut worker = Worker::open(root.join(name), Box::new(NoTerminals)).unwrap();
    worker.settings_path = Some(root.join("settings.json"));
    let sounds = root.join("sounds");
    std::fs::create_dir_all(&sounds).unwrap();
    for name in ["Blow.aiff", "Glass.aiff"] {
        std::fs::write(sounds.join(name), b"").unwrap();
    }
    worker.sound_dirs = Some(vec![sounds]);
    worker.apply_global_settings().unwrap();
    worker
}

fn sound(worker: &Worker, room: RoomId) -> (bool, Option<String>) {
    let room = worker.state.room(room).unwrap();
    (room.sound_enabled(), room.sound_name.clone())
}

fn master(worker: &Worker) -> RoomId {
    worker.state.master_room().unwrap().id
}

fn create_room(worker: &mut Worker, name: &str) -> RoomId {
    let (events, receiver) = mpsc::channel();
    worker
        .command(BusCommand::CreateRoom(name.into()), &events)
        .unwrap();
    receiver
        .try_iter()
        .find_map(|event| match event {
            BusEvent::RoomCreated { room: id, .. } => Some(id),
            _ => None,
        })
        .unwrap()
}

fn call(worker: &mut Worker, id: &str, method: &str, params: Value) -> ControlResponse {
    let (events, _receiver) = mpsc::channel();
    worker.control_response_with_events(
        &ControlRequest {
            id: id.into(),
            method: method.into(),
            params,
        },
        Some(&events),
    )
}

#[test]
fn developer_sound_setting_is_saved_for_later_sessions_and_rejects_non_system_choices() {
    let root = root("developer-sound");
    let mut first = session(&root, "first");
    let (events, receiver) = mpsc::channel();
    first
        .command(
            BusCommand::SetDeveloperSoundName(Some("glass".into())),
            &events,
        )
        .unwrap();
    assert!(receiver.try_iter().any(|event| matches!(event, BusEvent::SettingsChanged(saved) if saved.developer_sound.as_deref() == Some("Glass"))));
    let later = session(&root, "later");
    assert_eq!(
        later.settings_json()["developer_sound"],
        json!({"enabled":true,"name":"Glass"})
    );
    assert_eq!(later.settings_json()["feishu_waiting_notifications"], true);
    let path = root.join("settings.json");
    let before = std::fs::read(&path).unwrap();
    for name in ["Default", "Off", "/tmp/custom.wav"] {
        assert!(first
            .command(
                BusCommand::SetDeveloperSoundName(Some(name.into())),
                &events
            )
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    first
        .command(BusCommand::SetDeveloperSoundName(None), &events)
        .unwrap();
    first
        .command(BusCommand::SetDeveloperSoundEnabled(false), &events)
        .unwrap();
    assert!(receiver.try_iter().any(
        |event| matches!(event, BusEvent::SettingsChanged(saved) if !saved.developer_sound_enabled)
    ));
    let muted = session(&root, "muted");
    assert_eq!(
        muted.settings_json()["developer_sound"],
        json!({"enabled":false,"name":null})
    );
    assert_eq!(muted.settings_json()["feishu_waiting_notifications"], true);
    assert!(muted
        .settings_json()
        .get("developer_sound_enabled")
        .is_none());
    first
        .command(BusCommand::SetDeveloperSoundEnabled(true), &events)
        .unwrap();
    assert!(settings::load(&path).unwrap().developer_sound_enabled);
    drop(muted);
    assert_eq!(settings::load(&path).unwrap().developer_sound, None);
    assert!(settings::load(&path).unwrap().feishu_notifications);
    drop(later);
    drop(first);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn master_and_all_rooms_sounds_carry_into_every_later_session() {
    let root = root("carry");
    let mut first = session(&root, "first");
    // Defaults until someone chooses: MASTER rings with the ding, rooms stay silent.
    assert_eq!(sound(&first, master(&first)), (true, None));
    let earlier = create_room(&mut first, "earlier");
    assert_eq!(sound(&first, earlier), (false, None));

    let (events, receiver) = mpsc::channel();
    let id = master(&first);
    for command in [
        BusCommand::SetRoomSound(id, false),
        BusCommand::SetRoomSoundName(id, Some("Blow".into())),
        BusCommand::SetAllRoomsSound(true),
        BusCommand::SetAllRoomsSoundName(Some("Glass".into())),
    ] {
        first.command(command, &events).unwrap();
    }
    let changed: Vec<_> = receiver
        .try_iter()
        .filter_map(|event| match event {
            BusEvent::SettingsChanged(settings) => Some(settings.room_sound),
            _ => None,
        })
        .collect();
    let glass = crate::messaging::prefs::settings::SoundPref {
        enabled: true,
        name: Some("Glass".into()),
    };
    assert_eq!(changed.last(), Some(&glass), "the UI shows the new default");
    // All rooms sets existing rooms too; MASTER is not a work room.
    assert_eq!(sound(&first, earlier), (true, Some("Glass".into())));
    assert_eq!(sound(&first, id), (false, Some("Blow".into())));
    // A room's own choice afterwards stays its own and is not global.
    first
        .command(BusCommand::SetRoomSound(earlier, false), &events)
        .unwrap();
    assert_eq!(sound(&first, earlier), (false, Some("Glass".into())));
    let later = create_room(&mut first, "later");
    assert_eq!(sound(&first, later), (true, Some("Glass".into())));

    let mut second = session(&root, "second");
    assert_eq!(
        sound(&second, master(&second)),
        (false, Some("Blow".into()))
    );
    let room = create_room(&mut second, "work");
    assert_eq!(sound(&second, room), (true, Some("Glass".into())));
    // The session saved them, so it reopens with the same values.
    drop(second);
    let reopened = session(&root, "second");
    assert_eq!(sound(&reopened, room), (true, Some("Glass".into())));
    let saved = crate::messaging::prefs::settings::load(&root.join("settings.json")).unwrap();
    assert!(!saved.color_blind_mode);
    drop((first, reopened));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn resumed_sessions_follow_the_global_master_sound() {
    let root = root("resume");
    // A session whose own MASTER plays Blow.
    {
        let mut old = Worker::open(root.join("old"), Box::new(NoTerminals)).unwrap();
        let mut state = old.state.clone();
        state
            .set_room_sound_name(master(&old), Some("Blow".into()))
            .unwrap();
        old.save(state).unwrap();
    }
    // Settings without a MASTER sound: MASTER rings with Bus's ding.
    std::fs::write(root.join("settings.json"), br#"{"color_blind_mode":true}"#).unwrap();
    let old = session(&root, "old");
    assert_eq!(sound(&old, master(&old)), (true, None));
    let saved = crate::messaging::prefs::settings::load(&root.join("settings.json")).unwrap();
    assert!(saved.color_blind_mode, "launching keeps the other settings");
    assert_eq!(
        saved.master_sound,
        crate::messaging::prefs::settings::SoundPref {
            enabled: true,
            name: None
        }
    );
    drop(old);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn dev_settings_show_and_set_the_global_sounds() {
    let root = root("dev");
    let mut worker = session(&root, "dev");
    worker.dev_enabled = true;
    let shown = call(&mut worker, "s1", "settings", json!({}));
    assert!(shown.ok, "{shown:?}");
    assert_eq!(
        shown.result["settings"]["room_sound"],
        json!({"enabled": false, "name": null})
    );
    assert_eq!(
        shown.result["settings"]["master_sound"],
        json!({"enabled": true, "name": null})
    );

    let unknown = call(
        &mut worker,
        "r0",
        "settings.room_sound",
        json!({"on": true, "sound": "Nope"}),
    );
    assert!(!unknown.ok);
    let existing = create_room(&mut worker, "existing");
    let set = call(
        &mut worker,
        "r1",
        "settings.room_sound",
        json!({"on": true, "sound": "glass"}),
    );
    assert!(set.ok, "{set:?}");
    assert_eq!(
        set.result["room_sound"],
        json!({"enabled": true, "name": "Glass"})
    );
    // It is the All rooms sound, so rooms that already exist take it too.
    assert_eq!(sound(&worker, existing), (true, Some("Glass".into())));
    // Without --sound the name stays; Default is Bus's own ding.
    call(
        &mut worker,
        "r2",
        "settings.room_sound",
        json!({"on": false}),
    );
    let saved = crate::messaging::prefs::settings::load(&root.join("settings.json")).unwrap();
    assert_eq!(saved.room_sound.name.as_deref(), Some("Glass"));
    call(
        &mut worker,
        "r3",
        "settings.room_sound",
        json!({"on": true, "sound": "Default"}),
    );

    let master_off = call(
        &mut worker,
        "m1",
        "room.sound",
        json!({"room": "master", "on": false, "sound": "Blow"}),
    );
    assert!(master_off.ok, "{master_off:?}");
    let shown = call(&mut worker, "s2", "settings", json!({}));
    assert_eq!(
        shown.result["settings"],
        json!({
            "color_blind_mode": false,
            "developer_sound": {"enabled": true, "name": null},
            "feishu_waiting_notifications": true,
            "feishu_recipient": "ou_ca1b530d792419a044e281f998ce68dc",
            "feishu_bridge_path": null,
            "feishu": {"enabled":false,"available":false,"pending":false,"queued":0,"rate_limited":false,"error":null},
            "max_compactions_per_agent": 5,
            "max_compactions_per_agent_enabled": true,
            "idle_agents_alert": 5,
            "idle_agents_alert_enabled": true,
            "idle_alert_minutes": 5,
            "idle_alert_minutes_enabled": true,
            "disk_warning_gb": 20,
            "disk_warning_gb_enabled": true,
            "disk_critical_gb": 5,
            "disk_critical_gb_enabled": true,
            "sidebar_width": 28,
            "error_orchestrator": null,
            "error_orchestrators": [],
            "master_sound": {"enabled": false, "name": "Blow"},
            "room_sound": {"enabled": true, "name": null},
        })
    );
    // state shows each room's effective sound.
    let room = create_room(&mut worker, "work");
    let state = call(&mut worker, "s3", "state", json!({}));
    let rooms = state.result["rooms"].as_array().unwrap();
    let find = |id: RoomId| {
        rooms
            .iter()
            .find(|room| room["id"] == json!(id))
            .unwrap()
            .clone()
    };
    assert_eq!(find(master(&worker))["sound"], false);
    assert_eq!(find(master(&worker))["sound_name"], "Blow");
    assert_eq!(find(room)["sound"], true);
    assert_eq!(find(room)["sound_name"], "Default");
    drop(worker);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sidebar_width_is_saved_clamped_and_announced_to_the_ui() {
    let root = root("sidebar-width");
    let mut worker = session(&root, "sidebar-width");
    let (events, receiver) = mpsc::channel();
    for (requested, saved) in [(40, 40), (5, 20), (500, 60)] {
        worker
            .command(BusCommand::SetSidebarWidth(requested), &events)
            .unwrap();
        assert!(
            matches!(receiver.recv().unwrap(), BusEvent::SettingsChanged(settings) if settings.sidebar_width == saved),
            "{requested}"
        );
        let loaded = settings::load(&root.join("settings.json")).unwrap();
        assert_eq!(loaded.sidebar_width, saved);
        // Other sessions' settings are untouched.
        assert!(loaded.master_sound.enabled);
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn feishu_notifications_toggle_persists_and_leaves_sound_alone() {
    let root = root("developer-notifications");
    let mut worker = session(&root, "developer-notifications");
    let (events, receiver) = mpsc::channel();
    assert!(
        settings::load(&root.join("settings.json"))
            .unwrap()
            .feishu_notifications
    );
    for on in [false, true] {
        worker
            .command(BusCommand::SetFeishuNotifications(on), &events)
            .unwrap();
        let echoes: Vec<_> = receiver
            .try_iter()
            .filter_map(|event| match event {
                BusEvent::SettingsChanged(settings) => Some(settings),
                _ => None,
            })
            .collect();
        assert_eq!(echoes.len(), 1);
        assert_eq!(echoes[0].feishu_notifications, on);
        let saved = settings::load(&root.join("settings.json")).unwrap();
        assert_eq!(saved.feishu_notifications, on);
        assert!(saved.master_sound.enabled);
        assert_eq!(worker.settings_json()["feishu_waiting_notifications"], on);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn room_history_filters_survive_reload_and_disappear_with_the_room() {
    let root = root("room-history-filters");
    let mut worker = session(&root, "filters");
    let first = create_room(&mut worker, "first");
    let second = create_room(&mut worker, "second");
    let master = master(&worker);
    let (events, _) = mpsc::channel();
    for (room, filters) in [
        (
            first,
            RoomHistoryFilters {
                to_you: true,
                from_you: false,
            },
        ),
        (
            second,
            RoomHistoryFilters {
                to_you: false,
                from_you: true,
            },
        ),
        (
            master,
            RoomHistoryFilters {
                to_you: true,
                from_you: true,
            },
        ),
    ] {
        worker
            .command(BusCommand::SetRoomHistoryFilters(room, filters), &events)
            .unwrap();
    }
    drop(worker);

    let mut reopened = session(&root, "filters");
    assert_eq!(
        reopened.state.room(first).unwrap().history_filters,
        RoomHistoryFilters {
            to_you: true,
            from_you: false,
        }
    );
    assert_eq!(
        reopened.state.room(second).unwrap().history_filters,
        RoomHistoryFilters {
            to_you: false,
            from_you: true,
        }
    );
    assert_eq!(
        reopened.state.room(master).unwrap().history_filters,
        RoomHistoryFilters {
            to_you: true,
            from_you: true,
        }
    );
    reopened
        .command(BusCommand::DeleteRoom(first), &events)
        .unwrap();
    assert!(reopened.state.room(first).is_none());
    drop(reopened);

    let reloaded = session(&root, "filters");
    assert!(reloaded.state.room(first).is_none());
    assert!(
        reloaded
            .state
            .room(second)
            .unwrap()
            .history_filters
            .from_you
    );
    drop(reloaded);
    std::fs::remove_dir_all(root).unwrap();
}
