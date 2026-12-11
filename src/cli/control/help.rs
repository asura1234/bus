//! Help metadata for the control grammar. Command and flag inventories come from Clap.
use crate::messaging::coordinator::{Tier, METHODS};
use clap::{Arg, Command};
#[path = "help_details.rs"]
mod details;

pub(super) fn decorate(command: Command, path: &str, dev: bool) -> Command {
    let hidden = path == "ui"
        || METHODS
            .iter()
            .any(|spec| spec.command == path && spec.tier == Tier::Dev);
    let (about, example) = description(path);
    let command = command
        .hide(hidden && !dev)
        .about(about)
        .long_about(format!(
            "{about}\n\n{}\n\n{}",
            details::command(path),
            details::CONTROL
        ))
        .after_help(example);
    let args: Vec<_> = command
        .get_arguments()
        .map(|arg| arg.get_id().as_str().to_owned())
        .collect();
    let command = args.into_iter().fold(command, |cmd, id| {
        cmd.mut_arg(&id, |arg| {
            let arg = if id == "error-orchestrator" {
                arg.hide(!dev)
            } else {
                arg
            };
            let help = match (path, id.as_str()) {
                ("send", "as") => "Author agent name or ID, or bot name for an ordinary send",
                _ => argument_help(&id),
            };
            match details::default_value(path, &id, &arg) {
                Some(default) => arg.help(format!("{help} [{default}]")),
                None => arg.help(help),
            }
        })
    });
    command.mut_subcommands(|child| {
        let child_path = if path.is_empty() {
            child.get_name().to_owned()
        } else {
            format!("{path} {}", child.get_name())
        };
        decorate(child, &child_path, dev)
    })
}

fn argument_help(id: &str) -> &'static str {
    match id {
        "request-id" => "Use this request identity for retries and the JSON response",
        "instance" => "Absolute Bus session root or registry base to inspect for the saved reply mapping",
        "app-id" => "Expected Feishu application ID for the trusted bridge sink",
        "room" => "Room name or ID (master selects MASTER)",
        "agent" => "Agent name or ID",
        "name" => "Identity name",
        "json" => "Return the JSON control response (also the default)",
        "provider" => "Provider used to launch the agent",
        "pwd" => "Project working directory for the agent",
        "args" => "Additional provider launch arguments as one string",
        "consent-hooks" => "Approve installing or updating provider hooks in the project",
        "orchestrates" => "Work room this MASTER agent will orchestrate",
        "system-prompt" => "Replace the orchestrator system prompt with this text",
        "system-prompt-file" => "Read the replacement orchestrator system prompt from a file",
        "source" => "Read the visible viewport or recent terminal history",
        "lines" => "Positive line count required for a recent terminal read",
        "limit" => "Read at most this many newest history messages (positive integer)",
        "before" => "Read messages older than this message ID; requires --limit",
        "pane" => "Treat the target as a terminal or pane ID, including plain shells",
        "cells" => "Include the full styled cell grid in the observation",
        "terminal-id" => "Send only to this terminal identity, as returned by agent observe",
        "select" => "Move to the complete option label, observe its focus, then press Enter",
        "key" => "Press a key or chord (repeatable): 2, y, enter, pageup, ctrl+c",
        "submit" => "Press Enter after the requested text and keys",
        "text" => "Message, answer, or follow-up text as one argument",
        "as" => "Author agent name or ID for attribution and conversation context",
        "to" => "Comma-separated agent selectors, all, orchestrator, or you (human)",
        "file" => "Attach a file by path; repeat for multiple files",
        "queue" => "Queue delivery until the selected agents are idle (alias for --mode queue)",
        "mode" => "Delivery: interrupt ends the recipient's running turn now and runs this message next; steer joins the running turn when eligible; queue waits for the next turn. Developer sends always interrupt; orchestrator messages default to steer-or-queue",
        "async" => "Wait without an overall deadline for agent replies or settlement",
        "message" => "Message ID returned by send",
        "reply-to" => {
            "Answer this message and complete only your recipient request, without ending your turn. No requester turn is queued; use a fresh normal send if the requester must act. Excludes --room, --to, --queue, --mode, --async and --file. Run in the foreground and check ok:true and stage:\"replied\" before claiming delivery; if it fails, check the existing answer with bus message status N before resending"
        }
        "request" => "Request ID returned by message status",
        "timeout" => "Wait deadline in seconds, from 1 through 600",
        "confirm" => "Explicitly approve this setup, recovery, or destructive operation",
        "on" => "Enable the setting",
        "off" => "Disable the setting",
        "error-orchestrator" => "Dev-only: current MASTER orchestrator name, or off",
        "sound" => "Sound name (use sounds to list installed choices)",
        _ => "Command argument",
    }
}

