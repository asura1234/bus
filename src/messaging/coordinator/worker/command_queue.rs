//! Bounded ordering of coordinator commands and native-delivery barriers.
use super::{control_dispatch, interrupts_delivery, mpsc, BusCommand};
use std::{collections::VecDeque, time::Duration};

/// How many commands may run ahead of a waiting status poll before it runs:
/// interactive calls skip the poll backlog, and polls still progress.
pub(super) const STATUS_POLL_OVERTAKES: usize = 4;

/// A control read that has waited this long can run ahead of queued UI work.
/// A typing burst queues one draft update per keystroke, and the read's
/// caller gives up after 15 s.
pub(super) const STATUS_POLL_MAX_WAIT: Duration = Duration::from_secs(3);

fn is_status_poll(command: &BusCommand) -> bool {
    matches!(command, BusCommand::Control(call) if call.request.method == "message.status")
}

/// Mutations and shutdown keep their order: a read never jumps past one.
fn keeps_its_place(command: &BusCommand) -> bool {
    match command {
        BusCommand::Shutdown => true,
        BusCommand::Control(call) => control_dispatch::is_mutation(&call.request.method),
        _ => false,
    }
}

/// Honor the status-poll overtake budget, then find the first aged read.
/// A control mutation or shutdown ahead of a read keeps its place.
fn due_control_read(pending: &VecDeque<(u64, BusCommand)>, overtakes: usize) -> Option<usize> {
    let before_barrier = || {
        pending
            .iter()
            .take_while(|(_, command)| !keeps_its_place(command))
    };
    if overtakes >= STATUS_POLL_OVERTAKES {
        if let Some(index) = before_barrier().position(|(_, command)| is_status_poll(command)) {
            return Some(index);
        }
    }
    before_barrier().position(|(_, command)| {
        matches!(command, BusCommand::Control(call)
            if call.queued_for().is_some_and(|waited| waited >= STATUS_POLL_MAX_WAIT))
    })
}

/// Serve a due read first. Otherwise preserve queue order among interactive
/// commands, skipping follower status polls within their overtake budget.
/// Shutdown waits for earlier polls.
pub(super) fn next_command(
    commands: &mpsc::Receiver<(u64, BusCommand)>,
    pending: &mut VecDeque<(u64, BusCommand)>,
    overtakes: &mut usize,
) -> Option<(u64, BusCommand)> {
    for _ in 0..super::super::COMMAND_QUEUE_CAPACITY {
        match commands.try_recv() {
            Ok(command) => pending.push_back(command),
            Err(_) => break,
        }
    }
    let next = due_control_read(pending, *overtakes).or_else(|| {
        pending
            .iter()
            .position(|(_, command)| !is_status_poll(command))
            .filter(|&index| !matches!(pending[index].1, BusCommand::Shutdown))
    });
    let chosen = match next {
        Some(index) => pending.remove(index),
        None => pending.pop_front(),
    };
    // Every command served ahead of a waiting poll counts toward its budget,
    // developer UI commands included: a deep UI backlog otherwise starves the
    // poll for as long as the loop takes to drain it.
    match &chosen {
        Some((_, command)) if is_status_poll(command) => *overtakes = 0,
        Some(_) if pending.iter().any(|(_, command)| is_status_poll(command)) => {
            *overtakes += 1;
        }
        _ => *overtakes = 0,
    }
    chosen
}

/// Reads are answered after this tick, without suppressing its delivery. A
/// mutation still returns to command dispatch first, in FIFO order. Bound the
/// drain by the input channel's capacity so a read flood cannot trap this loop.
pub(super) fn collect_delivery_commands(
    commands: &mpsc::Receiver<(u64, BusCommand)>,
    pending: &mut VecDeque<(u64, BusCommand)>,
) -> bool {
    if pending
        .iter()
        .any(|(_, command)| interrupts_delivery(command))
    {
        return false;
    }
    for _ in 0..super::super::COMMAND_QUEUE_CAPACITY {
        match commands.try_recv() {
            Ok(command) => {
                let barrier = interrupts_delivery(&command.1);
                pending.push_back(command);
                if barrier {
                    return false;
                }
            }
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => return false,
        }
    }
    true
}
