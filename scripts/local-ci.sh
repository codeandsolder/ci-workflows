#!/usr/bin/env bash
# Host adapter for a WASI-produced immutable routine validation plan.
# No workflow decisions in shell: use the pinned provider contracts and their
# existing native validation entrypoints. Unsupported capabilities fail closed.
set -euo pipefail
[[ $# -ge 4 ]] || { echo "usage: $0 BASE_SHA TARGET_BRANCH RUST_SKILLS2_REPO CI_WORKFLOWS_REPO [--native-context OUTPUT] [--preflight] [REQUIRED_KIND...]" >&2; exit 2; }
base=$1
branch=$2
skills_repo=$(realpath "$3")
shared_repo=$(realpath "$4")
shift 4
native_context=''
candidate_provider=false
if [[ ${1:-} == --candidate-provider ]]; then
    candidate_provider=true
    shift
fi
if [[ ${1:-} == --native-context ]]; then
    [[ $# -ge 2 && $2 == /* ]] || { echo "absolute native context output required" >&2; exit 2; }
    native_context=$(realpath -m -- "$2")
    [[ ! -e "$native_context" && ! -L "$2" && -d $(dirname -- "$native_context") ]] || { echo "native context output must be new" >&2; exit 2; }
    shift 2
fi
preflight=false
if [[ ${1:-} == --preflight ]]; then
    preflight=true
    shift
fi
provider=$(cd -- "$(dirname -- "$0")/.." && pwd)
planner="$provider/policy-wasm/host.sh"
module="$provider/policy-wasm/module.json"
root=$(git rev-parse --show-toplevel)
cd "$root"
head=$(git rev-parse HEAD)
clean_candidate() {
    local status
    status=$(git status --porcelain --untracked-files=all) || return
    if [[ -n "$status" ]]; then
        printf 'local CI requires a clean committed candidate\n%s\n' "$status" >&2
        exit 2
    fi
    [[ "$(git rev-parse HEAD)" == "$head" ]]
}
clean_candidate
if [[ -n "$native_context" ]]; then
    [[ "$native_context" != "$root" && "$native_context/" != "$root/"* ]] || { echo "native context output must be outside caller" >&2; exit 2; }
    [[ -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]] || { echo "encoded Rust flags would override native context" >&2; exit 2; }
fi
: "${CARGO_TARGET_DIR:?isolated campaign build directory required}"
scratch=$(mktemp -d "$(dirname "$CARGO_TARGET_DIR")/local-ci.XXXXXXXX")
cleanup() {
    local rc=$?
    # Do not delete scratch files while a launched job can still use them.
    wait || true
    if [[ -f "$scratch/summary.md" ]]; then cat "$scratch/summary.md"; fi
    if [[ -f "$scratch/report.json" ]]; then cat "$scratch/report.json"; fi
    rm -rf -- "$scratch"
    return "$rc"
}
trap cleanup EXIT
export GITHUB_WORKSPACE="$root" RUNNER_TEMP="$scratch" GITHUB_STEP_SUMMARY="$scratch/summary.md"
bash "$planner" --module "$module" ci-plan plan "$base" "$head" "$branch" >"$scratch/plan.json"
jq -c '{base,head,branch,jobs:[.jobs[]|{id,kind,ref}],skipped}' "$scratch/plan.json"
for required in "$@"; do
    jq -e --arg kind "$required" 'any(.jobs[]; .kind==$kind)' "$scratch/plan.json" >/dev/null || { echo "missing required CI operation: $required" >&2; exit 2; }
done
compiler_channel=$(jq -r '.toolchain // ""' "$scratch/plan.json")
if [[ -n "$compiler_channel" ]]; then
    [[ "$compiler_channel" == "${RUSTUP_TOOLCHAIN:-}" ]] || { echo "local compiler disagrees with exact candidate pin" >&2; exit 2; }
    rustc +"$RUSTUP_TOOLCHAIN" -vV
fi
printf '{}\n' >"$scratch/results.json"

fail() { printf 'local CI: %s\n' "$*" >&2; exit 2; }
materialize() {
    local mirror=$1 sha=$2 dest=$3
    [[ "$sha" =~ ^[0-9a-f]{40}$ ]]
    if [[ ! -d "$dest" ]]; then
        git -C "$mirror" cat-file -e "$sha^{commit}" 2>/dev/null ||
            git -C "$mirror" fetch --no-tags origin "$sha"
        mkdir "$dest"
        git -C "$mirror" archive "$sha" | tar -xf - -C "$dest"
    fi
}
shared_checkout() {
    shared="$scratch/shared-$1"
    materialize "$shared_repo" "$1" "$shared"
    if [[ $candidate_provider == true && $shared_repo == "$provider" && $1 == "$(git -C "$provider" rev-parse HEAD)" ]]; then
        touch "$shared/.ci-tool-candidate"
    fi
}
skills_checkout() {
    gate="$scratch/skills-$1"
    materialize "$skills_repo" "$1" "$gate"
}
# The module resolves typed defaults and exact nested workflow references.
resolve_contract() {
    local file=$1
    contract=$(bash "$planner" --module "$module" ci-plan contract "$file" "$(jq -c .options <<<"$entry")")
}
only_inputs() {
    local allowed actual
    allowed=$(printf '%s\n' "$@" | jq -Rsc 'split("\n") | map(select(length>0))')
    actual=$(jq -c --argjson allowed "$allowed" '(.inputs | keys) as $actual | {unknown:($actual-$allowed),missing:($allowed-$actual)}' <<<"$contract")
    jq -e '(.unknown|length)==0 and (.missing|length)==0' <<<"$actual" >/dev/null || fail "unsupported provider input contract: $actual"
}
input() { jq -er --arg key "$1" '.inputs[$key] | if . == null then error("missing workflow input") else tostring end' <<<"$contract"; }
reference() { jq -er --arg key "$1" '.references[$key] | strings' <<<"$contract"; }
# jq -e considers a boolean false an error. input() returns its string form,
# so false remains distinct from missing data or failed command execution.
require_input() {
    local key=$1 expected=$2 actual
    actual=$(input "$key")
    [[ "$actual" == "$expected" ]] || fail "unsupported $key=$actual"
}
quality_tool() {
    local tool=$1
    bash "$shared/languages/tools/install.sh" "$tool" "$scratch/tools/$ref/$tool"
}
dependencies() {
    local directories=$1 binary deny machete
    binary=$(quality_tool cargo-anoint)
    deny=$(quality_tool cargo-deny)
    machete=$(quality_tool cargo-machete)
    PATH="$(dirname "$deny"):$(dirname "$machete"):$PATH" DEPENDENCY_SCANNERS_INSTALLED=success \
        DEPENDENCY_DIRECTORIES="$directories" DEPENDENCY_ANOINT_BINARY="$binary" bash "$shared/policy-wasm/host.sh" dependency-scan run
}
metadata_dependencies() (
    local channel
    channel=$(bash "$shared/policy-wasm/toolchain.sh" "$shared/policy-wasm/module.json" resolve routine "" "$shared")
    rustc "+$channel" --version
    export RUSTUP_TOOLCHAIN="$channel"
    dependencies "$1"
)
compiler() {
    : "${RUSTC_WRAPPER:?managed sccache required}"
    : "${RUSTUP_TOOLCHAIN:?campaign compiler required}"
    local requested=$1 actual
    actual=$(bash "$shared/policy-wasm/toolchain.sh" "$shared/policy-wasm/module.json" resolve routine "$requested" "$root")
    [[ "$actual" == "$RUSTUP_TOOLCHAIN" ]] || fail "local compiler $RUSTUP_TOOLCHAIN differs from $actual"
    rustc "+$actual" --version
}
native_prerequisites() {
    local packages=$1
    # Provision project runtime using the same managed entrypoint as CI.
    # Host package installation is deliberately explicit, not performed here.
    [[ -z "$packages" ]] || fail "provision declared host packages before local CI: $packages"
    bash "$shared/.github/actions/native-packages/prepare.sh" managed .sccache-runtime-packages ""
}
strict_policy() {
    local strict_ref=$1 remote repository
    RUST_SKILLS2_BAN_PYTHON_OUTSIDE_CI="$(input ban-python-outside-ci)" \
        RUST_SKILLS2_PYTHON_CI_PATHS="$(input python-ci-paths)" bash "$gate/scripts/strict_python.sh"
    bash "$shared/policy-wasm/run.sh" "$shared/policy-wasm/module.json" concurrency "$root"
    remote=$(git remote get-url origin)
    repository=${remote%.git}; repository=${repository##*github.com/}; repository=${repository##*github.com:}
    bash "$shared/policy-wasm/run.sh" "$shared/policy-wasm/module.json" sccache "$root" "$strict_ref" "$repository"
}
strict_job() {
    local strict_ref=$1 policy_ref dep_ref inline_ref directory args panics requested
    skills_checkout "$strict_ref"
    resolve_contract "$gate/.github/workflows/strict-rust.yml"
    local -a strict_inputs=(rust-toolchain working-directory cargo-args rust-targets checkout-submodules apt-packages ban-python-outside-ci python-ci-paths allow-test-panics dependency-quality)
    if jq -e '.inputs | has("rustflags")' <<<"$contract" >/dev/null; then
        strict_inputs+=(rustflags)
        export RUSTFLAGS
        RUSTFLAGS=$(effective_rustflags "$(input rustflags)")
    fi
    only_inputs "${strict_inputs[@]}"
    policy_ref=$(reference codeandsolder/ci-workflows/.github/actions/resolve-rust-toolchain)
    shared_checkout "$policy_ref"
    for action in workflow-concurrency-policy rust-ci-sccache-policy; do
        [[ "$(reference "codeandsolder/ci-workflows/.github/actions/$action")" == "$policy_ref" ]] ||
            fail "mixed strict policy references: $action"
    done
    requested=$(input rust-toolchain)
    compiler "$requested"
    require_input checkout-submodules false
    require_input rust-targets ""
    directory=$(input working-directory)
    args=$(input cargo-args)
    panics=$(input allow-test-panics)
    if [[ "$preflight" == false ]]; then
        native_prerequisites "$(input apt-packages)"
        strict_policy "$strict_ref"
    elif [[ -n "$(input apt-packages)" ]]; then
        fail "provision declared host packages before local CI"
    fi
    if [[ "$(input dependency-quality)" == true ]]; then
        dep_ref=$(jq -r '.references["codeandsolder/ci-workflows/.github/workflows/rust-dependency-gate.yml"] // ""' <<<"$contract")
        inline_ref=$(jq -r '.references["codeandsolder/ci-workflows/.github/actions/rust-dependency-quality"] // ""' <<<"$contract")
        if [[ -n "$dep_ref" && -z "$inline_ref" ]]; then
            (shared_checkout "$dep_ref"; if [[ "$preflight" == false ]]; then metadata_dependencies "$(jq -cn --arg d "$directory" '[$d]')"; fi)
        elif [[ -n "$inline_ref" && -z "$dep_ref" ]]; then
            (shared_checkout "$inline_ref"; if [[ "$preflight" == false ]]; then dependencies "$(jq -cn --arg d "$directory" '[$d]')"; fi)
        else
            fail "ambiguous or unavailable strict dependency contract"
        fi
    fi
    if [[ "$preflight" == true ]]; then return; fi
    RUST_SKILLS2_WORKING_DIRECTORY="$directory" RUST_SKILLS2_CARGO_ARGS="$args" \
        RUST_SKILLS2_ALLOW_TEST_PANICS="$panics" bash "$gate/scripts/strict_clippy.sh" --toolchain "$RUSTUP_TOOLCHAIN"
}
clone_job() {
    bash "$shared/.github/scripts/run-clone-regression.sh" "$root" "$scratch/clones-$ref" "$base" ""
}
source_job() {
    local manifest="$scratch/languages-$ref.json" binary channel
    local -a format
    resolve_contract "$shared/.github/workflows/source-quality.yml"
    local ban_javascript=false clone_regression=false
    local -a quality_inputs=(java shell shell-format javascript wgsl python-quality)
    # The local adapter executes the exact pinned provider contract. Older
    # immutable workflow revisions predate this input; do not invent it.
    if jq -e '.inputs | has("ban-javascript")' <<<"$contract" >/dev/null; then
        quality_inputs+=(ban-javascript)
        ban_javascript=$(input ban-javascript)
    fi
    if jq -e '.inputs | has("clone-regression")' <<<"$contract" >/dev/null; then
        quality_inputs+=(clone-regression)
        clone_regression=$(input clone-regression)
    fi
    local toml_format=false spelling=false static_command=''
    if jq -e '.inputs | has("toml-format")' <<<"$contract" >/dev/null; then
        quality_inputs+=(toml-format spelling command)
        toml_format=$(input toml-format)
        spelling=$(input spelling)
        static_command=$(input command)
    fi
    if jq -e '.inputs | has("candidate-tool-bundle-digest")' <<<"$contract" >/dev/null; then
        quality_inputs+=(candidate-tool-bundle-digest)
        require_input candidate-tool-bundle-digest ""
    fi
    only_inputs "${quality_inputs[@]}"
    if [[ "$preflight" == true ]]; then return; fi
    if [[ "$toml_format" == true || "$spelling" == true || -n "$static_command" ]]; then
        bash "$shared/scripts/static-quality.sh" "$root" "$scratch/static-$ref" "$toml_format" "$spelling" "$static_command"
    fi
    if [[ "$clone_regression" == true ]]; then
        clone_job
    fi
    if [[ "$ban_javascript" == true ]]; then
        bash "$shared/.github/actions/no-javascript/check.sh" "$root"
    fi
    (cd "$root" && bash "$shared/policy-wasm/host.sh" detect-languages "$manifest")
    if [[ "$(input java)" == true ]] && jq -e .has_java "$manifest" >/dev/null; then fail "Java quality host adapter unavailable"; fi
    if [[ "$(input shell)" == true ]] && jq -e .has_shell "$manifest" >/dev/null; then
        binary=$(quality_tool shellcheck)
        bash "$shared/policy-wasm/host.sh" run-quality shellcheck "$manifest" "$binary"
        binary=$(quality_tool shfmt)
        format=()
        if [[ "$(input shell-format)" == true ]]; then format=(--format); fi
        bash "$shared/policy-wasm/host.sh" run-quality shfmt "$manifest" "$binary" "${format[@]}"
    fi
    if [[ "$ban_javascript" == false && "$(input javascript)" == true ]] && jq -e .has_javascript "$manifest" >/dev/null; then
        binary=$(quality_tool oxlint)
        bash "$shared/policy-wasm/host.sh" run-quality javascript "$manifest" "$binary"
    fi
    if [[ "$(input python-quality)" == true ]] && jq -e .has_python "$manifest" >/dev/null; then
        skills_checkout "$(reference codeandsolder/rust-skills2/.github/actions/python-strict)"
        RUST_SKILLS2_BAN_PYTHON_OUTSIDE_CI=false bash "$gate/scripts/strict_python.sh"
    fi
    if [[ "$(input wgsl)" == true ]] && jq -e .has_wgsl "$manifest" >/dev/null; then
        if jq -e '.inputs | has("candidate-tool-bundle-digest")' <<<"$contract" >/dev/null; then
            binary=$(quality_tool wgsl-quality)
            "$binary" "$root" "$manifest"
        else
            : "${RUSTC_WRAPPER:?managed sccache required}"
            [[ -f "$shared/policy-wasm/toolchain.sh" ]] || fail "pinned source-quality provider lacks the WGSL compiler contract"
            channel=$(bash "$shared/policy-wasm/toolchain.sh" "$shared/policy-wasm/module.json" resolve routine "" "$root" "$shared")
            rustc "+$channel" --version
            cargo "+$channel" run --locked --manifest-path "$shared/languages/wgsl/Cargo.toml" --target-dir "$scratch/wgsl-$ref" -- "$root" "$manifest"
        fi
    fi
}
# Shared strict-suite phases accept an explicit immutable policy checkout.
# Keep both provider archives outside the caller's Git workspace.
strict_scope_phase() {
    local phase=$1
    GITHUB_OUTPUT="$strict_output" bash "$shared/policy-wasm/host.sh" strict-suites "$phase" "$gate" "$STRICT_SUITES"
}
strict_scope_prepare() {
    local strict_ref
    strict_ref=$(jq -er '.checkouts[".rust-skills2-gate"] | select(.repository == "codeandsolder/rust-skills2") | .revision | strings' <<<"$contract")
    skills_checkout "$strict_ref"
    strict_output=$(mktemp "$scratch/strict-output.XXXXXXXX")
    strict_scope_phase prepare
    strict_policy "$strict_ref"
}
strict_scope_dependencies() {
    local directories
    strict_scope_phase dependency-directories
    directories=$(sed -n 's/^directories=//p' "$strict_output")
    [[ -n "$directories" ]]
    if [[ "$directories" != '[]' ]]; then dependencies "$directories"; fi
}
strict_scope_compile() {
    local plan
    plan=$(sed -n 's/^plan-dir=//p' "$strict_output")
    [[ -n "$plan" ]]
    STRICT_PLAN_DIR="$plan" strict_scope_phase compile
}
# Invoke the pinned shared test driver rather than a second test selection
# implementation. Keep only the baseline DB and installed tools in the
# repository's Git common directory; the campaign owns build lifetime.
test_suite_job() {
    local driver="$shared/policy-wasm/host.sh" output paths binary plan path store directory status=0
    store="$(git rev-parse --path-format=absolute --git-common-dir)/ci-workflows-test-impact"
    mkdir -p "$store"
    (
        flock -x 9
        bash "$shared/.github/actions/install-rust-toolchain/install.sh" "$RUSTUP_TOOLCHAIN" llvm-tools-preview "" false
        output=$(mktemp "$scratch/test-suite-output.XXXXXXXX")
        paths=$(mktemp "$scratch/test-suite-paths.XXXXXXXX")
        GITHUB_OUTPUT="$output" TEST_SUITES="$1" TEST_PHASE=full bash "$driver" impact prepare "$store/baselines"
        plan=$(sed -n 's/^plan=//p' "$output")
        [[ -f "$plan" ]] || fail "missing test-suite plan"
        binary=$(bash "$shared/languages/tools/install.sh" cargo-nextest "$store/tools/nextest")
        directory=$(dirname "$binary")
        export PATH="$directory:$PATH"
        GITHUB_PATH="$paths" TEST_PHASE=full bash "$driver" impact install "$store/tools/collector"
        while IFS= read -r path; do
            [[ -d "$path" ]] || fail "invalid collector installation path"
            export PATH="$path:$PATH"
        done <"$paths"
        TEST_SUITE_PLAN="$plan" bash "$driver" impact execute || status=$?
        TEST_SUITE_PLAN="$plan" bash "$driver" impact summarize || echo "local CI: advisory coverage summary unavailable" >&2
        return "$status"
    ) 9>"$store/lock"
}

plain_suite_job() {
    local binary
    binary=$(quality_tool cargo-nextest)
    PATH="$(dirname "$binary"):$PATH" bash "$shared/policy-wasm/host.sh" plain-suites "$1"
}

effective_rustflags() {
    local flags=$1
    if [[ "$flags" == auto ]]; then
        [[ $(uname -m) == x86_64 ]] || fail "auto Rust flags require supported native architecture"
        flags="-C target-cpu=x86-64-v2"
    fi
    printf '%s' "$flags"
}

rust_job() {
    local flags command prepare strict_output directories test_suites
    resolve_contract "$shared/.github/workflows/rust-sccache.yml"
    local -a native_inputs=(prepare-command command rust-toolchain validation-tier uv-version node-version rust-components rust-targets rustflags runner timeout-minutes cache-execution sccache-cache-scope sccache-cache-size-mib dependency-directories strict-suites ban-python-outside-ci python-ci-paths checkout-submodules apt-packages test-suites isolate-public-sccache-server test-phase test-artifact-group test-shard-count test-shard-index test-archive-assets test-dependencies-succeeded)
    local native_action=''
    if jq -e '.inputs | has("native-action-manifest")' <<<"$contract" >/dev/null; then
        native_inputs+=(native-action-manifest)
        native_action=$(input native-action-manifest)
    fi
    local plain_suites=''
    if jq -e '.inputs | has("plain-test-suites")' <<<"$contract" >/dev/null; then
        native_inputs+=(plain-test-suites)
        plain_suites=$(input plain-test-suites)
    fi
    local ci_tools='' wasm_bindgen_lockfile='' affected_package='' runtime_packages=true
    if jq -e '.inputs | has("ci-tools")' <<<"$contract" >/dev/null; then
        native_inputs+=(ci-tools wasm-bindgen-lockfile affected-package runtime-packages)
        runtime_packages=$(input runtime-packages)
        ci_tools=$(input ci-tools)
        wasm_bindgen_lockfile=$(input wasm-bindgen-lockfile)
        affected_package=$(input affected-package)
    fi
    # Hosted restoration is a transport optimization only. Caller commands
    # own digest verification and use the same persistent reference path locally.
    if jq -e '.inputs | has("reference-input-cache-glob")' <<<"$contract" >/dev/null; then
        native_inputs+=(reference-input-cache-glob)
        local cache_glob
        cache_glob=$(input reference-input-cache-glob)
        if [[ -n "$cache_glob" ]]; then
            bash "$shared/policy-wasm/host.sh" reference-glob "$cache_glob" || fail "reference cache glob must match repository files"
        fi
    fi
    local changed_commands=''
    if jq -e '.inputs | has("changed-commands")' <<<"$contract" >/dev/null; then
        native_inputs+=(changed-commands)
        changed_commands=$(input changed-commands)
    fi
    # Artifact publication is hosted-only; local validation keeps its files.
    if jq -e '.inputs | has("failure-artifact-path")' <<<"$contract" >/dev/null; then
        native_inputs+=(failure-artifact-path failure-artifact-name)
    fi
    only_inputs "${native_inputs[@]}"
    require_input validation-tier routine
    require_input cache-execution native
    require_input checkout-submodules false
    test_suites=$(input test-suites)
    # This local planner does not implement the artifact/matrix graph; never
    # silently accept an execution phase it cannot reproduce.
    require_input test-phase full
    require_input test-artifact-group ""
    require_input test-shard-count 1
    require_input test-shard-index 0
    require_input test-archive-assets '[]'
    require_input test-dependencies-succeeded false
    require_input uv-version ""
    require_input node-version ""
    require_input isolate-public-sccache-server false
    case "$(input runner)" in
        ubuntu-24.04|ubuntu-26.04) [[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || fail "native Linux x86_64 host required" ;;
        *) fail "unsupported native runner: $(input runner)" ;;
    esac
    local STRICT_SUITES STRICT_TOOLCHAIN
    STRICT_SUITES=$(input strict-suites)
    STRICT_TOOLCHAIN=$RUSTUP_TOOLCHAIN
    export STRICT_SUITES STRICT_TOOLCHAIN
    directories=$(input dependency-directories)
    if [[ -n "$STRICT_SUITES" && -n "$directories" ]]; then fail "strict suites already derive dependency directories"; fi
    if [[ -n "$STRICT_SUITES" && "$preflight" == false ]]; then strict_scope_prepare; fi
    if [[ -n "$STRICT_SUITES" && "$preflight" == true ]]; then
        local strict_ref
        strict_ref=$(jq -er '.checkouts[".rust-skills2-gate"] | select(.repository == "codeandsolder/rust-skills2") | .revision | strings' <<<"$contract")
        skills_checkout "$strict_ref"
    fi
    compiler "$(input rust-toolchain)"
    local component installed requested_components host canonical
    local -a component_list
    requested_components=$(input rust-components)
    IFS=', ' read -r -a component_list <<<"$requested_components"
    if (("${#component_list[@]}")); then
        installed=$(rustup component list --toolchain "$RUSTUP_TOOLCHAIN" --installed)
        host=$(rustc +"$RUSTUP_TOOLCHAIN" -vV | sed -n 's/^host: //p')
        [[ -n "$host" ]] || fail "unknown Rust compiler host"
        for component in "${component_list[@]}"; do
            [[ "$component" =~ ^[a-zA-Z0-9_-]+$ ]] || fail "invalid Rust component: $component"
            canonical=${component%-preview}
            if ! awk -v canonical="$canonical" -v component="$component" -v host="$host" '$0 == canonical || $0 == canonical "-" host || $0 == component || $0 == component "-" host { found=1 } END { exit !found }' <<<"$installed"; then
                fail "requested Rust component not installed: $component"
            fi
        done
    fi
    prepare=$(input prepare-command)
    command=$(input command)
    if [[ -n "$affected_package" ]]; then
        [[ -z "$STRICT_SUITES$directories$test_suites$plain_suites$native_action$changed_commands" && -n "$command" ]] || fail "affected-package requires command-only validation"
        local scope
        scope=$(bash "$shared/policy-wasm/host.sh" cargo-package-scope "$affected_package" "$base" "$head")
        if [[ "$scope" == false ]]; then
            printf 'Cargo package %s unaffected; skipped compilation.\n' "$affected_package"
            return
        fi
    fi
    local target installed_targets
    local -a target_list
    read -r -a target_list <<< "$(input rust-targets)"
    if ((${#target_list[@]})); then
        installed_targets=$(rustup target list --installed --toolchain "$RUSTUP_TOOLCHAIN")
        for target in "${target_list[@]}"; do
            if ! grep -Fxq -- "$target" <<<"$installed_targets"; then
                fail "requested Rust target not installed: $target"
            fi
        done
    fi
    # Hosted setup-sccache exposes both aliases to caller commands. Use
    # the existing managed compiler wrapper for C/C++ parity tools too.
    export SCCACHE_BIN="$RUSTC_WRAPPER"
    flags=$(effective_rustflags "$(input rustflags)")
    # Require one unambiguous routine native compiler configuration.
    if [[ -n "$native_context" ]]; then
        local context
        context=$(jq -cn --arg base "$base" --arg head "$head" --arg branch "$branch" \
            --arg compiler "$RUSTUP_TOOLCHAIN" --arg flags "$flags" \
            --arg target "$CARGO_TARGET_DIR" --arg build "${CARGO_BUILD_BUILD_DIR:-}" \
            '{base:$base,head:$head,branch:$branch,compiler:$compiler,rustflags:$flags,target_dir:$target,build_dir:$build}')
        if [[ -f "$scratch/native-context.json" ]]; then
            [[ $(<"$scratch/native-context.json") == "$context" ]] || fail "conflicting routine native build contexts"
        else
            printf '%s\n' "$context" >"$scratch/native-context.json"
        fi
    fi
    [[ -n "$command" || -n "$changed_commands" || -n "$prepare" || -n "$STRICT_SUITES" || -n "$test_suites" || -n "$plain_suites" || -n "$native_action" ]] || fail "empty Rust validation operation"
    export RUSTFLAGS="$flags"
    if [[ "$preflight" == true ]]; then
        [[ -z "$(input apt-packages)" ]] || fail "provision declared host packages before local CI"
        return
    fi
    if [[ -n "$STRICT_SUITES" ]]; then
        strict_scope_dependencies
        if [[ -z "$prepare" ]]; then strict_scope_phase preflight; fi
    elif [[ -n "$directories" ]]; then
        dependencies "$directories"
    fi
    if [[ "$runtime_packages" == true ]]; then
        native_prerequisites "$(input apt-packages)"
    else
        [[ -z "$(input apt-packages)" ]] || fail "provision declared host packages before local CI"
    fi
    local tool_path
    if [[ -n "$ci_tools" ]]; then
        local -a tools
        read -r -a tools <<< "$ci_tools"
        tool_path=$(bash "$shared/scripts/install-ci-tools.sh" "$scratch/extra-tools-$ref" "${tools[@]}")
        export PATH="$tool_path:$PATH"
    fi
    if [[ -n "$wasm_bindgen_lockfile" ]]; then
        tool_path=$(bash "$shared/scripts/install-wasm-bindgen.sh" "$wasm_bindgen_lockfile" "$scratch/wasm-bindgen-$ref")
        export PATH="$tool_path:$PATH"
    fi
    # Actions uses separate shells for the preparation and validation steps.
    # Do not let a preparation cd, shell option or exit skip the actual tests.
    if [[ -n "$prepare" ]]; then bash -euo pipefail -c "$prepare"; fi
    if [[ -n "$STRICT_SUITES" ]]; then
        if [[ -n "$prepare" ]]; then strict_scope_phase preflight; fi
        strict_scope_compile
    fi
    if [[ -n "$test_suites" ]]; then test_suite_job "$test_suites"; fi
    if [[ -n "$plain_suites" ]]; then plain_suite_job "$plain_suites"; fi
    if [[ -n "$native_action" ]]; then bash "$shared/scripts/native-command-action.sh" "$native_action" native; fi
    if [[ -n "$command" ]]; then bash -euo pipefail -c "$command"; fi
    if [[ -n "$changed_commands" ]]; then
        bash "$shared/policy-wasm/host.sh" changed-validation commits "$base" "$head" "$changed_commands"
    fi
}
# Resolve and execute one immutable job in a separate scratch namespace.
# Native jobs retain the original target so the focused check can reuse it;
# independent strict work cannot contend on that Cargo target's lock.
local_ci_run_job() {
    local entry=$1 scratch=$2 jobs=$3
    local ref id kind
    ref=$(jq -er .ref <<<"$entry")
    id=$(jq -er .id <<<"$entry")
    kind=$(jq -er .kind <<<"$entry")
    export RUNNER_TEMP="$scratch" GITHUB_STEP_SUMMARY="$scratch/summary.md"
    export CARGO_BUILD_JOBS="$jobs"
    if [[ "$kind" == strict-rust ]]; then
        export CARGO_TARGET_DIR="$scratch/target" CARGO_BUILD_BUILD_DIR="$scratch/target"
        mkdir -p "$CARGO_TARGET_DIR"
    fi
    echo "local CI: $id ($kind) @ $ref"
    if [[ "$kind" == strict-rust ]]; then
        strict_job "$ref"
        return
    fi
    shared_checkout "$ref"
    case "$kind" in
        source-quality) source_job ;;
        clone-regression)
            resolve_contract "$shared/.github/workflows/clone-regression.yml"
            only_inputs
            if [[ "$preflight" == true ]]; then return; fi
            clone_job
            ;;
        quarantine)
            # The local branch-push plan owns the exact comparison SHA.
            [[ "$(jq -c .options <<<"$entry")" == '{}' ]] || fail "noncanonical quarantine override"
            if [[ "$preflight" == true ]]; then return; fi
            bash "$shared/policy-wasm/host.sh" quarantine "$base" 72 auto
            ;;
        workflow-concurrency)
            resolve_contract "$shared/.github/workflows/workflow-concurrency.yml"
            only_inputs runner
            require_input runner auto
            if [[ "$preflight" == true ]]; then return; fi
            bash "$shared/policy-wasm/run.sh" "$shared/policy-wasm/module.json" concurrency "$root"
            binary=$(quality_tool actionlint)
            bash "$shared/languages/actionlint/run.sh" "$root" "$binary" "$shared/languages/actionlint/actionlint.yaml"
            ;;
        rust-dependency-gate)
            resolve_contract "$shared/.github/workflows/rust-dependency-gate.yml"
            only_inputs working-directories checkout-submodules
            require_input checkout-submodules false
            if [[ "$preflight" == true ]]; then return; fi
            metadata_dependencies "$(input working-directories)"
            ;;
        rust-sccache) rust_job ;;
        merge-gate)
            resolve_contract "$shared/.github/workflows/merge-gate.yml"
            only_inputs needs-json expected-results
            if [[ "$preflight" == true ]]; then return; fi
            NEEDS_JSON="$(input needs-json)" EXPECTED_RESULTS="$(input expected-results)" jq -cn 'env | {needs: .NEEDS_JSON, expected: .EXPECTED_RESULTS}' |
                bash "$shared/policy-wasm/run.sh" "$shared/policy-wasm/module.json" merge-gate "$root"
            ;;
        *) fail "unsupported invocation: $kind" ;;
    esac
}

