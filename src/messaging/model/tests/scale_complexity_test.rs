//! Scale-invariant complexity & hot-path regression tests.
//!
//! Seeds realistic archived `Arc<History>` populations (`N = 500` vs `N = 50,000`
//! archived requests + notices across 10 rooms and 40 agents) and proves that
//! `developer_alerts`, `prepare_feishu_alerts`, `route_worker_replies`, and
//! `resolve_parked_feishu` stay strictly independent of permanent archive size.
use super::*;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(unix)]
fn thread_cpu_us() -> u64 {
    let mut value = std::mem::MaybeUninit::<libc::timespec>::uninit();
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, value.as_mut_ptr()) },
        0
    );
    let value = unsafe { value.assume_init() };
    value.tv_sec as u64 * 1_000_000 + value.tv_nsec as u64 / 1_000
}

#[cfg(not(unix))]
fn thread_cpu_us() -> u64 {
    0
}

pub(crate) fn measure_us(mut f: impl FnMut()) -> u64 {
    #[cfg(unix)]
    {
        let start = thread_cpu_us();
        f();
        thread_cpu_us().saturating_sub(start)
    }
    #[cfg(not(unix))]
    {
        let start = Instant::now();
        f();
        start.elapsed().as_micros() as u64
    }
}

/// Builds a session with 10 rooms, 40 agents, `archived_requests` archived
/// requests, `archived_notices` archived notices in `Arc<History>`, plus 20
/// live requests.
pub(crate) fn seeded_state(
    archived_requests: usize,
    archived_notices: usize,
) -> (BusState, RoomId, AgentId) {
    let mut state = BusState::default();
    let master = state.ensure_master_room();
    let mut rooms = vec![master];
    for i in 1..10 {
        rooms.push(state.create_room(&format!("room-{i}")).unwrap());
    }
    let mut agents = Vec::with_capacity(40);
    for i in 0..40 {
        let room = rooms[i % rooms.len()];
        let agent = state
            .create_agent(
                room,
                &format!("agent-{i}"),
                Provider::Codex,
                "/tmp".into(),
                None,
            )
            .unwrap();
        if i == 0 {
            state.bind_orchestrator(agent, rooms[1]).unwrap();
        }
        agents.push((room, agent));
    }
    // Build archived history by cloning one template request rather than
    // listing every Request field or serializing 50k JSON objects.
    let template_id = state
        .submit_message_from(
            master,
            Draft {
                text: "template".into(),
                files: Vec::new(),
                recipient_ids: [agents[0].1].into(),
            },
            Author::Developer,
            999_000,
        )
        .unwrap()[0];
    state.finish_for_test(template_id, "template reply", 999_500);
    let template = state.requests.remove(&template_id).unwrap();

    let mut history = History::default();
    let mut next_id = 10_000u64;
    for i in 0..archived_requests {
        let (room, agent) = agents[i % agents.len()];
        let prompt_id = PromptId(next_id);
        next_id += 1;
        let req_id = RequestId(next_id);
        next_id += 1;
        let mut request = template.clone();
        request.id = req_id;
        request.room_id = room;
        request.agent_id = agent;
        request.prompt.id = prompt_id;
        request.prompt.text = format!("archived prompt {i}");
        request.prompt.recipient_ids = [agent].into();
        request.prompt.submitted_at_ms = 1_000_000 + i as u64;
        request.completed_at_ms = Some(1_000_500 + i as u64);
        if let Some(reply) = request.completed_reply.as_mut() {
            reply.group = Some(req_id);
            reply.content.callback_id = format!("cb-{i}");
            reply.content.text = format!("archived reply {i}");
            reply.content.received_at_ms = 1_000_500 + i as u64;
        }
        history.insert(Archived::Request(Box::new(request)));
    }
    let mut notice_template = template.prompt.clone();
    notice_template.recipient_ids = AgentRecipients::default();
    for i in 0..archived_notices {
        let (room, agent) = agents[i % agents.len()];
        let prompt_id = PromptId(next_id);
        next_id += 1;
        let mut prompt = notice_template.clone();
        prompt.id = prompt_id;
        prompt.author = Author::Agent(agent);
        prompt.text = format!("archived notice {i}");
        prompt.submitted_at_ms = 2_000_000 + i as u64;
        history.insert(Archived::Notice {
            room,
            prompt: Box::new(prompt),
        });
    }
    // Advance state.next_id past archived records so new live ids are strictly higher.
    state.next_id = next_id + 100;
    let mut state = state.with_history(Arc::new(history));
    // Add 20 live requests across rooms.
    for i in 0..20u64 {
        let (room, agent) = agents[i as usize % agents.len()];
        let id = state
            .submit_message_from(
                room,
                Draft {
                    text: format!("live request {i}"),
                    files: Vec::new(),
                    recipient_ids: [agent].into(),
                },
                Author::Developer,
                3_000_000 + i,
            )
            .unwrap()[0];
        if i % 2 == 0 {
            state.finish_for_test(id, "live reply", 3_000_100 + i);
        }
    }
    (state, master, agents[0].1)
}

#[test]
fn developer_alerts_and_feishu_are_independent_of_archived_history_size() {
    let run = |reqs: usize, notices: usize| {
        let (base, master, agent) = seeded_state(reqs, notices);
        let mut draft = base.clone();
        draft.set_draft_text(master, "typing").unwrap();
        let mut alert = base.clone();
        alert
            .post_to_developer(
                master,
                agent,
                "[waiting-on-you] approve".into(),
                vec![],
                4_000_000,
            )
            .unwrap();
        let _ = developer_alerts(&base, &alert, false);
        let draft_us = measure_us(|| {
            for _ in 0..20 {
                assert!(developer_alerts(&base, &draft, false).is_empty());
            }
        });
        let alert_us = measure_us(|| {
            for _ in 0..20 {
                assert_eq!(developer_alerts(&base, &alert, false).len(), 1);
            }
        });
        (base, draft, alert, draft_us, alert_us)
    };
    let (_, _, _, _, small_alert_us) = run(500, 100);
    let (large, large_draft, large_alert, large_draft_us, large_alert_us) = run(50_000, 10_000);

    let mut feishu_no_change = large_draft.clone();
    let feishu_no_change_us = measure_us(|| {
        assert!(!feishu_no_change.prepare_feishu_alerts(&large, "sess", "ou_dev", 4_000_000));
        assert!(!feishu_no_change.resolve_parked_feishu().unwrap());
    });
    let mut feishu_with_alert = large_alert.clone();
    let feishu_alert_us = measure_us(|| {
        assert!(feishu_with_alert.prepare_feishu_alerts(&large, "sess", "ou_dev", 4_000_000));
    });
    let mut route_state = large.clone();
    let waited = BTreeSet::new();
    let route_us = measure_us(|| {
        let _ = route_state
            .route_worker_replies(4_000_000, &waited)
            .unwrap();
    });

    assert!((large_draft_us as f64 / 20_000.0) < 5.0);
    assert!((large_alert_us as f64 / 20_000.0) < 10.0);
    assert!(feishu_no_change_us < Duration::from_millis(10).as_micros() as u64);
    assert!(feishu_alert_us < Duration::from_millis(15).as_micros() as u64);
    assert!(route_us < Duration::from_millis(20).as_micros() as u64);
    assert!((large_alert_us.max(500) as f64) / (small_alert_us.max(500) as f64) < 3.0);
    let _ = Instant::now();
}
