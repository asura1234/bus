//! Process invocation grammar and local session selection.
use crate::messaging::storage::sessions::ResumeTarget;

pub(super) const USAGE: &str = "Usage: bus [--dev] [--yolo] [--paths | --help]\n       bus sessions\n       bus [--dev] resume <session-id> [--yolo]\n       bus [--dev] resume --last [--yolo]\n       bus stop\n       bus perf [summary | input | stalls] [--since <minutes>m|<hours>h | --all]";

const RESTART_USAGE: &str =
    "Usage: bus --dev [--yolo] restart [--binary <path>] [--clear-data] --confirm [--as <who>]";

pub(super) const DEV_RESTART_REQUIRED: &str = "dev tool: run `bus --dev restart --confirm`";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RestartRequest {
    pub(super) binary: Option<String>,
    pub(super) confirm: bool,
    pub(super) clear_data: bool,
    pub(super) as_who: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Action {
    Run,
    Sessions,
    Dashboard,
    ResetDashboard {
        confirm: bool,
    },
    Resume(ResumeTarget),
    Stop,
    Restart(RestartRequest),
    Paths,
    Help,
    Control(Vec<String>),
    /// `bus --dev tui ...`: the TUI driver, in the dev variant only.
    Tui(Vec<String>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Invocation {
    pub(super) dev: bool,
    pub(super) yolo: bool,
    pub(super) action: Action,
}

pub(super) fn parse_invocation(args: &[String]) -> Result<Invocation, String> {
    let mut dev = false;
    let mut yolo = false;
    let mut action = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dev" if !dev => {
                dev = true;
                index += 1;
            }
            "--yolo" if !yolo => {
                yolo = true;
                index += 1;
            }
            "--paths" if action.is_none() => {
                action = Some(Action::Paths);
                index += 1;
            }
            "--help" | "-h" if action.is_none() => {
                action = Some(Action::Help);
                index += 1;
            }
            "dashboard" if action.is_none() => {
                if !dev {
                    return Err("dev tool: run `bus --dev dashboard`".into());
                }
                index += 1;
                action = Some(parse_dashboard(args, &mut index)?);
            }
            "sessions" if action.is_none() => {
                action = Some(Action::Sessions);
                index += 1;
            }
            "stop" if action.is_none() => {
                action = Some(Action::Stop);
                index += 1;
            }
            "restart" if action.is_none() => {
                let rest = &args[index + 1..];
                if !dev && !rest.iter().any(|arg| arg == "--dev") {
                    return Err(DEV_RESTART_REQUIRED.to_owned());
                }
                index += 1;
                action = Some(Action::Restart(parse_restart(
                    args, &mut index, &mut dev, &mut yolo,
                )?));
            }
            "resume" if action.is_none() => {
                index += 1;
                let mut target = None;
                while index < args.len() {
                    match args[index].as_str() {
                        "--dev" if !dev => dev = true,
                        "--yolo" if !yolo => yolo = true,
                        "--last" if target.is_none() => target = Some(ResumeTarget::Last),
                        value if target.is_none() && !value.starts_with('-') => {
                            target = Some(ResumeTarget::Id(value.to_owned()));
                        }
                        _ => return Err(USAGE.to_owned()),
                    }
                    index += 1;
                }
                action = Some(Action::Resume(target.ok_or_else(|| USAGE.to_owned())?));
            }
            "tui" if action.is_none() => {
                action = Some(Action::Tui(args[index + 1..].to_vec()));
                break;
            }
            value if action.is_none() && !value.starts_with('-') => {
                action = Some(Action::Control(args[index..].to_vec()));
                break;
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    Ok(Invocation {
        dev,
        yolo,
        action: action.unwrap_or(Action::Run),
    })
}

const DASHBOARD_RESET_USAGE: &str = "Usage: bus --dev dashboard [reset --confirm]";

fn parse_dashboard(args: &[String], index: &mut usize) -> Result<Action, String> {
    if args.get(*index).map(String::as_str) != Some("reset") {
        if *index < args.len() {
            return Err(DASHBOARD_RESET_USAGE.to_owned());
        }
        return Ok(Action::Dashboard);
    }
    *index += 1;
    let mut confirm = false;
    while *index < args.len() {
        match args[*index].as_str() {
            "--confirm" if !confirm => confirm = true,
            _ => return Err(DASHBOARD_RESET_USAGE.to_owned()),
        }
        *index += 1;
    }
    Ok(Action::ResetDashboard { confirm })
}

fn parse_restart(
    args: &[String],
    index: &mut usize,
    dev: &mut bool,
    yolo: &mut bool,
) -> Result<RestartRequest, String> {
    let mut binary = None;
    let mut confirm = false;
    let mut clear_data = false;
    let mut as_who = None;
    while *index < args.len() {
        let arg = args[*index].as_str();
        match arg {
            "--dev" if !*dev => *dev = true,
            "--yolo" if !*yolo => *yolo = true,
            "--confirm" => confirm = true,
            "--clear-data" => clear_data = true,
            "--binary" => {
                *index += 1;
                let Some(value) = args.get(*index) else {
                    return Err(RESTART_USAGE.to_owned());
                };
                if binary.replace(value.clone()).is_some() {
                    return Err(RESTART_USAGE.to_owned());
                }
            }
            "--as" => {
                *index += 1;
                let Some(value) = args.get(*index) else {
                    return Err(RESTART_USAGE.to_owned());
                };
                if as_who.replace(value.clone()).is_some() {
                    return Err(RESTART_USAGE.to_owned());
                }
            }
            value if let Some(path) = value.strip_prefix("--binary=") => {
                if path.is_empty() || binary.replace(path.to_owned()).is_some() {
                    return Err(RESTART_USAGE.to_owned());
                }
            }
            value if let Some(who) = value.strip_prefix("--as=") => {
                if who.is_empty() || as_who.replace(who.to_owned()).is_some() {
                    return Err(RESTART_USAGE.to_owned());
                }
            }
            _ => return Err(RESTART_USAGE.to_owned()),
        }
        *index += 1;
    }
    Ok(RestartRequest {
        binary,
        confirm,
        clear_data,
        as_who,
    })
}