fn description(path: &str) -> (&'static str, &'static str) {
    match path {
        "" => ("Coordinate coding agents in terminal rooms", "Example: bus agent list"),
        "state" => ("Inspect rooms, agents, bots, and current activity", "Example: bus state"),
        "feishu" => ("Accept authenticated replies from the optional Feishu bridge", "Example: bus feishu ingest --help"),
        "feishu ingest" => ("Durably ingest one bridge message from JSON stdin", "Example: bus feishu ingest --instance /absolute/bus-root --app-id cli_example"),
        "quit" => ("Quit the running Bus", "Example: bus --dev quit"),
        "settings" => ("Inspect shared settings or choose a setting to update", "Example: bus settings"),
        "settings feishu-notifications" => ("Turn Feishu developer notifications on or off", "Example: bus settings feishu-notifications --on"),
        "settings color-blind" => ("Set color blind mode", "Example: bus --dev settings color-blind --on"),
        "settings room-sound" => ("Set the All rooms sound", "Example: bus --dev settings room-sound --on --sound Glass"),
        "diagnostics" => ("Inspect internal session diagnostics", "Example: bus --dev diagnostics"),
        "sounds" => ("List installed notification sounds", "Example: bus --dev sounds"),
        "ui" => ("Inspect the developer UI", "Example: bus --dev ui hits"),
        "ui hits" => ("Read TUI hit regions", "Example: bus --dev ui hits"),
        "ui hold-acks" => ("Hold asynchronous UI acknowledgements", "Example: bus --dev ui hold-acks"),
        "ui release-acks" => ("Release held UI acknowledgements", "Example: bus --dev ui release-acks"),
        "room" => ("Create and manage rooms", "Example: bus room create feature-work"),
        "room create" => ("Create a work room", "Example: bus room create feature-work\n         bus room create release-check --request-id release-check-room-v1"),
        "room focus" => ("Focus a room in the UI", "Example: bus --dev room focus feature-work"),
        "room seen" => ("Mark a room as seen", "Example: bus --dev room seen feature-work"),
        "room sound" => ("Set a room notification sound", "Example: bus --dev room sound feature-work --on --sound Glass"),
        "room rename" => ("Rename a work room", "Example: bus room rename feature-work implementation"),
        "room delete" => ("Delete a room and its orchestrator", "Example: bus room delete feature-work --confirm"),
        "agent" => ("Launch, inspect, and manage agents", "Example: bus agent list"),
        "bot" => ("Manage sender-only bot identities", "Example: bus bot list"),
        "bot add" => ("Register a named bot", "Example: bus bot add --room feature-work --name notifications"),
        "bot list" => ("List bot names and room memberships", "Example: bus bot list --json"),
        "bot delete" => ("Remove a bot identity", "Example: bus bot delete notifications"),
        "agent add" => ("Launch a named agent in a room", "Example: bus agent add --room feature-work --name worker --provider codex --pwd /path/to/project"),
        "agent list" => ("List current agent names, IDs, and rooms", "Example: bus agent list --room feature-work"),
        "agent read" => ("Read an agent's terminal", "Example: bus agent read worker --source recent --lines 80\n         bus agent read worker --source visible"),
        "agent observe" => ("Read any agent or shell prompt", "Example: bus agent observe worker\n         bus agent observe w1:p2 --pane\n         bus agent observe worker --cells\nReturns viewport text, focus, dimensions, cursor, pane and terminal identity. Add --cells for the full styled grid. No dialog parser or agent state is required."),
        "agent press" => ("Answer any terminal prompt with selection, keys, or text", "Example: bus agent press worker --select 'Continue with current version'\n         bus agent press worker --key 2\n         bus agent press worker --text 'A typed answer' --submit\n         bus agent press w1:p2 --pane --key n\n         bus agent press w1:p2 --pane --key q\n--select navigates and confirms the complete visible row label. --text types without Enter; --submit appends Enter. --key accepts numbers, letters, navigation and control chords. Use --pane for shell questions, including oh-my-zsh updates, and pagers. The result includes keys sent and the observed screen; inspect a pending or uncertain result before sending again."),
        "agent focus" => ("Focus an agent's terminal", "Example: bus --dev agent focus worker"),
        "agent clear" => ("Start a fresh provider context in an idle agent", "Example: bus agent clear worker"),
        "agent resume" => ("Resume suspended agents in a room", "Example: bus agent resume --room feature-work"),
        "agent interrupt" => ("Stop a running turn and optionally send a follow-up", "Example: bus agent interrupt worker --as coordinator"),
        "agent details" => ("Set agent terminal details visibility", "Example: bus --dev agent details worker --on"),
        "agent rename" => ("Rename an agent", "Example: bus agent rename worker implementer"),
        "agent setup-confirm" => ("Record project hook consent for an agent", "Example: bus agent setup-confirm worker --confirm"),
        "agent delete" => ("Delete an agent and close its terminal", "Example: bus agent delete worker --confirm"),
        "send" => ("Send a message or complete a request with a correlated reply", "Example: bus send --room feature-work --to worker --text 'Inspect the change'\n         bus send --reply-to 123 --as worker --text 'Inspection complete'"),
        "message" => ("Inspect delivery or acknowledge a reply", "Example: bus message status 123"),
        "message status" => ("Read message delivery status and replies", "Example: bus message status 123"),
        "message seen" => ("Acknowledge a reply after reading its output", "Example: bus message seen 456 --as coordinator"),
        "request" => ("Close a stuck request without replaying it", "Example: bus request recover 456 --confirm"),
        "request recover" => ("Close a stuck request without replaying it", "Example: bus request recover 456 --confirm"),
        "wait" => ("Wait for a message to finish or require attention", "Example: bus wait --message 123 --timeout 60\n         bus wait --message 123 --async"),
        "history" => ("Read room messages and delivery history", "Example: bus history --room feature-work\n         bus history --room feature-work --limit 100"),
        _ => ("Bus command", "Example: bus --help"),
    }
}

