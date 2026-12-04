# Testing

Use `./run test --check` for iteration and pull-request checks, and `./run test --full` for the release gate.
See the [test entrypoint guide](../skills/gate-and-fix/references/testing.md) for selection, parallelism, coverage and reports.

## Idle-agent poll responsiveness

On a quiet host, run the strict wall-clock benchmark from the checkout under test:

```sh
BUS_REQUIRE_IDLE_POLL_WALL_CLOCK=1 CARGO_TARGET_DIR="$PWD/target" CARGO_INCREMENTAL=0 \
  cargo test --locked --bin bus idle_agent_poll_server_loop_p99_under_50ms -- --nocapture
```

The test runs the production server loop with 20 idle panes and requires a
wall-clock p99 below 50 ms across 40 measured passes. It also checks that each
pass reads current detector publications and writes nothing to the panes. The
thread CPU p99 has its own 50 ms limit and excludes waits and descheduling.
In the default gate, the test records and skips only a failing wall-clock
assertion when an independent scheduler heartbeat was delayed at least
50 ms within the p99 sample or host CPU was at least 90% busy across the
sampled batch. The strict invocation always enforces both clocks.
