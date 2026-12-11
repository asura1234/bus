//! Messaging-free argv, shell-quoting, pane-geometry, and PTY launch helpers
//! for deferred agent resume.
use std::time::Instant;

use ratatui::layout::Rect;

use crate::agents::resume::catalog::AgentResumePlan;

pub(super) fn managed_resume_label(
    kind: crate::agents::AgentKind,
    argv: Option<&[String]>,
) -> &'static str {
    // The Claude process has a shared native kind. The recorded launch argv
    // distinguishes the wrapper until the room and callback owner are verified.
    if kind == crate::agents::AgentKind::Claude {
        let executable = argv
            .and_then(|argv| argv.first())
            .and_then(|command| std::path::Path::new(command).file_name());
        for provider in [
            crate::agents::providers::ProviderKind::ClaudeDs,
            crate::agents::providers::ProviderKind::ClaudeArgon,
            crate::agents::providers::ProviderKind::ClaudeGpt,
        ] {
            if executable.is_some_and(|name| name == provider.executable()) {
                return provider.label();
            }
        }
    }
    crate::agents::agent_label(kind)
}

pub(super) fn queue_resumed_agent_launch(
    terminal: Option<&mut crate::terminal::TerminalState>,
    runtime: &crate::terminal::TerminalRuntime,
    launch_env: &crate::terminal::runtime::PaneLaunchEnv,
    argv: &[String],
    gateway_url: Option<&str>,
) -> std::io::Result<()> {
    #[cfg(unix)]
    super::super::native_input::bind(runtime, launch_env);
    #[cfg(not(unix))]
    let _ = launch_env;
    if let Some(terminal) = terminal {
        guard_resumed_agent_launch(terminal, runtime);
    }
    #[cfg(unix)]
    let argv = &runtime.launch_shared_codex(argv.to_vec())?;
    runtime.queue_shell_command_with_env(
        argv,
        super::super::agents::DEFAULT_AGENT_START_TIMEOUT,
        gateway_url.map(|url| (crate::agents::providers::launch::ARGON_BASE_URL, url)),
    )
}

fn guard_resumed_agent_launch(
    terminal: &mut crate::terminal::TerminalState,
    runtime: &crate::terminal::TerminalRuntime,
) {
    let (Some(name), Some(kind)) = (terminal.agent_name.clone(), terminal.managed_agent_kind())
    else {
        return;
    };
    // The restored Idle label describes the old process. Require fresh
    // detection and the same readiness guard as AgentStart.
    let now = Instant::now();
    terminal.set_detected_state_with_screen_signals_at(
        None,
        crate::agents::AgentState::Unknown,
        false,
        false,
        None,
        now,
    );
    terminal.bind_managed_launch_pending(runtime.managed_launch_pending_signal());
    terminal.begin_managed_agent(
        name,
        kind,
        now,
        super::super::agents::AGENT_START_SETTLE_DELAY,
        super::super::agents::DEFAULT_AGENT_START_TIMEOUT,
    );
}

pub(super) fn derived_pending_agent_resume_pane_infos(
    tab: &crate::server::workspaces::Tab,
    terminal_area: Rect,
    pane_borders: crate::utils::config::PaneBordersConfig,
    pane_gaps: bool,
    pane_outer_borders: bool,
) -> Vec<crate::server::workspaces::layout::PaneInfo> {
    crate::server::rendering::surface::apply_pane_chrome(
        tab.layout.panes(terminal_area),
        pane_borders,
        pane_gaps,
        pane_outer_borders,
    )
    .into_iter()
    .map(|mut info| {
        let pane_inner =
            crate::server::rendering::surface::pane_inner_rect(info.rect, info.borders);
        info.inner_rect = stable_terminal_inner_rect(pane_inner);
        info
    })
    .collect()
}

fn stable_terminal_inner_rect(pane_inner: Rect) -> Rect {
    if pane_inner.width <= 4 {
        return pane_inner;
    }

    Rect::new(
        pane_inner.x,
        pane_inner.y,
        pane_inner.width.saturating_sub(1),
        pane_inner.height,
    )
}

pub(super) fn resume_launch_inputs(
    plan: &AgentResumePlan,
    extra_args: Vec<String>,
    mut env: Vec<(String, String)>,
) -> (Vec<String>, Vec<(String, String)>) {
    use crate::agents::providers::launch;
    let mut argv = plan.argv.clone();
    if let Some(provider) = launch::native_provider(&plan.agent) {
        // Runtime safety is independent of room capture ownership. Keep the
        // executable outside argument insertion around a literal `--` tail.
        let mut args = argv.split_off(1);
        launch::extend_generated_args(provider, &mut args, extra_args);
        launch::extend_generated_args(provider, &mut args, launch::runtime_args(provider));
        argv.extend(args);
        let mut defaults = launch::runtime_env(provider);
        defaults.extend(env);
        env = defaults;
    } else {
        argv.extend(extra_args);
    }
    (argv, env)
}

pub(super) fn resume_argv(
    plan: &AgentResumePlan,
    extra_args: &[String],
    extra_env: &[(String, String)],
) -> Result<Vec<String>, String> {
    let mut argv = plan.argv.clone();
    if matches!(plan.agent.as_str(), "grok" | "kimi") && !extra_env.is_empty() {
        if argv.first().map(String::as_str) != Some(plan.agent.as_str()) {
            return Err("Provider resume plan has an unexpected executable".into());
        }
        let env = extra_env.iter().cloned().collect();
        argv[0] = crate::agents::providers::launch::selected_executable(
            if plan.agent == "grok" {
                crate::agents::providers::ProviderKind::Grok
            } else {
                crate::agents::providers::ProviderKind::Kimi
            },
            &env,
        )?
        .ok_or("Provider resume has no selected executable")?;
    }
    argv.extend(extra_args.iter().cloned());
    if plan.agent == "grok" && !extra_env.is_empty() {
        let home = env_value(extra_env, "GROK_HOME").ok_or("Grok resume has no validated home")?;
        argv = crate::agents::providers::grok::launch::bind_home(argv, std::path::Path::new(home))?;
    }
    if plan.agent == "kimi" && !extra_env.is_empty() {
        let home =
            env_value(extra_env, "KIMI_CODE_HOME").ok_or("Kimi resume has no private home")?;
        argv = crate::agents::providers::kimi::launch::bind_home(argv, std::path::Path::new(home))?;
    }
    Ok(argv)
}

pub(super) fn shell_command_from_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|part| shell_quote(part))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    if value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'_' | b'-' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'='
            )
    }) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn env_value<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}
