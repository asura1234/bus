# Orchestrator guide

This guide is for a coding agent (Claude Code, Codex, Cursor) acting as the
orchestrator of a Bus room. It builds on [How to use the Bus CLI](how-to-bus-cli.md);
read that first for the mental model; use `bus <cmd> --help` for command contracts. The binding rules are in
[Orchestrator rules](orchestrator-rules.md).

Start with [Never act on assumptions; ask the developer](orchestrator-rules.md#never-act-on-assumptions),
the first binding rule, before kickoff or steering workers.

Code explains itself; use short inline comments to explain why it was built that way where it is not obvious, and agents read the code for the rest.

## What an orchestrator is

A room is one unit of work: a PR, a feature, an investigation. The agents in the
room do the work. The orchestrator runs it.

- **It delegates everything.** The orchestrator does not write code, run
  builds, or review diffs itself. It sends that work to the room's agents and
  reads their replies. This keeps its own context free for the whole job. Each
  new worker starts with fresh context on exactly one independent task.
- **It stays available.** The developer can ask it a question or change direction at
  any time, and it passes that steering to the agents doing the work.
- **It lives in MASTER.** Orchestrators are agents in the MASTER room, each
  bound to one room for its whole life. The developer chats with all orchestrators in MASTER and
  can still step into any room, act as its orchestrator directly, or read any
  agent's terminal.

Bus does not supervise the orchestrator. Its rules are the instructions it was
given, this guide, and the room's workflow file.

## Getting started

The developer adds you to MASTER together with your room, from the TUI (add an
agent while MASTER is open) or the CLI:

```sh
bus agent add --room MASTER --name claude-orch --provider claude \
  --pwd "$(pwd)" --orchestrates "$room_id"
```

Bus launches every agent with messaging instructions. It launches you with an
orchestrator system prompt (editable in the TUI form,
or `--system-prompt`/`--system-prompt-file`) that names your room and points to
the Bus docs in `<BUS_DATA_DIR>/docs/`. Bus writes nothing into your PWD. A new
PWD may show the provider's "trust this folder" prompt on first launch; the
developer answers it in your terminal. Your room is fixed for your whole life:
there is no reassignment, and deleting the room deletes you with it.

On your first turn:

1. Run `bus state` and find your room, its agents, and your own agent ID.
2. Read the room history: `bus history --room "$room_id"`.
3. Read the agreed workflow and its authorizations (next section); resolve only
   missing goal or authority decisions before the affected work starts.

After a restart, reconcile `bus state` and GitHub before any other work. Match
each owned PR or dependency to its current head, reviews, checks, acceptance and
merge state; read pending replies with `bus message status`. Reconstruct the
next owners, live waits, dependencies and explicit holds in the workflow. A dead
waiter or deleted worker is not a live wait. Treat an unrelated GitHub merge as
informational until it matches this room's ownership or dependency.

For an authorized developer restart, pause every room's workers first: save,
commit and push their work, stop builds/tests and release resource locks. Then
use the developer restart command in the CLI guide with the absolute binary
path and explicit confirmation. It follows Ctrl+Q's save-and-quit path and
relaunches the whole session in the same terminal, including the TUI/coordinator
and agents' saved provider sessions. Use the binary
path agents already call so their subsequent CLI calls use the same build.
Read `restarts/log.jsonl` after relaunch: `restarted` proves both server and TUI
build SHAs; `stage:handoff` proves only queuing. An unhealthy replacement rolls
back through the same quit/resume path. Follow the recovery guidance in a failure
record before resuming work.

Send every message to the room's agents as yourself, so the history shows who
asked:

```sh
bus send --room "$room_id" --as claude-orch --to claude-dev --text "..."
```

Bus adds one sender header: `name:`; IDs appear only for numeric or historical names. Send only the body; do not add a "from X", "X here" or signature line.
Include this rule in worker briefs. Any agent can message agents in any room;
`--to orchestrator` names the sender's home room's orchestrator.

When briefing or steering a worker, copy the developer's original links and
local file or attachment paths verbatim alongside any summary. Follow the
[binding rule on original links and file paths](orchestrator-rules.md#pass-original-links-and-file-paths).

### Move an existing session into MASTER

Use `bus agent add --help` for supported orchestrator providers, session adoption
flags, original working-directory requirements and prompt delivery.

## The workflow file

Each room has a workflow file, a living plan the orchestrator keeps: goal,
non-goals, a mermaid graph of the steps, participants, gates, coordination
rules, decision rules, and a log. Follow
[workflow-create](workflow-create.md) (in the Bus docs folder) and start from
[the workflow template](templates/workflow-template.md). For workflow lookup,
the resolved directory and shipped names, follow the
[binding named-workflows rule](orchestrator-rules.md#named-workflows).

- **Draft from the agreed goal and authorizations.** Reuse existing decisions;
  take goal changes and unresolved product decisions to the developer. The graph
  is a reference, not a script, and its recorded checkpoints still apply.
- **Keep it where the developer can open it.** Include its absolute path in the
  kickoff and worker briefs.
- **Rewrite it whenever it stops matching reality.** The usual reasons are a
  failure that needs a different route (every spike misses a hard benchmark
  gate, so go back to research or change technology), and the developer changing
  the requirements mid-work. Pass the change to the agents it affects.
- **Log every change** with one line and the reason, newest first.
- **Mark the current node** with `:::current` so the developer can see where the
  room is.

## Report status

Report routine progress in turn-final MASTER messages, with only new information
and the next action. Keep details and decisions in the workflow log. When the
developer asks for status, use the [sitrep skill](https://github.com/asura1234/bus/blob/master/skills/sitrep/SKILL.md)
(`skills/sitrep`, installed with `./run install-skills`); follow its format there.

### Update the Agile Board

Whenever a work item's status changes, update the Agile Board through its CLI
(`plugins/agile-board`; see `plugins/agile-board/GUIDE.md` for full command and
transition details). Only work that results in an MR/PR is classified as a
ticket (plus an `--investigation-only` task that concludes without needing an
MR); do not create tickets for routine chat, housekeeping or sub-steps inside an
existing MR.

Register your room once per board session, create one ticket per MR work item,
and move or update it on every stage change:

```sh
agile-board --data-dir "$BOARD_DATA_DIR" room add --id "$room_id" --name "$room_name"
agile-board --data-dir "$BOARD_DATA_DIR" ticket add \
  --room "$room_name" \
  --title "Short plain-text MR title" \
  --description "One-sentence Markdown summary with [Feishu/spec links](https://...)." \
  --column investigation
agile-board --data-dir "$BOARD_DATA_DIR" ticket update T-1 --mr "https://github.com/OWNER/REPO/pull/N"
agile-board --data-dir "$BOARD_DATA_DIR" ticket move T-1 --column implementation --note "Root cause confirmed"
```

Map each work item's status to the board's eight columns.

| Status / phase | Board column | Allowed next columns |
|---|---|---|
| Deferred or held before kickoff | `todo` | `investigation`, `blocked`, `wont_work` |
| Needs a developer decision or missing information or context | `blocked` | Any other column |
| Root-cause analysis, enumeration or spike | `investigation` | `implementation`, `blocked`, `wont_work` (and `done` only if created with `--investigation-only`) |
| Coding or addressing review/test findings | `implementation` | `testing`, `blocked`, `wont_work` |
| Implementation complete and in verification, including waiting for a build, test, gate, or merge window | `testing` | `review`, `implementation`, `blocked`, `wont_work` |
| Independent peer or bot review in progress | `review` | `done`, `implementation`, `blocked`, `wont_work` |
| MR merged (or `--investigation-only` concluded) | `done` | `blocked`, `wont_work` |
| Work declined, or a report closed as unverified, unreproducible, or expected behavior | `wont_work` | `todo`, `blocked` |

Use `blocked` only when a decision or missing context prevents work from proceeding.
Use `wont_work` to record a decision to close the ticket. Include the reason in `--note` and move it to `todo` if new evidence warrants reopening it.

## Open peer messaging

Make direct peer messaging the normal path for each PR's implementation,
verification, review and merge loop. The orchestrator staffs the team and keeps
the room's plan current; it does not relay each head, verdict or shared-file
request. Routine progress can continue while the orchestrator is unavailable.
The PR owner is its author; these are the same role throughout this SOP.

Before work starts, put the PR's **owner, verifier and reviewer** names and IDs
in every worker brief, with the PR (or task key until it exists), worktree,
branch, acceptance checklist and current head. List every required reviewer.
Keep the same `PR → owner → verifier → reviewer` roster in the workflow.
One verifier's single verification task covers **1–2 PRs**; distribute more PRs
across additional verifiers instead of making one verifier the room's hub.

1. **Owner → peers:** send the PR, exact full head SHA, worktree and checks to
   the assigned verifier and reviewers. On **every push**, re-send the new head
   and the delta to those peers; a verdict for an old head does not prove it.
2. **Verification and review results:** follow the
   [Bus communication guide](bus-communication-guide.md#verdicts-and-results).
   Include `VERIFIED <PR/task> @<full SHA>` and acceptance evidence, or defects
   with `file:line`, reproduction and the affected head. Re-verify each new head.
3. **Owner → merge:** use the owner-run variant of
   [auto-merge-pr](workflows/auto-merge-pr.md). Before every repair, exclude all
   findings outside the locked goal and report them to the orchestrator in the
   final as follow-ups. Any FLAG or developer decision stops this PR's merge
   path and goes to the orchestrator for triage. Keep fixing until every
   reviewer is Ready. Hold and escalate sharp reviewer disagreements, goal
   changes, and destructive or outward-facing actions without existing
   authorization. Re-measure added plus removed lines against the PR base,
   excluding `plans/`, after pushes and before merge; at **3000 lines**, stop
   and hand splitting back to the orchestrator. Merge only with exact-head
   `VERIFIED`, required reviews Ready, gates and requested acceptance passing,
   comments adjudicated, no unresolved FLAG/decision, and no explicit hold.
   Reuse recorded authority; peer messaging grants no new authority or waiver.
4. **Shared-file owners → each other:** message before editing, even in separate
   worktrees. Agree who applies which edits and in what order, using the
   ownership map and grant/release protocol in [Parallel writes](parallel-writes.md).
   If ownership must change or a conflict cannot be resolved within the map,
   bring that part to the orchestrator while independent work continues.
5. **Finals and results:** follow the
   [Bus communication guide](bus-communication-guide.md#verdicts-and-results),
   with the PR/head, evidence and next owner or hold. Start milestone
   finals with `READY FOR VERIFY`, `REVIEW READY`, `MERGED`, `DONE` or `BLOCKED`.
   Send only the body; Bus adds the header, so never sign messages.

The orchestrator retains **staffing and recovery, dialogs, product decisions,
and announcing replacements**, including the roster and verifier allocation.
Workers use the peers in their brief and message the orchestrator when a peer is
missing or replaced; they do not edit the roster or assign verifiers. The
orchestrator resolves staffing gaps, unavailable agents and escalations, handles
dialogs under existing authority, and takes unresolved product decisions to the
developer. Whenever an agent is replaced, it updates
the workflow roster and affected briefs and announces the new name/ID to all
of that agent's PR peers and shared-file owners before work resumes. Peers then
message the replacement directly. Do not route routine technical exchanges
through the orchestrator or one room-wide verifier.

For a peer-handled `READY FOR VERIFY`, the brief already names the verifier.
When the orchestrator records that roster assignment, it records
`verifier <name> engaged by owner` with the PR/head. It does not dispatch the
verification a second time. If no verifier is assigned, staff one or record a hold.

## Process every result

Preserve the full stdout/stderr and result body from `bus send --async` and
`bus wait`, including message IDs, terminal status and replies. Keep the original
output in the tool result or a durable artifact even if you also parse it. Never
replace it with `sent`, redirect it to `/dev/null`, or retain only lines matching
a retry grep. A retry filter can hide a successful Ready or merge result.

When a completion notification arrives, read the actual reply with
`bus message status`; the command description describes the assignment, not its
outcome. Immediately turn the result into an executing next step or an explicit
disposition: Ready gets a verifier or a hold reason, and merged/done gets
cleanup. Delete the finished agent once its follow-ups have owners; do not
give it another task. Do independent cleanup before a new blocking verifier wait, or dispatch
cleanup and verification separately. A cleanup loop after a long `--async` wait
has not executed merely because you announced it.

Consume coalesced result notifications item by item, matching each event to its
message, PR/head and owner. Record the next action or reasoned hold before treating
it as acknowledged. Transport delivery or `seen` is not evidence of action.
Keep this ledger durable across restarts; deduplicate repeated events and re-arm
only on new facts. Do not add blind polling loops or wake for every chat line.

Before ending a turn, give **every active item** one of: a next executing owner,
a live durable wait, a named dependency, or an explicit developer hold. Record
the message/wait ID, dependency or hold reason, rather than just "waiting".
For example:

| Item / head | Last result | Next owner or wait/dependency/hold | Next action |
|---|---|---|---|
| PR / exact head | Ready for verification | verifier / dispatched message ID | Verify acceptance checklist |
| PR / merged head | Merged | cleanup worker / dispatched message ID | Close worktree and release resources |
| Device task / build | Prepared | named device dependency / explicit hold | Resume when access is available |

Never delete a worker until every required follow-up it carried has another
executing owner or a secured continuation of the kinds above. Update the workflow
log, and report milestones in MASTER.

## Coordinate parallel work

Decide how agents share the repository before sending parallel work:

- Split independent work across agents whenever devices, build slots,
  worktrees and disk allow. Serialize only dependent steps. Strongly
  encourage workers to use subagents per acceptance item or group for both
  investigation and fixes; those subagents stay inside the parent worker's
  one task and ownership.
- Follow [Parallel writes](parallel-writes.md), the shared guide for
  orchestrators and workers, for ownership maps, shared-file locks, worktrees,
  integration and cleanup. Use its [workspace policy](parallel-writes.md#reviews-and-investigations)
  when assigning read-only work.
- In **every parallel worker's brief**, include its ownership map and tell it
  to read the installed guide by its **absolute path**. Resolve the session
  docs directory from your prompt's References, then append `parallel-writes.md`.
  For example, session `s42` at the default Linux data root uses
  `/home/alex/.local/share/bus/sessions/s42/docs/parallel-writes.md`.
  Send the actual resolved path, not this example, a relative checkout path,
  `~`, or an unexpanded variable. Workers can open that file directly without
  access to your prompt.

Write the choice in the workflow's Coordination section.

Record which worktrees must remain until each checkpoint in the workflow.
Use the resource protocol below for disk, builds and devices. A resource hold
blocks the operation that needs that resource; keep light reviews, investigation,
workflow updates and other independent work moving.

## Resource leases and build slots

Check data-volume free space at kickoff and every phase boundary. Below 30 GiB,
hold builds, benchmarks and large copies, clean only owned regenerable output,
and recheck before resuming those operations. Orchestrators coordinate shared
disk/device status and scoped cleanup directly with each other; routine capacity
and scheduling decisions do not need a new developer approval.

Use expiring build/device leases. Record the owner, operation, process or worker
identity, resource, checkout/device, expiry and next liveness check in the workflow.
Renew only while the owner and operation remain live. Expiry triggers a liveness
check; it does not authorize stealing an active build or device. Release a stale
lease only after proving its operation has ended. If ownership is unclear,
coordinate with the other orchestrator while unrelated work continues.

Keep **one Cargo target per worktree**. For every Cargo, gate, coverage and E2E
run, export the absolute worktree target; configure coverage to reuse it too:

```sh
export CARGO_TARGET_DIR="$worktree_path/target"
export CARGO_LLVM_COV_TARGET_DIR="$CARGO_TARGET_DIR"
```

Do not create per-run targets such as `target/scratch`, `target/e2e`,
`target/submit-budget` or `/private/tmp/*-target`. Serialize conflicting builds
inside one worktree. Separate worktrees each reuse their own target, never a
shared writable target or the live Bus checkout's target. After each gate/E2E,
remove inactive per-run targets you created, retain only the worktree target,
and report deleted paths and measured sizes. Close a merged PR's worktree with
`worktree-close`, preserving source/evidence and checking for unpushed work first.

**This 12-logical-CPU host has two heavy-build slots across all rooms.**
Full gates, coverage runs, E2E binary builds and release builds each need a
reservation. Light runs such as one test file or lint are exempt. Only
orchestrators allocate, update and release slots in
`/Users/dylanliu/work/bus-build-slots.lock`. Every agent can read the file.
Workers never acquire the file lock, reserve a slot or edit the file. Room
paths `/tmp/bus-<room id>-build-slot-1` and `/tmp/bus-<room id>-build-slot-2`
remain room bookkeeping for existing wrappers. Use the room id from the
orchestrator's prompt and record the literal paths where needed. A room slot
alone gives no permission to build.

Write one newline-terminated line per reservation and at most one device
testing line, using these fields in order. Skip blank lines and lines
starting with `#` during record validation. Preserve them on rewrites.

```text
slot=<1|2> room=<id> orchestrator=<name> agent=<name> worktree=<absolute-path> operation=<operation> head=<sha> pid=<pid|pending> started=<epoch> expires=<epoch> liveness=<check>
device-testing until=<epoch> orchestrator=<name>
```

Separate fields with single spaces. Percent-encode whitespace and literal
percent signs in values. Times are Unix seconds. Record the reservation time
as `started`, use `pid=pending` until the first lane starts, and record how
to verify the dispatch or process and its children in `liveness`.

1. For every update, open the file without truncating it and take an exclusive
   `fcntl.flock` on that descriptor. Read and validate the current lines under
   the lock, apply the change, then rewrite, truncate to the new length and
   flush before unlocking. Keep the same inode. If the state is invalid or an
   update fails, hold new heavy work until orchestrators reconcile it.
2. Before dispatch, check the device-testing line and reserve a free slot in
   the same locked update. If both slots are held or testing is active, wait
   60 seconds and retry while keeping other work moving. When the worker is
   ready for a lane, the orchestrator rechecks the reservation and pause under
   the lock, records the pending start in `liveness`, and sends a one-lane
   go-ahead over Bus. The worker starts the lane and immediately replies to
   that message with its PID or confirms it did not start. The orchestrator
   holds the lock through the start reply, records the outcome and unlocks
   without waiting for the lane to finish. If the reply is unconfirmed,
   leave the pending start recorded and resolve it before admitting another
   lane on that slot or setting the device-testing pause. The worker requests
   a fresh go-ahead before each subsequent lane. Run lanes separately with
   the required gate evidence or hold the runner if it cannot pause.
3. The worker reports completion, failure or interruption. The orchestrator
   releases the matching reservation after the operation and its children
   stop. Expiry or owner death triggers a
   liveness check. Only an orchestrator may reclaim the slot after proving
   the dispatch or operation is inactive and rechecking the matching entry
   under the lock.
4. The developer's orchestrator sets the device-testing line before testing
   starts. Renew it while testing runs, with `until` no more than 60 minutes
   ahead, and explicitly remove it when testing ends. While `until` is in the
   future, testing takes priority over every build. Hold new heavy builds and
   let running builds finish their current lane without starting another.

## Preflight long or overnight device work

Before dispatch, verify that target devices are connected, unlocked and trusted,
UI Automation is enabled, and the intended app, account/environment and a
representative fixture are available. Record any unavailable physical access as
a dependency on that device operation, not a hold on the whole room.

Ask the developer once for a bounded app relaunch/retry lease, unless one already
covers this work. Record the app/device, allowed relaunch/retry count, permitted
exit/recovery condition and expiry. Preserve app data and login. Use the lease
within those bounds; stop the affected operation on expiry, developer intervention,
an explicit pause or changed scope. It does not grant passcode access, permission
to erase data, or acceptance waivers. A build/install is not requested device
acceptance; the actual acceptance still has to pass on the exact head.

## Choose agents and models

- **One agent, one task.** Each agent owns exactly one independent task. A
  new task is `bus agent add`. When its part is done and follow-ups have
  owners, delete it with `bus agent delete`. Do not hand an existing agent a
  new, unrelated task. `bus agent clear` is not a reuse path for new work.
  Devices, build slots, worktrees and disk decide how many agents can run;
  serialize only dependent steps.
- **Use different models for review.** Reviewers on different providers catch
  different problems.
- **Save quota for review.** `bus state` shows 5-hour and weekly usage per
  provider, under `usage`. Bus collects Claude and Codex usage; Cursor, and
  stale or missing data, report `unknown`. As a rule of thumb, once a provider
  is below about 25% of its weekly allowance, stop giving it coding tasks and
  keep it for review. Unknown usage is unknown, not full.
- **Move work when a provider runs out.** If an agent hits a usage limit, add an
  agent on another provider (`bus agent add`), hand that same task over, and
  delete the limited agent once the new one owns it.
- **Watch context health.** `bus state` shows how many times each agent's
  context has been compacted. On Bus's `reached N compactions` notice at
  **Settings → Max compactions per agent**, automatically follow
  [agent-handover](https://github.com/asura1234/bus/blob/master/workflows/agent-handover.md).
  That replacement continues the same task on a new agent. The orchestrator
  never clears or replaces itself, because it carries the context of the whole
  effort.

## The review loop

Apply the [binding rule against review-loop whack-a-mole](orchestrator-rules.md#review-loop-convergence)
to every task, including a change that appears to have only one affected place.
Before implementation starts, have an investigator enumerate everywhere the
goal must hold: entry points, screens, callers, platforms, providers and states.
Each acceptance-checklist row names `file:line`, the scenario, and a reproduction,
test or other concrete way to check it. Put the same checklist in the worker's
brief and the PR. Keep it within the locked goal; a new requirement still needs
the developer's agreement. Bug-fix briefs still require evidence of the root
cause before behavior changes; enumeration does not replace that investigation.

For example:

- **Reference audio limit:** "refuse reference audio over 30 s everywhere" had
  about six entry points in another project. Each review or verification round
  found another one, costing a full fix → gate → review → verify loop; PRs stayed
  open for seven and twenty hours. Enumerate every picker, upload, reuse and
  provider route before coding, with a way to try an over-limit clip on each.
- **UI treatment:** list every affected screen and its loading, empty, error
  and populated states, including platform variants; check each treatment there.
- **Delivery fix:** list every provider and caller, including reconnect, retry
  and failure states; reproduce the delivery behavior for each. Evidence of the
  root cause must explain the bug before the fix is dispatched.

Run checks and remediation until every reviewer is Ready:

1. Pin one head and give the checklist to a `review-pr` reviewer and to the
   verifier. One reviewer is the default; add a second independent lane only when
   the change is high-risk (delivery, security, cross-cutting behavior) or the
   first lane is uncertain. Launch their work and any bot review
   (for example Copilot) concurrently. For delivery, callbacks or launch, the
   verifier also runs `just e2e` (live round trips with every provider) and reports
   its table in this same round, rather than waiting for review to finish.
   Keep the head unchanged while the checks run. Results for an older head do
   not prove a later fix.
2. Have peers send findings directly to the owner, who collects them before
   running one consolidated `address-review-comments` batch. A finding outside
   the checklist exposes an enumeration miss: have the investigator expand the
   list and recheck that entire category, then give the updated list to the author, reviewers and
   verifier. Do not fix only the reported instance.
3. For an in-goal technical issue without a FLAG, have the owner collect
   recommendations directly from every reviewer, add its own and run the
   `best-of-n` skill and apply its top-ranked recommendation. Sharp reviewer
   disagreements go to the orchestrator for a decision. If an issue reaches the
   developer decision boundary below, or any item is FLAGGED, the owner stops
   this PR and sends a final to the orchestrator for triage. The orchestrator
   asks in MASTER when a developer decision is needed; independent work continues.
   Owners exclude out-of-goal findings and report them in finals for the
   orchestrator to decide and record. Turn remaining nonblocking work into follow-up
   steps with its recommendations and acceptance checks.
4. Keep fixing until the reviewer is Ready. That closes the review phase: from
   then on, the gate is the only post-review verification. Run the gate on that
   head and merge on the gate-green head. Fix commits, rebases and
   merge-conflict resolutions are not reviewed again. A change that only
   touches markdown or plans/ needs no gate at all. Hold and escalate only real
   decisions: sharp reviewer disagreements, goal changes, or destructive or
   outward-facing actions without existing authorization. Keep independent work
   moving while a decision is pending.
5. Once the core goal holds on the enumerated checklist and required gates pass,
   report the evidence and route the PR, once every reviewer is Ready, through
   [auto-merge-pr](workflows/auto-merge-pr.md). Reuse its recorded start answer;
   honor an explicit manual-test or approval hold without adding a new per-PR
   merge-OK gate. Turn remaining edge work into follow-up PR steps in the running
   workflow, with an owner, dependencies and
   acceptance checks. Execute them in order unless a recorded pause or developer
   checkpoint comes first; a deferred note alone is not a follow-up step.

When a real decision blocks a PR, link the PR, state the cause, and propose a
concrete plan and the decision needed. Escalate to the developer in MASTER only
when the orchestrator cannot resolve it within existing authority. Update the
workflow after the decision.

## Immediate reaction or waiting

Bus holds agent messages to a busy orchestrator until its turn ends; worker
reports get their own turn. It also holds messages to busy Grok agents.
These waits are intended. Same-room messages to working workers of every
provider except Grok steer into the running turn; cross-room and `--queue` sends wait.

When a message would be held and you need an immediate reaction, send it with
`bus send --mode interrupt`: Bus presses the stop key and the message runs as
the next turn. You can also interrupt the agent first and then send the new
instruction. Otherwise waiting for the turn to end is fine. Interrupt stops
in-flight work, including builds, Git operations and device runs. Use it only
to change course, never just to close a request. A message saying "pause" or
"stop" does not stop a turn. Developer messages default to Interrupt. The
room composer's down arrow also offers Steer and Queue.

```sh
bus send --room ROOM --as YOU --to AGENT --mode interrupt --text "Change course: ..."
bus agent interrupt AGENT --as YOU
```

`bus send --mode interrupt` presses the provider's stop key once and returns
`stage:"queued"` immediately; the message runs as the next turn and its reply
proves completion. `agent interrupt` remains for stopping a turn without a
message and waits until idle, reporting `stopped`, `already_idle` or `failed`
with a reason. The interrupted message closes as `interrupted`: a running
`send --async` or `wait` on it ends with `message_interrupted` instead of
waiting on. Messages already queued, which never joined that turn, stay queued
and are delivered next; do not resend them. `--room ROOM` stops every working
or blocked agent in the room. Nothing is killed and the worker keeps its
context.

## Unblock agents

Tell each worker in its brief where to message you when done or blocked. Wait
for that message or an explicit Bus notice. The
[binding rule on worker panes](orchestrator-rules.md#no-worker-pane-polling)
forbids monitoring a working agent's terminal for progress. Inspect a pane
to handle a blocked screen or diagnose a reported failure, dead agent, or
uncertain submission.

- **Blocked screens:** agents stop at permission, trust and question dialogs,
  shell prompts, pagers and other screens they cannot pass alone. Bus sends you one notice about the
  blocked worker, "Blocked, needs help to continue.", the same for every blocker and
  once per episode; `bus wait` also stops early with
  `agent_waiting_on_dialog`. Look at its terminal with `bus agent observe AGENT`
  (`--cells` includes styled cells). Use `bus agent press AGENT --select "LABEL"`
  for a complete visible option label, `--key KEY` for a shortcut or navigation,
  or `--text "..." --submit` for a typed answer followed by Enter. Text alone
  does not submit, and `--key` can be repeated. Use a terminal or pane ID with
  `--pane` on both commands for a shell or pager. Bind input with `--terminal-id
  ID` from the observation. Inspect a pending or uncertain outcome before the
  next action, then observe the resulting screen to verify what happened.
  Nothing follows when the blocker closes.
  Ask the developer about destructive or outward-facing actions only when
  existing workflow or developer authorization does not cover them.
- **Reported stuck requests:** check `bus message status` (each request's
  `stage` and `reason`) and the agent's `wait_reason` in `bus state`. Use
  `bus agent read` if those leave a diagnostic question before `bus request recover`.
- **Delivery is not completion.** Wait for `complete: true` from `bus wait` or
  `bus message status`.

## Keep working; report new information, don't ask permission

Follow the [binding keep-working rule](orchestrator-rules.md#keep-working).
The developer needs new information: a milestone, decision, blocker, or question
and what comes next. Routine permission questions transfer the orchestrator's
job back to the developer and leave workers idle while a reply is unavailable.

Advance in-scope work yourself: assign a newly found bug for evidence-based
root-cause analysis and a fix, start the next workflow step, dispatch review
fixes, and execute follow-ups. Log your decision in the workflow log, report
that new information in MASTER, and keep workers busy. A new bug inside the
agreed goal does not need a new permission question; an
unrelated bug does not silently widen the goal.

Check existing instructions, kickoff approval and workflow decisions before
asking. Routine scheduling, reversible engineering defaults, mandatory
verification and the next approved step belong to the orchestrator. Resolve a
rebase conflict that preserves both sides' intent, fix a test, make a small
in-scope refactor or choose the recommended technical option, then state the
decision, its evidence and the next executing owner. Do not request that
authority again. A force-push to a shared branch others build on, deletion of
someone else's work, or a goal change still needs the developer's decision.

The anti-pattern is **"found another bug, should I fix it?" at 1 am, followed
by the room sitting idle for eight hours**. Investigate and fix an in-scope bug,
record the decision and report its status; keep other work moving during the
investigation.

Ask the developer only for:

- Unknown developer intent: an unknown workflow or skill name, unclear scope,
  a missing referenced resource or conflicting instructions. Stop the affected
  work and ask under the assumptions rule.
- A destructive or outward-facing action outside existing workflow or developer
  authorization, such as publishing or deleting work not covered by that authority.
- A product decision you have no basis to recommend on. Technical uncertainty
  calls for investigation and author-led adjudication, not a routine permission
  question.
- A change to the goal, including dropping a requirement.

[Never act on assumptions](orchestrator-rules.md#never-act-on-assumptions) still
applies to unknown intent: stop and ask rather than inventing a resource, scope
or authority. It does not require re-asking for
authority already given. Missing intent or conflicting resources block only the
affected part. When a developer decision is needed, ask in MASTER
with `[waiting-on-you]`; follow the [waiting-on-you guidance](bus-communication-guide.md#waiting-on-you)
for self-contained decisions, phone replies and repeat asks. Hold only the
affected part and keep every independent piece moving.

Approval of the workflow at kickoff covers its whole path through review and
[auto-merge-pr](workflows/auto-merge-pr.md), read in full. Merge only the exact
head whose reviews are Ready, gates and requested acceptance pass, and comments
are adjudicated, with no explicit hold. Reuse kickoff approval as the recorded
start answer instead of adding per-PR merge OK. New commits need current-head
evidence; authority does not waive an invariant or requested acceptance.
Manual-test/approval holds still apply. An explicit instruction to leave a PR
as a draft or not merge it remains a hold.

## Drive throughput

Follow the [binding throughput rule](orchestrator-rules.md#drive-throughput).
Run this audit every few events and on a timer while work remains open:

- Read PR state: what blocks each Ready PR, and which can advance now?
- Check resource and agent state yourself: what sits idle, and is each reported
  blocker real? Use a cheap read-only check before pausing or escalating.
- Find duplicate checks, stale holds and notes that widened a locked goal.
  Change bottleneck steps within [your authority](orchestrator-rules.md#authority-check),
  log the decision and next owner, and keep acceptance inside the goal.
- When finals go quiet or Ready PRs appear without a message, read `bus state`,
  `bus history` and `bus message status`; recover delivery, chase or re-staff.
  Apply [process every result](orchestrator-rules.md#process-every-result).
- After a rebase, compare `git range-diff` or before/after PR diffs. Record an
  unchanged own diff to carry verification forward; re-run fast gates. Use the
  slow resource again only when the PR's own changes moved.
- Check that the PR is mergeable before spending a gate on it: GitHub reports a
  conflict on the PR itself, so no local precheck is needed. Converge a
  conflicted head onto the current base first - rebase a short branch, merge the
  base into a long-lived one.
- Merge every PR the moment its own gate is green, independently of other open
  PRs: whoever is ready first merges first. Never hold, delay or sequence a
  ready PR behind another PR to minimize conflicts or to keep merge order
  convenient, and never batch merges. If two changes touch the same code, the
  real conflict is resolved at merge time instead of holding one for the other,
  by converging that PR onto the current base. A gate that aborts because HEAD
  or the worktree moved proves nothing: if another PR's merge moved the base,
  re-run the gate on the new base instead of freezing or delaying that merge;
  when only the base moved and the PR's own diff is unchanged, carry exact-head
  verification forward and re-run only fast gates. Only genuine dependency
  order (the two PRs are explicitly designed as a train) and existing safety
  or authorization holds may keep a ready PR waiting.
- A patch-identical rebase carries its review forward. Once review has closed
  at Ready, a changed patch is not a new review: the gate is the only
  post-review verification, and the PR merges on the gate-green head. A
  markdown-only or plans-only change needs no gate: merge it on review.

For example, you have seven open PRs; Ready work stands still for about 1h45m,
and only two merge in about 3h. You trust an unreachable-device report and pause
the queue, copy old developer-only/designer holds into briefs, require verifiers
to repeat the owner's exact-head checks, and add an out-of-goal check that blocks
VERIFIED. You acknowledge and relay messages while two merges and four Ready
PRs go unseen for about 45 minutes during a delivery outage.
Instead, check the device list yourself: it shows availability in two seconds.
Reconcile PR and delivery state, drop stale holds, remove the added scope, reuse
the exact-head evidence and carry it through unchanged-diff rebases. Log the
process change and assign the next independent task to a new agent when
devices, build slots, worktrees and disk allow. Do not hand it to an agent
that already owns a different task.

### Idle-agent alerts

The threshold notice reports that N agents are sitting idle. The per-agent
notice reports that one agent has sat idle longer than five minutes. Both are
symptoms to triage. Neither is a command to close agents.

Handle both aspects:

- Trim. When an agent has no remaining step and no unowned follow-up, delete
  it and release its worktree and slots. Idle capacity costs memory and crew.
- Re-route in the same turn. This is the part usually missed. An idle agent
  while merges are open is a routing failure. Find the starving step: a Ready
  PR with no merge owner, a lane waiting on a device or gate, or an unowned
  follow-up. Put the idle agent on it.

Each audit, count open PRs and MRs against working agents. When open merges
outnumber working agents, reassign before deleting anything. Eight open MRs
with only two of six agents working is lost throughput to fix.

Do not keep an agent idle for a later step. Do not delete the only owner of a
pending merge. Do not answer the alert with deletions alone.

## Evidence behind the result and continuation rules

The **room 8259 (`libtv-app master`) 36-hour record** supplied for this SOP
contains **366 agent-to-agent messages**. Verification, review and merge loops
ran directly between peers, covering **10 merges overnight**. Shared-file owners
coordinated with each other, and the room kept merging during the orchestrator's
**5-hour usage limit**. This supports making peer loops standard while retaining
staffing, recovery and product decisions with the orchestrator.

The working briefs were `temp/bugs/briefs/bus-messaging.md` and `verify.md` in
the main `libtv-app` checkout. They named PR groups, required verifier defects
with `file:line` to go directly to the owner, required re-verification of each
pushed head, and kept final reports with the orchestrator. Their trial-era
restriction on addressing MASTER is superseded by current Bus messaging:
`--to orchestrator` reaches the sender's home room's bound orchestrator.

The **2026-10-22 room 877 disk incident** left only **893 MB free**, with roughly
**81 GB** in per-run Cargo targets. The immediate coordination used
`/tmp/bus-877-build-slot-1` and `/tmp/bus-877-build-slot-2`. This motivates one
target per worktree, inactive-output cleanup and bounded builds; the general
protocol above resolves a separate pair of slot paths from each room's id.

The **2026-10-22 wake-up RCA**, “Which fixes are actually needed”, item 4
(`temp/orchestrator-wake-rca/README.md` in the main Bus checkout), records
[#1602 — 项目：复制后保留画布节点顺序](https://github.com/liblib-ai/libtv-app/pull/1602):
Ready for verification at **17:38**, its result swallowed into `sent` twice
(the repeated reply was at 18:21), and a verifier request only at **19:01**.
Times are Asia/Shanghai. Delivery to a shell did not produce an executing next
step; keeping and reading the reply is essential.

The companion **2026-10-22 idle audit**, “What to change in the current rules”
and recommendations 1–5 (`temp/orchestrator-idle-audit/README.md`), records a
required follow-up queued and then left without an owner when its worker was
deleted. It also records a disk hold stopping light work and build-slot capacity
being escalated instead of coordinated. Those cases motivate secured next
owners, operation-scoped holds, expiring leases and direct resource coordination.

The audit's device cases include a build ready before device access was arranged
and an app-relaunch question left waiting overnight. Preflight and a bounded
retry lease address those dependencies in advance. Earlier explicit phase/device
holds were valid under their original authority; these rules do not retroactively
waive holds or turn every observed waiting hour into preventable idle time.
