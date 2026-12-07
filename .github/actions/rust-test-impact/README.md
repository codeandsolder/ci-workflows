# Unified Rust test suites

One authoritative instrumented Nextest execution **per named scope** produces
full regression results, shadow selection against the prior compatible
baseline, a refreshed per-test coverage database, and optional HTML, LCOV
and LLVM JSON from the same profile.

Explicitly specify disjoint test scopes; the caller command contains only
non-overlapping setup, formatting, Clippy, builds and other validation:

```yaml
jobs:
  rust:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@<reviewed-provider-sha>
    with:
      command: cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
      test-suites: |
        [
          {
            "name": "unit",
            "cargo": ["--locked", "--lib", "--all-features"],
            "nextest": ["--profile", "ci"],
            "doctests": ["--locked", "--all-features"]
          },
          {
            "name": "integration",
            "cargo": ["--locked", "--test", "integration", "--all-features"]
          }
        ]
```

The input is a nonempty JSON array. Names are unique filesystem-safe identifiers.
Each scope defaults to directory ".", cargo ["--workspace","--locked"],
nextest [], no doctests, and aggregate coverage enabled. All arguments are
arrays, passed directly without shell expansion. The directory must be a
workspace root within the checkout. Distinct feature configurations, filters,
and nested independent workspaces can share a single CI job. Doctests are a
distinct scope and remain authoritative when configured. Binary-only packages
must omit doctests. Keep instrumentation-sensitive tests in their original
Cargo commands until equivalence is established.

Each scope has its own collector state directory, database, instrumented
build, and report subdirectory. The shared cache transports only databases;
scope hashes include the immutable collector and Nextest pins, compiler,
workspace, platform, Rust flags, and exact Cargo/Nextest arguments.
Changing one scope's arguments does not invalidate the other scopes' data.
Runner-local build paths depend only on the logical workspace and scope name,
not the coverage database schema or collector pin, to preserve compiler-cache
identities.
Successful PR collections are reusable on the PR ref; default-branch
collections seed future PRs. Incompatible or missing data is reported as
not evaluable. No tests are skipped in shadow mode.

Instrumented build directories are removed after each scope's report so a
multi-feature job does not retain all the instrumented copies simultaneously.
Reporter/comparison failures are advisory. Every requested authoritative
scope executes even if an earlier one fails, and any failed execution fails
the job. Reports describe workspace code exercised in that scope; doctests
are separate.

On native Linux, set `"continuous": true` on a scope containing tests
that terminate subprocesses without normal exit. The collector verifies
LLVM's runtime support and maps counters continuously; the persistence mode
is part of both the database fingerprint and scope cache identity. When a
test constructs a sanitized child environment, explicitly preserve only
`LLVM_PROFILE_FILE` (if present), and ensure the directory is accessible
inside the child's sandbox. Wait for children before the test ends. Tests
that intentionally sever all profiling context remain separate full gates
or require explicit input rules.

For callers needing test-only isolation, use a Nextest run-wrapper configured
with `target-runner = "within-wrapper"` to execute the collector's runner
inside the caller's wrapper. Do not set a competing Cargo target runner.
Process-local serial-test locks do not serialize Nextest processes: configure
Nextest test groups for tests sharing ports, daemons, or other global resources.

The deployed collector is pinned to the reviewed immutable contribution
revision in the maintained fork. Switch to an observed, reviewed upstream
revision containing the unified collector before retiring the fork. Never
deploy a floating branch or bypass managed sccache.

## Optional affected execution and target pruning

Set `"affected": true` on a named scope to use the retained coverage baseline
for ordinary regression runs. A missing or 24-hour-expired baseline, release
tag or manual workflow dispatch performs a complete instrumented collection.
Affected execution cannot publish aggregate full-suite coverage. Doctests
remain independent full gates.

For scopes with many test binaries, additionally set `"prune-targets": true`:

```json
[{"name":"integration","affected":true,"prune-targets":true,"cargo":["--workspace","--locked"]}]
```

This forwards the collector's opt-in flag only to affected execution, never
to full collection. Both options default to false. The baseline is shared
with ordinary affected execution: target pruning changes how the same scope
is discovered, not the coverage identity. The collector uses direct Rust
source ownership plus coverage to select binaries before Nextest compilation.
Missing target receipts or changed/unknown build inputs retain ordinary
discovery. Keep full qualification for generated tests and external inputs.

## Compile once, distribute execution

For long native Linux X64 test scopes, use the same provider revision for a
producer, a matrix of execution consumers, and one required merge job. Only
the producer supplies test-suites. All phases must agree on the exact Rust
toolchain, flags and compatible runtime environment.

```yaml
jobs:
  archive:
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@<reviewed-provider-sha>
    with:
      test-phase: archive
      test-artifact-group: integration
      test-shard-count: 3
      test-suites: '[{"name":"integration","continuous":true}]'
      test-archive-assets: '["prepared-fixtures"]'
      prepare-command: scripts/prepare-fixtures.sh
  shards:
    needs: archive
    strategy:
      fail-fast: false
      matrix:
        shard: [1, 2, 3]
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@<reviewed-provider-sha>
    with:
      test-phase: shard
      test-artifact-group: integration
      test-shard-index: ${{ matrix.shard }}
  rust:
    needs: [archive, shards]
    if: ${{ always() && !cancelled() }}
    uses: codeandsolder/ci-workflows/.github/workflows/rust-sccache.yml@<reviewed-provider-sha>
    with:
      test-phase: merge
      test-artifact-group: integration
      test-dependencies-succeeded: ${{ needs.archive.result == 'success' && needs.shards.result == 'success' }}
```

The merge job is the required test check. Do not configure it to skip when a
dependency fails. Use a unique artifact group per independent matrix. The
producer compiles the instrumented subjects and collector once, executes any
explicit doctest scope once, and publishes immutable suite arguments, the
Nextest archives, and declared target-relative runtime assets. The asset array
may be omitted; if present, producer preparation must create those paths in
the runner's Cargo target directory. Consumers independently provision OS
runtime prerequisites, not the compiled test subjects. All phases retain
mandatory sccache setup and backend checks; public shard and merge jobs omit
only the unused compiler-cache archive transfer. Keep compilation and other
compile-heavy preparation in the producer. Use runtime Nextest
binary paths and runtime working directories rather than embedding absolute
producer paths in tests.

The producer restores a small timing history from successful full or merged
runs. Cache identity is independent of collector/source revisions and
optional bootstrap paths, but includes the logical suite, platform, flags
and selection. A suite may specify a workspace-relative `timing-seed` JSON
file (records: binary_id, test_name, seconds) to initialize an empty history.
Every consumer verifies the exact transported history digest and assigns
the current admitted tests longest-first to the least-loaded shard. Missing
history never removes a test; new tests use a median estimate. The producer
does not run test discovery again merely to compute the partition.

Each worker writes a verified receipt for its partition (including empty
partitions). The merger independently lists the archive's admitted tests,
requires their exact disjoint union, and only then publishes a complete
coverage baseline. LLVM reports use the actual instrumented objects and
source-root mappings, without invoking Cargo again. When a managed compiler
records a stable canonical workspace prefix, set the scope's
`coverage-workspace-root` to that exact prefix; the producer records it in
the archive. Do not guess a source-root mapping or collapse nested workspaces
onto a common ambiguous prefix. The default source identity remains physical.

The default `test-phase: full` retains single-job execution for short
suites. Measure end-to-end wall time before adopting sharding: artifact
transfer, worker provisioning, and duplicated test discovery can outweigh
parallel execution savings.
