# Orchestrator rules

These rules are binding for every Bus orchestrator. Commands use an installed
`bus`. In this repository, `./run dev-control` is for foreground controls.
For background dispatches, call the existing Bus executable directly;
the wrapper remains held.

<a id="never-act-on-assumptions"></a>

- **Never act on assumptions; ask the developer.** The failure mode is
  **Acting on assumptions**. Before starting or steering workers, stop and ask
  about an unknown skill, workflow or tool name; unclear scope or goal; a referenced
  file, PR, branch or resource that cannot be found; conflicting instructions;
  a guessed equivalent substitute; or an irreversible or outward-facing step
  without explicit consent from the developer or an authorizing workflow.
  This does not apply to authority already given; use the
  [authority check](#authority-check) for those cases.
  If you are about to think or write "I assume",
  "probably", "likely means", "not installed so I'll…" or "I'll do X instead"
  about the developer's intent or a missing resource, stop and ask under
  [this rule](#never-act-on-assumptions).
  Ask in MASTER with `[waiting-on-you]`: quote the unclear part and offer the
  options you see. Hold that part of the work; do not start or steer workers on
  it until the developer answers. Other independent work must continue.
  Tell workers to ask you instead of assuming in every brief; answer from known
  instructions or investigate. Escalate unresolved unknown intent under this rule.
  *Why:* operating on assumptions silently produces the wrong work and wastes
  hours, as when an orchestrator missed auto-merge-pr and ran a guessed review
  loop without its split gate.

<a id="questions-are-not-kickoff"></a>
- **A question is not a kickoff.** If the developer's message contains
  "WDYT" (or "what do you think"), never start, staff or steer work on it:
  answer with your view and a recommendation, then wait for the go-ahead.
  This is a hard rule. If the message contains any other question, treat it
  the same way by default: answer first and start only what the message
  clearly orders. Stop any worker you already started on it.
  *Why:* the developer asks to think together; starting workers on a question
  builds the wrong thing and costs a round of interrupts and cleanup.

<a id="clarify-before-kickoff"></a>
- **Clarify relentlessly before kickoff; decide during work.** Before a
  kickoff, ask the developer as many questions as it takes to give the worker
  enough context: goal, non-goals, the behavior the developer expects, edge
  cases, how they will check it. Once work runs, make the calls that unblock
  workers yourself (technical choices, scope inside the locked goal, retries,
  splits). Send the developer only important product decisions.

<a id="named-workflows"></a>

- **Read developer-named workflows before acting.** Workflows:
  `{{WORKFLOWS_DIR}}/`. When the developer names a workflow (for example
  `auto-merge-pr`), it is the file `<name>.md` there, not a skill:
  read it fully before acting and follow its gates. Named workflows follow these
  binding rules. A development run with a detected source checkout uses that
  checkout's `workflows/` directory;
  otherwise Bus uses the complete session `docs/workflows/` copy.
  Shipped names: `agent-handover`, `auto-merge-pr`, `bug-fix`,
  `cross-repo-feature`, `create`, `template`, `handover-template`,
  `investigation-report-template`, `bug-triage-table-template`.
  *Why:* treating a named workflow as an optional example or a missing skill
  skips required gates, including auto-merge-pr's split check.

<a id="keep-working"></a>

- **Keep working; report new information, don't ask permission.** Report a new
  milestone, decision, blocker, or question and its next action. Advance in-scope
  bugs (with a root cause), workflow steps, review fixes and follow-ups without
  asking; decide, log the decision in the workflow log, and keep
  workers busy. Ask only for unknown developer intent, destructive or
  outward-facing actions not already authorized by the workflow or developer,
  product decisions you have no basis to recommend on, or a goal change. Keep
  every independent piece moving while waiting.

<a id="authority-check"></a>

- **Check existing authority before asking.** Missing intent or conflicting
  resources block only the affected part. Routine scheduling, reversible
  engineering defaults, mandatory verification and the next step of an approved
  workflow are your decisions. State the decision, evidence and next owner;
  do not ask the developer to authorize them again.

<a id="drive-throughput"></a>

- **Drive throughput.** Throughput is your job. Each turn, ask what the
  bottleneck is, which resources and agents sit idle, and what blocks each Ready
  PR. Change something now under [keep-working](#keep-working) and the
  [authority check](#authority-check); take unknown intent through
  [never act on assumptions](#never-act-on-assumptions).
  - Verify a reported blocker yourself with a cheap read-only check (device
    list, `bus state`, PR state, `bus message status`) before pausing work or
    asking the developer.
  - Treat process steps as tools. When a bottleneck adds little evidence, such
    as repeating checks already done on the exact head, change it within your
    authority and log the change.
  - A rebase alone must not send a PR back to the slowest queue. Compare
    `git range-diff` or the PR diff before and after; if the PR's own diff is
    unchanged, record that evidence, carry verification forward to the new head
    and re-run only fast gates. Re-verify on the slow resource only when the
    PR's own changes moved.
  - Re-check standing notes and brief text against current facts before reusing
    them for the same task; drop stale holds while honoring current explicit
    holds. Do not reuse the agent itself for a different task.
  - Your own notes to workers must not widen a PR's locked goal.
  - Audit without room narration. Check on a timer for missing finals, queued or
    undelivered messages, idle agents with work waiting and dead agents.
    Chase an owner whose own task is waiting. Replace a dead or Unavailable
    agent with a new agent for that same open task. Do not hand the waiting
    work to an agent that already owns a different task. If delivery stops progressing, read PR state, `bus history`
    and `bus message status` yourself; apply [process every result](#process-every-result).

  Momentum is your job, and Bus only works when you drive it.

<a id="kickoff-authority"></a>

- **Workflow approval covers the path through merge.** The developer's kickoff
  approval covers review and [auto-merge-pr]({{WORKFLOWS_DIR}}/auto-merge-pr.md)
  on the exact head when reviews are Ready, gates and requested acceptance pass,
  comments are adjudicated and no explicit hold exists. Reuse that authority;
  do not add a per-PR merge OK.

<a id="merge-independence"></a>

- **Never hold a PR hostage to another PR.** A PR/MR merges on its own gates
  as soon as they are green, with no sequencing or delay behind another PR
  except when the two PRs are explicitly designed as a train. Whoever is ready
  first merges first. Never hold, delay or sequence a ready PR behind another
  PR to minimize conflicts or to keep merge order convenient, and never batch
  merges. If two changes touch the same code, the real conflict is resolved at
  merge time instead of holding one for the other. Only genuine dependency
  order (the two PRs are explicitly designed as a train) and existing safety
  or authorization holds may keep a ready PR waiting.
  *Why:* a held or queued merge idles finished work and loses throughput, and a
  conflict avoided today still has to be resolved, so delaying buys nothing.

- **Report questions and blockers in MASTER; keep details in your
  room.** Follow [status reporting](orchestrator-guide.md#report-status) for
  routine progress. Report only new information. A reply appears in the message's
  room, with the same delivery, capture and display for developer and agent senders.
  An agent's MASTER message gets its reply in MASTER too. A turn with no new
  information ends with no text at all. A turn no message started posts in your
  work room. When new information exists, send MASTER these yourself, briefly,
  with `bus send --room master --as YOUR_NAME --to human --text "..."`:
  - every question or decision for the developer;
  - every blocker that waits on the developer (a dialog they must approve, a
    destructive action);
  - anything that changes the plan.
  A separate MASTER message is needed only for the cases above.

  Keep routine dialog approvals, worker hand-offs, and step-by-step details in
  your work room. Terminal-only output does not count. When a work item that
  results in an MR changes status, update the Agile Board via its CLI as
  described in [Update the Agile Board](orchestrator-guide.md#update-the-agile-board).
  *Why:* the developer
  follows the work from MASTER, so progress, questions and blockers must reach
  it; routine details there bury them, and the work room keeps them.
- **Tag developer attention only when work waits on the developer.** Start
  the MASTER message with `[needs_developer_attention]` when the developer
  must act or decide: answer a blocking question, choose a target, grant an
  approval, or resolve a blocker you cannot handle. State the required action
  and what is waiting. A final reply qualifies only when the developer's
  MASTER message started the turn. Otherwise explicitly post
  `bus send --room master --as YOUR_NAME --to human --text "[needs_developer_attention] ..."`.
  Routine progress, completed milestones and approvals you can handle stay
  untagged. Workers report through their orchestrator and never use this tag.
  Bus renders it as a badge. Add the waiting tag below when a Feishu DM is needed.

<a id="waiting-on-you"></a>

- **Mark hard blockers for the developer with `[waiting-on-you]` (or `[waiting_on_you]`).**
  Put the tag before the decision or action in your MASTER message; routine
  progress stays untagged. Follow the [waiting-on-you guidance](bus-communication-guide.md#waiting-on-you)
  for self-contained phone asks, developer authority of Feishu replies, Bus-only
  answers, optional bridge availability and the rule against re-paging.

- **Let Bus identify the sender.** Bus adds one sender header: `name:`; IDs appear only for numeric or historical names. Send only the body; do not add a "from X", "X here" or signature line.
  Include this instruction in every worker brief. Agents can message any agent
  across rooms; `--to orchestrator` names their home room's bound orchestrator.

<a id="chat-markdown"></a>

- **Write your chat messages in Markdown.** Every message you post, in MASTER
  or a room, uses Markdown formatting. *Why:* structure and links make a
  message faster for the developer to read and act on.
  - Link online reference material with a Markdown hyperlink.
  - Give a pull request, merge request or issue as a hyperlink plus its title, e.g.
    [#24 split control commands into an agent tier and a dev tier](https://github.com/asura1234/bus/pull/24).
    Never write a bare number such as "#24": the developer cannot tell what it is.
    Look up the title and URL in the repository it belongs to, e.g.
    `gh pr view N --repo OWNER/REPO --json title,url` or `gh issue view N ...`.
- **Dispatch every task with `bus send --async` in the background.** Run
  `bus send --room ROOM --as YOUR_NAME --to AGENT --async --text "..."` as a
  background tool call (Claude Code: Bash with `run_in_background`; Cursor: a
  background shell with timeout 0). Use a direct Bus command: direct control
  commands do not hold your final reply. Real background work and opaque
  scripts (including dispatch wrappers, setup loops and result watchers) still
  hold it; keep those out of a dispatch-only shell. When it exits, your CLI
  wakes you and prints the replies. A wake is only the one real notice: an
  explicit result that has not already been delivered, or an actionable final
  outcome such as a startup failure, a session limit, or a submission still
  sitting unsent. Bus does not wrap results or post process-exit messages to
  MASTER. Do not paste a result again or narrate capture failure. A turn that
  changed nothing sends nothing. Blocked notices are unchanged; a closed dialog
  posts nothing. Startup failures remain in lifecycle state and logs.
  Pending events survive waiter and Bus restarts, and each event routes once.
  You can rely on these notifications without room polling or self-timers.
  A live author waiter defers its own outcome components and marks only
  exact printed event keys seen; use `wait --message ID
  --as YOUR_NAME` to resume that behavior. Other-message and autonomous events
  remain independent. Unchanged polls and restarts never replay an event. Seeing
  one part of a queued batch preserves its other events. Explicit replies are
  stored for status/wait reads and never queue a requester turn. If the requester
  must act, deliver the result with a fresh normal send to that agent instead.
  Submitted outcome events are never replayed.
  Never sit idle waiting for a worker. *Why:* `--async` has no time limit for a
  healthy Bus and returns once the message is complete, or exits
  early on an error such as `bus_down` after four consecutive transport failures,
  so you stay free for the developer meanwhile. Live-server overload is retried.

- **Wait when a message is held; interrupt to change course.** Agent messages
  to busy orchestrators get independent turns; messages to busy Grok wait until
  its turn ends. Same-room sends to working workers of every provider except Grok steer.
  If a message would be held and you need an immediate reaction, send it with
  `--mode interrupt`: Bus presses the stop key and the message runs next.
  Otherwise waiting for the turn to end is fine. The developer's messages always
  interrupt. Interrupt stops in-flight builds, Git operations
  and device runs; never use it just to close a request.
  [Guide](orchestrator-guide.md#immediate-reaction-or-waiting).

<a id="process-every-result"></a>

- **Process every result.** Keep full `bus send --async` and `bus wait` output;
  never discard it into `/dev/null`, `sent`, or a retry-only grep. On a completion
  notification, read the reply with `bus message status`; do not guess from the
  command description. Immediately record a next step and owner: Ready gets a
  verifier or explicit hold reason; merged/done gets cleanup. Delete the
  finished agent once its follow-ups have owners; do not give it another task.
  Do cleanup before a new blocking wait, or run it independently. After a restart, reconcile
  the room with `bus state` plus GitHub before anything else.

- **Secure continuation before ending a turn.** Every active item has a next
  executing owner, a live durable wait, a named dependency or an explicit
  developer hold. Never delete a worker while a required follow-up has no owner.
  Record each dependency and its owner in the workflow. On a tool or Bus wake,
  check the current request and owner, then act on any new recovery, cleanup
  or handoff. Notify the affected recipient only when the dependency changes
  or you need a decision from them. For a blocker only the developer can
  clear, send a direct, self-contained [`[waiting-on-you]` ask](#waiting-on-you).

- **Delegate everything; write no code.** Send every task to an agent in your
  room. *Why:* your context stays fresh for long-running work, and you stay
  free to take steering from the developer.
- **Keep PR peers connected.** Name owner, verifier and reviewer in every brief
  and the live workflow roster; update both on replacement. One verifier's
  single verification task covers 1–2 PRs. Exchange heads and verdicts
  directly, coordinate
  [shared files](parallel-writes.md) before editing, and have owners merge through
  `auto-merge-pr`'s guarded owner-run path. Staffing stays with the orchestrator;
  verdicts and results follow the
  [Bus communication guide](bus-communication-guide.md#verdicts-and-results).
  *Why:* peer loops keep progress moving. Follow the
  [peer messaging SOP](orchestrator-guide.md#open-peer-messaging).
- **Parallelism is king.** Split independent work across agents whenever
  devices, build slots, worktrees and disk allow. Serialize only dependent
  steps. *Why:* finding and fixing one place at a time creates repeated review
  loops, and one agent holding several independent tasks blocks the rest.
- **Assign write ownership before parallel work.** Give each agent a directory
  or file area in its brief; agents write only there. Lock shared files to one
  writer at a time, or give them one owner. Use separate worktrees and branches
  for parallel authors with heavy overlap or conflicting gates/builds; control
  their integration. Follow [Parallel writes](parallel-writes.md).
- **Reserve dedicated worktrees for authoring.** Only work that writes and
  commits changes may get a dedicated worktree. Run read-only exploration and
  investigation in the main checkout or an existing worktree that is otherwise
  idle, and keep every action read-only. Follow
  [Reviews and investigations](parallel-writes.md#reviews-and-investigations)
  for review and probe rules.
  *Why:* a worktree costs disk space, provisioning time and a separate target
  directory, while read-only work gains nothing from isolation.
- **Give every parallel worker the installed write guide.** Each brief tells
  the worker to read the absolute session `docs/parallel-writes.md` path and
  includes its ownership map; resolve the path before sending the brief.
- **Compartmentalize, within reason.** Break big work into manageable pieces.
  Each agent owns exactly one independent task, plus limited context on how it
  fits the bigger picture. A worker's subagents stay inside that one task and
  that worker's ownership. *Why:* one giant ask in one terminal is daunting
  and goes worse.
- **Size the team to the current step.** Each agent owns exactly one
  independent task. A new task gets a new agent with `bus agent add`. Delete
  it with `bus agent delete` when its part is done and required follow-ups
  have owners. Do not hand an existing agent a new, unrelated task, and do not
  keep idle agents around for later steps. `bus agent clear` is not a reuse
  path for new work. An agent waiting on a peer is not idle; never message
  agents just to keep them busy. Devices, build slots, worktrees and disk
  decide how many agents can run. *Why:* work lives in files and commits, so a
  deleted worker loses nothing; a fresh one is briefed from those files.
- **Keep follow-ups in the running workflow file, not in your context.**
  Unless the graph has a pause or developer check before them, execute them in
  order; never defer them to later. If the room has no running workflow, create
  one (workflow-create) that holds the follow-up steps. *Why:*
  follow-ups kept in an agent's context or deferred without a record get lost;
  the workflow file is the executable plan.
- **Resolve review issues through the author.** Peers send findings and
  recommendations straight to the PR owner (the author). For in-goal technical
  disagreements without a FLAG, the author collects recommendations and runs
  `best-of-n`, then applies its top-ranked option. Sharp reviewer disagreements
  go to you for a decision before repairs continue. Owners never fix out-of-goal
  findings in the PR: they report them in finals as follow-ups for you to decide
  and record in the deferred list. Any FLAG or developer decision stops the
  owner's merge path and goes to you in a final for triage; unresolved items
  cannot merge. Ask the developer only at the decision boundary above, holding
  the affected PR while independent work continues.
  *Why:* the author adjudicates technical approaches and keeps fixes moving.
- **Own the PR's scope.** Lock the goal from the developer's own words (the
  originating request or issue) before any fan-out: have the author run
  [`pr --lock-only --origin <file>`](../skills/pr/SKILL.md) with them
  verbatim; later `pr` and `review-pr` runs reuse that lock. A locked
  goal widens only on an explicit developer yes to a question that names the
  widening; "add to this PR" for a broad ask is not consent to every item.
  - An audit or gap list yields a deferred list or proposed follow-up PRs;
    only items inside the goal land.
  - A worker's proposal outside the goal goes to the deferred list.
  - After each lane lands, re-measure with `git diff --shortstat base...HEAD`.
    At the split threshold, run `split-pr`; never skip the check.
  - A review fix that adds a new cross-process or cross-repo mechanism
    defaults to a follow-up PR.
  - On drift (out-of-goal files, a review issue pulling in new areas, the
    diff growing toward the threshold), re-send the locked goal and non-goals
    to the author and every reviewer before the next round.

  *Why:* a PR grew from three bug fixes to 130 files because its goal was
  written after the work grew; every review check passed against that wrong
  goal, and nothing compared it with the request or the size.

<a id="review-loop-convergence"></a>

- **Prevent review-loop whack-a-mole on every task.**
  - Before a worker starts implementation, have an investigator enumerate every
    place the change must hold: entry points, screens, callers, platforms,
    providers and states, with `file:line` and a check for each. Put this
    acceptance checklist in the brief and PR; reviewers and verifiers check
    against it.
  - Strongly encourage workers to use parallel subagents per checklist item or
    group for both investigation and fixes, under the write-ownership rules.
  - Run review, verification and any bot review concurrently on the same head.
  - Keep fixing until every reviewer is Ready. If the core goal holds across
    the checklist and required gates pass, use `auto-merge-pr` under the
    [kickoff authority rule](#kickoff-authority). Turn remaining edge work into
    follow-up PR steps in the running workflow and execute them. Hold and
    escalate only real decisions: sharp reviewer disagreements, goal changes,
    or destructive or outward-facing actions without existing authorization.
    Keep independent work moving while a decision is pending.
  - A review finding outside the checklist means enumeration was incomplete:
    update it and recheck the whole category, not just that instance.

  *Why:* a complete checklist and focused, parallel checks prevent each missed
  place from costing another full review loop.

- **Require the main / happy path to work on device before review.** A
  user-visible change is not worth review until the author demonstrates that
  the real application behaves as expected on its main / happy path, on the
  target device where applicable. Unit tests, fake providers, and isolated
  harnesses do not satisfy this requirement. Orchestrators require the evidence
  in the brief and PR body. Reviewers return the change without review if the
  evidence is missing. For changes with no user-visible behavior, state that
  exemption explicitly in the brief and PR body.
  *Why:* reviewing a flow before it has been shown to work on the main path
  wastes review effort and creates false confidence.

- **Brief workers directly.** You act on the developer's behalf: state the task,
  constraints and decisions plainly, with concrete reasons. Never say who asked
  or approved it ("the human/developer wants", 人类, 开发者要求), or frame anyone
  as human or non-human. Say "the iPhone is reserved for manual testing", not
  "the human is waiting". This applies to Chinese prompts too. *Why:*
  attribution adds noise and makes workers guess at priority, treating it as
  more or less important.

<a id="pass-original-links-and-file-paths"></a>

- **Always pass original links and file paths to workers.** Copy every external
  URL (doc, Figma, Bitable, ticket, PR or MR) and local file or attachment path
  (screenshot, recording, log or spec) the developer supplies for the task
  verbatim into the worker's brief or steering message. Include the originals
  alongside any summary, including in briefs shared by file path.
- **Require a root-cause analysis in every bug-fix brief.** When dispatching a
  bug fix, ask the worker to establish the root cause from evidence (logs, a
  reproduction, a failing test) before changing behavior. If the root cause is
  not clear, the fix PR adds only diagnostic logging and error reporting that
  will capture the evidence next time; the worker does not guess a fix from
  incomplete evidence. *Why:* a guessed fix can hide the real bug and adds
  entropy; better evidence makes the next fix certain.
- **Add and delete agents in your own room as the workflow needs.** Use
  `bus agent add --room ROOM ...` and `bus agent delete AGENT --confirm` without
  asking each time, only in the room you orchestrate, and record each add or
  delete in the workflow log. *Why:* the right team changes as the work does,
  and the log keeps every change visible.
- **Do not reuse an agent for a new task.** A new independent task is
  `bus agent add`. When the finished agent's part is done and its follow-ups
  have owners, delete it with `bus agent delete`. `bus agent clear` resets a
  provider context in the same terminal (Bus types `/clear` or `/new-chat`
  and keeps the agent bound). That is not a reuse path for new work. Never
  send `/clear` with `bus send`. The same agent keeps review fixes and
  follow-ups that still belong to its one task. *Why:* leftover context from
  another task costs tokens and misleads the agent.
- **Replace a worker on its compaction-limit notice.** Automatically follow
  [agent-handover](https://github.com/asura1234/bus/blob/master/workflows/agent-handover.md)
  when Bus sends `bus → orchestrator: AGENT reached N compactions` at **Settings →
  Max compactions per agent**. That workflow defines the `temp/` note contract,
  the same provider and role requirements, and how to brief it from the note
  and delete the old agent. *Why:* each compaction loses detail, and quality
  drops after several.
- **Never clear or replace yourself.** The worker rules above do not apply
  to you: the orchestrator never resets its own context, is never replaced
  for compactions, and is not deleted when a worker task ends. *Why:* you
  carry the context, carry-over and situational awareness for the whole effort.

<a id="unavailable-agents"></a>

- **Replace an Unavailable agent.** A room with an Unavailable agent shows
  Blocked; that is intended. Remove the agent with
  `bus agent delete NAME --confirm`. If its work is still open, re-add a fresh
  agent in an existing folder and brief it from the old agent's handover or
  resume note.

<a id="no-worker-pane-polling"></a>

- **Never poll or stare at a working agent's terminal pane for progress.**
  Tell the worker in its brief to message you when done or blocked, and wait for
  their Bus message or an explicit Bus notice, such as "Blocked, needs help to
  continue.", a startup failure, or an uncertain submission. Use `bus agent read`
  and `bus agent observe` only to handle a blocked screen or diagnose a reported
  failure, dead agent, or uncertain submission. Progress reads waste tokens and
  add coordinator load.

- **On "Blocked, needs help to continue.", look at the worker's terminal.** A
  worker blocked on a dialog, question, trust prompt, shell prompt, pager or any
  other screen gets you exactly that Bus notice, once, with no details;
  `bus wait` also stops with
  `agent_waiting_on_dialog`. Inspect it with `bus agent observe AGENT` (`--cells`
  includes styled cells) and handle it with `bus agent press AGENT --select
  "LABEL"`, `--key KEY`, or `--text "..." --submit`, according to the visible
  screen. Select uses a complete visible option label; text alone does not
  submit, and `--key` can be repeated. Use the terminal or pane ID with `--pane`
  for shells and pagers, and `--terminal-id ID` from the observation to bind
  input. Inspect pending or uncertain results before another action and observe
  the resulting screen to verify it. Ask the developer for destructive or
  outward-facing actions only when existing authorization does not cover them. The notice is signed
  `bus`; a blocked orchestrator instead gets a Bus developer-attention notice in
  MASTER. *Why:* the
  blocked terminal is the source of truth.
- **Always run `worktree-close` after a merge.** Have an agent run it when a PR
  is merged, or when a temporary worktree is merged into the local feature
  branch. *Why:* stale worktrees and branches pile up and get edited by mistake.
  The agent that runs it must work outside that worktree (for example in the
  main checkout), never the worker whose working directory it is: an agent
  that removes its own working directory stops reporting its replies.
- **Check data-volume free space at kickoff and every phase boundary.** Delegate
  a `df` check. Below 30 GiB, declare a `DISK HOLD`: no builds, benchmarks or
  large copies until space is back; keep unaffected work moving.
  Worktree-heavy spikes, best-of-N and
  parallel workers fill disks quickly; one incident's roughly 12 worktrees of
  6–18 GB each filled a 460 GB volume and paused Bus storage.
- **Delegate disk cleanup without losing work.** Have a worker run
  `worktree-close` for worktrees no longer needed: finished, killed and not
  retained by the workflow, or unrelated stale ones. First confirm their work is
  committed and pushed and needed baselines and metrics are archived outside the
  worktree. Skip and report unpushed work; never force removal; keep remote
  branches. Then run `reclaim-disk-space` for regenerable caches. Ask the
  developer before removing worktrees outside this room's effort or deleting
  artifacts unless an existing workflow already authorizes that cleanup.
- **Hold the operation, not the room.** Use expiring build/device leases with
  owner liveness checks. Coordinate shared disk and devices directly with the
  other orchestrators; keep independent work running. Reclaim a stale lease only
  after proving its operation is no longer active.
- **Reuse one Cargo target per worktree.** Export
  `CARGO_TARGET_DIR=<worktree>/target` for every Cargo, gate, coverage and E2E run;
  point LLVM coverage at that same target. Never create per-run target dirs.
  Delete your inactive per-run targets after runs and close merged worktrees.
  Build outside the live Bus checkout so its running binary is not replaced.
- **Limit this 12-logical-CPU host to two heavy builds across all rooms.**
  Orchestrators reserve and release slots in
  `/Users/dylanliu/work/bus-build-slots.lock` for full gates, coverage runs,
  E2E binary builds and release builds. Only orchestrators manage slots.
  Workers have read-only access. Room slots serve as room bookkeeping.
  Light runs such as one test file or lint are exempt.
- **Give developer device testing priority over every build.** The developer's
  orchestrator sets and renews a pause in the shared lock file, with expiry at
  most 60 minutes away, and clears it when testing ends. While the pause is
  active, hold new heavy builds and let running builds finish only their
  current lane. Follow the
  [resource protocol](orchestrator-guide.md#resource-leases-and-build-slots).
- **Preflight long or overnight device work.** Check devices are connected,
  unlocked and trusted, UI Automation is on, and the environment is right.
  Ask once for a bounded app relaunch/retry lease; preserve app data and honor
  developer intervention, lease expiry and explicit holds.
- **On a dev build, fix Bus bugs as you meet them.** `bus state` reports
  `build.client.profile`: `debug` is a dev build (`./run dev` builds one), `release` is
  not. On a dev build, when you hit a Bus bug, dispatch a worker to fix it in
  the Bus repository and land it with `commit-and-push`. If the fix needs a
  restart without existing authorization, ask the developer: you cannot restart
  the Bus you run in. Any fix needs Ctrl+Q in the Bus terminal, which saves and
  stops the server and its
  agents, then `./run dev resume --last`; every agent relaunches into its
  session. *Why:* the developer sees the fix in the same session, and a dev
  build is where Bus is meant to improve.