fn run_flags() -> [Arg; 2] {
    [
        Arg::new("dev")
            .long("dev")
            .action(clap::ArgAction::SetTrue)
            .help("Enable developer tools and developer logs [default: false]"),
        Arg::new("yolo")
            .long("yolo")
            .action(clap::ArgAction::SetTrue)
            .help("Bypass provider permission prompts for this run [default: false]"),
    ]
}

fn lifecycle_commands() -> [Command; 3] {
    [
        Command::new("sessions")
            .about("List saved sessions")
            .long_about(details::SESSIONS)
            .args(run_flags())
            .after_help("Example: bus sessions"),
        Command::new("resume")
            .about("Resume a saved session")
            .long_about(details::RESUME)
            .args(run_flags())
            .group(
                clap::ArgGroup::new("target")
                    .args(["session-id", "last"])
                    .required(true),
            )
            .arg(Arg::new("session-id").help("Saved session ID [required unless --last]"))
            .arg(
                Arg::new("last")
                    .long("last")
                    .action(clap::ArgAction::SetTrue)
                    .help("Resume the last opened session [default: false]"),
            )
            .after_help("Example: bus resume --last"),
        Command::new("stop")
            .about("Stop the session server and close its panes")
            .long_about(details::STOP)
            .args(run_flags())
            .after_help("Example: bus stop"),
    ]
}