local_ci_finish_job() {
    local entry=$1 job_directory=$2 status=$3 id
    id=$(jq -er .id <<<"$entry") || return
    if [[ -f "$job_directory/summary.md" ]]; then
        cat "$job_directory/summary.md" >>"$scratch/summary.md" || return
    fi
    ((status == 0)) || return "$status"
    if [[ -f "$job_directory/native-context.json" ]]; then
        if [[ -f "$scratch/native-context.json" ]]; then
            [[ $(<"$scratch/native-context.json") == $(<"$job_directory/native-context.json") ]] ||
                { echo "local CI: conflicting routine native build contexts" >&2; return 2; }
        else
            cp "$job_directory/native-context.json" "$scratch/native-context.json" || return
        fi
    fi
    jq --arg id "$id" '.[$id]=true' "$scratch/results.json" >"$scratch/results.tmp" || return
    mv "$scratch/results.tmp" "$scratch/results.json"
}

# The plan's independent jobs can overlap; reserve compiler slots separately
# from metadata/source-only jobs. Source quality may compile the WGSL tool.
source_compiles=false
if [[ -n $(git ls-files -- '*.wgsl') ]]; then source_compiles=true; fi
# shellcheck source=scripts/local-ci-schedule.sh
source "$provider/scripts/local-ci-schedule.sh"
schedule_local_ci_jobs "$scratch/plan.json" "$scratch" "${CARGO_BUILD_JOBS:-$(nproc)}" "$source_compiles"

clean_candidate
if [[ "$preflight" == true ]]; then
    # Never emit a success receipt or full-plan validation evidence for a
    # metadata-only run. Native-context uniqueness is still checked.
    if [[ -n "$native_context" ]]; then
        [[ -f "$scratch/native-context.json" ]] || fail "no routine native build context"
    fi
    printf 'Local CI invocation preflight passed.\n'
    exit
fi
jq -n --arg compiler "$compiler_channel" --slurpfile plan "$scratch/plan.json" --slurpfile results "$scratch/results.json" \
    '{plan:$plan[0],base:$plan[0].base,head:$plan[0].head,compiler:(if $compiler=="" then null else $compiler end),results:$results[0]}' >"$scratch/report.json"
bash "$planner" --module "$module" ci-plan verify "$scratch/report.json"
if [[ -n "$native_context" ]]; then
    [[ -f "$scratch/native-context.json" ]] || fail "no routine native build context"
    # Emit only after every required job and exact-plan verification passed.
    (set -o noclobber; cat "$scratch/native-context.json" >"$native_context")
fi
