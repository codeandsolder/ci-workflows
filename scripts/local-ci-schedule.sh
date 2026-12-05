#!/usr/bin/env bash
# Execute the already-verified provider plan. The scheduler only assigns
# resources and honors its explicit dependency graph; it never selects jobs.
# Callback local_ci_run_job ENTRY DIRECTORY CARGO_JOBS runs in a subshell.
# Callback local_ci_finish_job ENTRY DIRECTORY STATUS consumes its evidence.
schedule_local_ci_jobs() {
    local plan=$1 directory=$2 budget=$3 source_compiles=$4
    local entry id kind index pid finished rc dep ready weight
    local compiler_count=0 remaining=0
    local running_compilers=0 running_policies=0 running_native=0 failed=0
    local -a entries=() ids=() kinds=() compiler=() state=() starts=() dependencies=()
    local -A indices=() active=()
    [[ "$budget" =~ ^[1-9][0-9]{0,8}$ ]] || return 2
    mapfile -t entries < <(jq -c '.jobs[]' "$plan")
    for index in "${!entries[@]}"; do
        entry=${entries[index]}
        id=$(jq -er .id <<<"$entry")
        kind=$(jq -er .kind <<<"$entry")
        ids[index]=$id
        kinds[index]=$kind
        indices[$id]=$index
        dependencies[index]=$(jq -r '.needs[]' <<<"$entry")
        state[index]=pending
        compiler[index]=0
        if [[ "$kind" == strict-rust || "$kind" == rust-sccache || ( "$kind" == source-quality && "$source_compiles" == true ) ]]; then
            compiler[index]=1
            ((compiler_count+=1))
        fi
        ((remaining+=1))
    done
    # Native Rust jobs share the exact target and focused-build receipt.
    # Strict jobs have separate disposable targets, so they can overlap.
    # Keep one aggregate compiler-job budget even when two Cargo jobs run.
    local slots=1
    if ((budget >= 2 && compiler_count >= 2)); then slots=2; fi
    local share=$((budget / slots))
    while ((remaining > 0)); do
        for index in "${!entries[@]}"; do
            [[ ${state[index]} == pending ]] || continue
            if ((failed)); then
                state[index]=blocked
                ((remaining-=1)) || true
                continue
            fi
            ready=true
            while IFS= read -r dep; do
                [[ -n "$dep" ]] || continue
                [[ -v 'indices[$dep]' ]] || return 2
                if [[ ${state[${indices[$dep]}]} != passed ]]; then ready=false; break; fi
            done <<<"${dependencies[index]}"
            [[ "$ready" == true ]] || continue
            kind=${kinds[index]}
            weight=1
            if ((compiler[index])); then
                ((running_compilers < slots)) || continue
                if [[ "$kind" == rust-sccache ]] && ((running_native)); then continue; fi
                weight=$share
                if ((compiler_count == 1 && running_compilers == 0)); then weight=$budget; fi
                ((running_compilers+=1))
                if [[ "$kind" == rust-sccache ]]; then ((running_native+=1)); fi
            else
                ((running_policies < 3)) || continue
                ((running_policies+=1))
            fi
            state[index]=running
            starts[index]=$SECONDS
            mkdir -p "$directory/job-$index"
            printf 'local CI start: %s (%s, cargo jobs %s) at +%ss\n' "${ids[index]}" "$kind" "$weight" "$SECONDS"
            (
                set -e
                trap 'printf "%s\n" "$SECONDS" >"$directory/job-$index/completed"' EXIT
                local_ci_run_job "${entries[index]}" "$directory/job-$index" "$weight"
            ) </dev/null >"$directory/job-$index/output.log" 2>&1 &
            active[$!]=$index
        done
        if ((${#active[@]} == 0)); then
            ((remaining == 0)) && break
            echo "local CI: no runnable jobs in verified plan" >&2
            return 2
        fi
        # wait -n may find no unwaited live process if every child has
        # already finished. Bash still retains each individual exit status.
        finished=''
        rc=0
        wait -n -p finished "${!active[@]}" 2>/dev/null || rc=$?
        if [[ -z "${finished:-}" ]]; then
            for pid in "${!active[@]}"; do finished=$pid; break; done
            rc=0
            wait "$finished" || rc=$?
        fi
        index=${active[$finished]}
        unset 'active[$finished]'
        kind=${kinds[index]}
        if ((compiler[index])); then
            ((running_compilers-=1)) || true
            ((compiler_count-=1)) || true
            if [[ "$kind" == rust-sccache ]]; then ((running_native-=1)) || true; fi
        else
            ((running_policies-=1)) || true
        fi
        ((remaining-=1)) || true
        local completed=$SECONDS
        if [[ -f "$directory/job-$index/completed" ]]; then completed=$(<"$directory/job-$index/completed"); fi
        printf 'Timing: local CI job %s %ss (exit %s, completed +%ss)\n' "${ids[index]}" "$((completed-starts[index]))" "$rc" "$completed"
        cat "$directory/job-$index/output.log"
        if ! local_ci_finish_job "${entries[index]}" "$directory/job-$index" "$rc"; then rc=1; fi
        if ((rc == 0)); then state[index]=passed; else state[index]=failed; failed=1; fi
    done
    ((failed == 0))
}
