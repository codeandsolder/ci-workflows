# Shared local CI planning and evidence

The digest-verified Rust/WASI module now owns the routine branch-push job
inventory, immutable provider references, reusable workflow input contracts,
dependency ordering and evidence verification. It shares Saphyr parsing,
event declarations and SHA validation with the existing concurrency and
sccache policies. No Python or new Cargo dependency is used.

The host reads **committed** workflow YAML and the native toolchain manifest
at an immutable candidate commit, not mutable checkout contents. Supply the
actual previous target SHA; the candidate must descend from it. All tracked
workflow filenames are discovered. Tag-only workflows and false job
conditions are recorded as skipped, not silently discarded.

From a checkout of the provider, inspect a caller's plan:

~~~sh
(cd /caller && bash /provider/policy-wasm/host.sh ci-plan plan BASE_SHA HEAD_SHA main)
~~~

Resolve a pinned reusable workflow's typed string/boolean/number inputs,
defaults and nested immutable shared workflow/action references:

~~~sh
(cd /caller && bash /provider/policy-wasm/host.sh ci-plan contract /provider/workflow.yml '{"allow-test-panics":"true"}')
~~~

The local Linux host adapter consumes the plan and the same pinned scripts
as hosted workflows. Use the managed Rust wrapper and an isolated Cargo
target directory, as with the campaign validator. The two repository
arguments are Git mirrors of rust-skills2 and ci-workflows; missing pinned
commits are fetched from their origin, archived outside the caller, and
removed after the check.

~~~sh
cd /caller
bash /provider/scripts/local-ci.sh BASE_SHA main /mirrors/rust-skills2 /mirrors/ci-workflows source-quality clone-regression quarantine strict-rust rust-sccache
~~~

The optional operation names are mandatory coverage requirements; removing
a required job from the caller cannot make validation succeed. The adapter
checks the caller's tracked tree before and after the run. Each completed
job is recorded by workflow path and job ID. The report binds the exact
base/head, branch, native compiler channel and pinned plan. The runner
logs the compiler version and the verified report. Independently validate
a saved report against the same immutable Git candidate:

~~~sh
(cd /caller && bash /provider/policy-wasm/host.sh ci-plan verify report.json)
~~~

This is execution completeness verification for a trusted runner, not a
cryptographic attestation that someone else's claimed tests were executed.

## Native focused-validation context

Pass `--native-context /absolute/new/receipt.json` before mandatory operation
names to request the exact compiler flags of successful routine native Rust
jobs. The receipt binds candidate base, head, branch, compiler channel, Rust
flag environment (the rustflags_env object), target and intermediate build directory. It is emitted only after the
full plan is verified. Conflicting native configurations, absent native jobs,
inherited encoded Rust flags, and a preexisting receipt path are errors.
The caller must replay the receipt’s exact compiler flag environment, rather than flatten target-specific settings into RUSTFLAGS. It can then run additional focused tests
and retained transaction-owned Cargo directories rather than recompiling
against a different target CPU. Explicit flags in a focused command still
take precedence. This does not skip any required or focused tests.

The opt-in `changed-commands` operations use the
immutable base and head of this same plan, via the pinned provider
`ci-host changed-validation`. Its literal-path tree comparison
and failure behavior are shared with hosted CI. Unconditional commands and
all mandatory test scopes still run; only the declared additional check may
be skipped when its complete input/output contract is unchanged.

## Scope of the first implementation

The supported event is a routine push to an existing branch. Conditions
support boolean logic, equality, string literals, known push contexts and
parentheses. Branch filters support literal names and ordinary star globs;
path filters, matrix expressions, arbitrary inline jobs and unsupported
conditions fail closed. Only the canonical checkout plus release-age action
is recognized as an inline job. Reusable workflow inputs are validated
against their actual pinned provider definitions, not hardcoded defaults.

The first host adapter supports standalone source/clone/concurrency gates,
canonical quarantine, standalone strict Rust (including separate fuzz
scopes), independent metadata scans and native Rust caller commands.
Integrated test suites, extra toolchain targets, Java/WGSL execution,
release jobs, and non-native runners are not yet locally implemented. A
required unsupported operation is an error. Future changes should extend
the shared provider's validation entrypoints rather than add a second
Actions emulator. Hosted workflows still own their orchestration until
they adopt the shared plan contract; the local adapter reuses their
implementation scripts rather than claiming complete hosted parity.

## Shared compiler policy

`toolchain` is a JSON-input WASI operation used by the native planner and
`policy-wasm/toolchain.sh`. It owns native TOML pin parsing, routine
versus release compiler selection, strict Gregorian dates, HTTP publication
headers, and the 72-hour minimum age. The Node host supplies only immutable
manifest text, the authoritative Last-Modified header, and the current UTC
clock. The same calendar conversion validates stable release manifests and
Renovate quarantine timestamps, with upward rounding of submillisecond
publication fractions. A dependency metadata job may use the provider's own
quarantined compiler without changing the caller's build compiler.

The local runner uses a clean committed Git candidate; file reads reject
invalid UTF-8, symlinked manifests and non-commit baseline objects. Caller
preparation and validation run in distinct shells, mirroring hosted steps.
The provider smoke exercises real Cargo tests and documentation through the
configured mandatory sccache wrapper, including a preparation step that
exits successfully before the validation shell starts.

## Integrated strict scopes

The local runner uses the pinned provider strict-suite phases with an explicit
policy checkout outside the caller. The contract resolves the immutable checkout
revision, not a local skills branch. Python, concurrency and cache policies run
once; dependency workspaces are deduplicated by the shared strict-scope resolver,
then each exact selector gets preflight and compile. Caller preparation precedes
late preflight just as in hosted CI. Native explicit dependency-directory jobs
also use the same mandatory scanner. The local adapter executes dependency scans
serially; hosted CI may overlap them. Older provider revisions lacking the
explicit checkout interface are rejected for integrated strict scopes.

## Terminal merge gate and native prerequisites

A pinned `merge-gate.yml` invocation with the canonical `always()`
condition and native `toJSON(needs)` input participates in the local
dependency graph. The scheduler only executes it after every direct
dependency has succeeded, and the pinned merge-gate implementation checks
the complete expected-results contract. Unsupported dynamic expressions and
unavailable dependencies fail closed; this is not a general evaluator of
GitHub job-output expressions. A successful local transaction requires
every planned operation to pass.

Native Linux x86-64 hosts can execute the Ubuntu 24.04 and 26.04 Rust
workflow contracts, with explicitly requested Rust components verified
against the installed pinned toolchain. Other runner contracts remain
unsupported. Host prerequisites must already be installed. The managed
compiler wrapper is also exposed as SCCACHE_BIN for caller C/C++ parity
commands; no independent cache or daemon is launched.