fn restart_command() -> Command {
    Command::new("restart")
        .about("Save, quit and relaunch the whole Bus on another binary")
        .long_about(details::RESTART)
        .arg(
            Arg::new("dev")
                .long("dev")
                .action(clap::ArgAction::SetTrue)
                .help("Required to run this command. Does not change the session's recorded --dev mode"),
        )
        .arg(
            Arg::new("yolo")
                .long("yolo")
                .action(clap::ArgAction::SetTrue)
                .help("Turn --yolo on for the relaunched Bus. Omit to keep the running server's --yolo setting"),
        )
        .arg(
            Arg::new("binary")
                .long("binary")
                .value_name("PATH")
                .help("Bus binary to relaunch. Omit to build the checkout that owns this executable"),
        )
        .arg(
            Arg::new("clear-data")
                .long("clear-data")
                .action(clap::ArgAction::SetTrue)
                .help("Drop settled requests, replies and every launch attempt before saving and quitting"),
        )
        .arg(
            Arg::new("confirm")
                .long("confirm")
                .action(clap::ArgAction::SetTrue)
                .help("Confirm saving, quitting and relaunching the whole Bus"),
        )
        .arg(
            Arg::new("as")
                .long("as")
                .value_name("WHO")
                .help("Agent id recorded as who restarted Bus"),
        )
        .after_help("Example: bus --dev restart --confirm\n         bus --dev restart --clear-data --confirm\n         bus --dev restart --binary /path/to/bus --confirm --as 569")
}

pub(crate) fn command_tree(dev: bool) -> Command {
    let control = super::parse::cli();
    let request_id = control
        .get_arguments()
        .find(|arg| arg.get_id() == "request-id")
        .expect("control request identity")
        .clone();
    let command = Command::new("bus")
        .bin_name("bus")
        .no_binary_name(true)
        .disable_help_subcommand(true)
        .subcommands(
            control
                .get_subcommands()
                .cloned()
                .map(|child| child.arg(request_id.clone())),
        );
    let command = decorate(command, "", dev)
        .subcommand_required(false)
        .args(run_flags())
        .arg(
            Arg::new("paths")
                .long("paths")
                .action(clap::ArgAction::SetTrue)
                .help("Print data and log paths without starting Bus [default: false]"),
        )
        .subcommands(lifecycle_commands())
        .subcommand(
            Command::new("perf")
                .about("Summarize recorded performance; reads files only")
                .long_about(details::PERF)
                .subcommand(
                    Command::new("summary")
                        .about("1-screen performance triage: keystroke SLA, top timers, threads, and hints")
                        .long_about("Print a concise 1-screen triage report from perf/*.jsonl: build profile and host load, interactive keystroke-to-render percentiles and stage split, top timers by ms/s budget, top thread groups, stalls, and auto-diagnosis hints. Reads files only; defaults to the last 15 minutes.")
                        .arg(
                            Arg::new("since")
                                .long("since")
                                .help("Look back this duration, e.g. 15m or 2h; default 15m"),
                        )
                        .arg(
                            Arg::new("all")
                                .long("all")
                                .conflicts_with("since")
                                .action(clap::ArgAction::SetTrue)
                                .help("Read all recorded performance history [default: false]"),
                        )
                        .after_help("Example: bus perf summary --since 15m"),
                )
                .subcommand(
                    Command::new("input")
                        .about("Inspect worst slow_input (>=50ms) keystroke-to-render events")
                        .long_about("List the worst slow_input (>=50 ms) keystroke-to-render events from perf/client.jsonl with queue, handle, compose, present, and output timings plus causal attribution. Reads files only; defaults to the last 15 minutes.")
                        .arg(
                            Arg::new("since")
                                .long("since")
                                .help("Look back this duration, e.g. 15m or 2h; default 15m"),
                        )
                        .arg(
                            Arg::new("all")
                                .long("all")
                                .conflicts_with("since")
                                .action(clap::ArgAction::SetTrue)
                                .help("Read all recorded performance history [default: false]"),
                        )
                        .after_help("Example: bus perf input --since 15m"),
                )
                .subcommand(
                    Command::new("stalls")
                        .about("Group stalls by (role, loop, stage) and extract top bus:: stack frames")
                        .long_about("Group recorded loop stalls by (role, loop, stage) with count, p50, p95, and max duration, and extract the top bus:: call frames from any captured stall-*.txt stack dumps. Reads files only; defaults to the last 30 minutes.")
                        .arg(
                            Arg::new("since")
                                .long("since")
                                .help("Look back this duration, e.g. 30m or 2h; default 30m"),
                        )
                        .arg(
                            Arg::new("all")
                                .long("all")
                                .conflicts_with("since")
                                .action(clap::ArgAction::SetTrue)
                                .help("Read all recorded performance history [default: false]"),
                        )
                        .after_help("Example: bus perf stalls --since 30m"),
                )
                .arg(
                    Arg::new("since")
                        .long("since")
                        .help("Look back this duration, e.g. 30m or 2h; default 30m"),
                )
                .arg(
                    Arg::new("all")
                        .long("all")
                        .conflicts_with("since")
                        .action(clap::ArgAction::SetTrue)
                        .help("Read all recorded performance history [default: false]"),
                )
                .after_help("Example: bus perf summary --since 15m\n         bus perf input --since 15m\n         bus perf stalls --since 30m"),
        );
    if dev {
        command.subcommand(restart_command()).subcommand(
            Command::new("dashboard")
                .about("Serve local-hour delivery reliability on a random loopback port")
                .long_about("Read the selected session's persisted requests, journal and history. Prints a random http://127.0.0.1:PORT/ URL and serves an auto-refreshing page that leads with delivery: delivered ÷ attempted for the whole session and for each provider and room, plus pending (with the oldest age) and delivery failures split into Bus-caused and external. A delivered message with no reply counts as delivered. Bus reliability is a note under delivery: of conclusive deliveries, how many succeeded, or an em dash when there is no conclusive outcome. Provider and room rows include p50, p90 and p99 delay from send accepted until the agent turn takes the message, plus the sample count, in human units. The headline shows that delivery percentage beside the mean of that delay. Pending and failed share one card. The hourly graph stays and the hourly table does not. An empty group is an em dash, not zero. There is no separate latency page. Reset stats stores one session baseline and counts only later events. It does not change messages, replies or history. Other routes do not write session state. Read failures go to dashboard.log in the session logs directory. Stop with Ctrl+C.")
                .subcommand(
                    Command::new("reset")
                        .about("Count dashboard metrics only after this moment")
                        .long_about("Record one session baseline timestamp. Messaging, Agent and Errors then count only events after it. Messages, replies and history stay. The baseline survives restarts. A second reset moves it forward.")
                        .arg(
                            Arg::new("confirm")
                                .long("confirm")
                                .action(clap::ArgAction::SetTrue)
                                .help("Confirm the stats window reset"),
                        )
                        .after_help("Example: bus --dev dashboard reset --confirm"),
                )
                .after_help("Example: bus --dev dashboard\n         bus --dev dashboard reset --confirm"),
        )
    } else {
        command
    }
}

pub(crate) fn help_for(command: Command, args: &[String]) -> Option<String> {
    let error = command.try_get_matches_from(args).err()?;
    matches!(
        error.kind(),
        clap::error::ErrorKind::DisplayHelp
            | clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    )
    .then(|| error.to_string())
}

pub(crate) fn overview(dev: bool) -> String {
    fn collect(command: &Command, path: &str, output: &mut String) {
        for child in command
            .get_subcommands()
            .filter(|child| !child.is_hide_set())
        {
            let path = if path.is_empty() {
                child.get_name().to_owned()
            } else {
                format!("{path} {}", child.get_name())
            };
            output.push_str(&format!(
                "  {path} — {}\n",
                child.get_about().map_or(String::new(), ToString::to_string)
            ));
            collect(child, &path, output);
        }
    }
    let mut output = String::from("Commands (use bus <command> --help for usage and flags):\n");
    collect(&command_tree(dev), "", &mut output);
    output
}
