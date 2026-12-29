# Central Renovate quarantine recheck

One hourly cold-storage systemd timer for quarantine rechecks and generated policy bundle preparation, using the existing scoped GitHub App
identity through /usr/local/bin/gh and github-app-git-credential.

This is not a release-age bypass. The script only re-runs an Actions job
after its failure log proves every new crates.io version has aged at least
72 hours, plus a 15-minute margin. The actual CI gate runs again; normal
Renovate automerge alone handles successful PRs.

Generic age validation, complete-check-set eligibility and original-attempt
checks run in the shared Rust/WASI policy module. The native Rust host retains
scoped GitHub API reads, exact state revalidation and the permitted rerun action. The service's existing Git
fast-forward step also refreshes the committed, hash-verified WASM binary and
its native runner, so no Rust compiler, Python interpreter, extra service or
deployment-time build is required.

See [portable policy contract](../../policy-wasm/RENOVATE_RECHECK.md).

- Discover nonarchived codeandsolder repositories in the GitHub App installation, excluding contribution-only Anubis and Hayro (shared policy-wasm/src/host/fleet_scope.rs).
- Inspect only open Renovate PRs at the exact current head.
- Select completed failed GitHub Actions jobs, regardless of caller-facing job name.
- Require every failed check to have only Cargo quarantine failure steps, with every reported external crate past its minimum age.
- Refuse missing timestamps, unexpected reasons, other failed jobs,
  queued/in-progress checks, changed PR heads, or repeat run attempts.
- Revalidate the PR head, job and check state immediately before mutation.
- Rerun only the specific failed job; if several failed jobs share a workflow, rerun just that workflow's failed jobs together.
- JSON-lines audit output includes crate versions and eligibility dates.
- No additional daemon, database or persistent candidate state. Scratch Git and artifact directories are removed on exit; the pinned Wasmer runtime is cached.
- Default read-only mode; --apply is required, --max caps one sweep.

## Installation on cold-storage

Run the following one time as the existing authorized operator. The source
is the merged ci-workflows main branch; the live checkout is under /srv.
The GitHub CLI must support both `gh api --allow-escape-sequences` (exact
Actions log bytes) and `gh api --paginate --slurp` (complete candidate
inventory). Debian's 2.46 package is insufficient. Cold-storage uses the
immutable upstream 2.106.1 amd64 Debian package (published 2026-12-04):

    gh_2.106.1_linux_amd64.deb
    SHA256 a59bff59fb9652db1047e4574d0cdfb8be907fbc46921edea60555b3a43abcf8

Download from the official cli/cli v2.106.1 release, verify the digest, and
install with apt. Preserve the existing /usr/local/bin/gh App wrapper; it
executes the upgraded /usr/bin/gh.

    sudo apt-get install -y unzip
    sudo install -d -o sentinelx -g sentinelx -m 0755 /srv/ci-workflows
    sudo -u sentinelx git clone --depth=1 https://github.com/codeandsolder/ci-workflows.git /srv/ci-workflows
    sudo install -m 0644 deploy/renovate-quarantine-recheck/renovate-quarantine-recheck.service /etc/systemd/system/
    sudo install -m 0644 deploy/renovate-quarantine-recheck/renovate-quarantine-recheck.timer /etc/systemd/system/
    sudo systemctl daemon-reload
    sudo systemctl enable --now renovate-quarantine-recheck.timer

If /srv/ci-workflows already exists, pull --ff-only rather than re-cloning.
Reinstall the unit and run daemon-reload when upgrading from the former Node
controller or when changing the service entrypoint.
The service updates its checkout before every run; a failed pull blocks retry.
It uses the existing GitHub App helper, not an unscoped PAT.
The unit keeps `ProtectHome=true` and `ProtectSystem=strict`; the Wasmer CLI
uses its explicit `WASMER_DIR` under the systemd-managed cache directory, not
the protected service account home. The maintenance entrypoint probes the
actual quarantine guest before issuing fleet API requests; a failed probe
reports an error without preventing the independent bundle controller.
The privileged ExecStartPre invokes the existing root-owned token-minting oneshot, so the actual fleet scanner can run under NoNewPrivileges=true with a fresh scoped credential.

## Verification and operations

    sudo -u sentinelx /usr/bin/bash /srv/ci-workflows/policy-wasm/host.sh renovate-recheck --repo=codeandsolder/sccache-deduplicated
    sudo systemctl start renovate-quarantine-recheck.service
    sudo journalctl -u renovate-quarantine-recheck.service -n 100 --no-pager
    systemctl list-timers renovate-quarantine-recheck.timer

    bash scripts/test-fleet-transport.sh

Do not deploy this timer on each runner; this is one fleet controller.


## Generated policy bundles

The same timer runs `scripts/prepare-renovate-bundles.sh` after the age
recheck, with an independent exit status. It selects only open, same-repository
Renovate PRs that modify tracked Cargo inputs (including grouped workspace
updates) or the pinned compiler and affect the policy bundle. It constructs
the exact merged source tree against reviewed main. Generated files are
derived outputs, so conflicts in their blobs do not block preparation;
conflicts in real dependency inputs do.

The controller dispatches `prepare-policy-bundles.yml` at main with the PR,
head and base SHAs. The read-only hosted job checks the exact candidate,
quarantines external versions, and builds and verifies both targets with the
canonical sccache lifecycle. It cannot publish a trusted-main compiler-cache
archive. The candidate uses only the reviewed base's bootstrap policy until
the newly compiled bundles have been generated.

The controller accepts artifacts only from the successful exact run. It reads
the four expected files from the archive without executing any candidate
code, verifies source/compiler provenance and decompressed digests, and
constructs a commit from the merged candidate tree plus those four blobs.
Immediately before mutation it revalidates the live main and PR head, then
pushes with an exact branch lease using the existing scoped App Git credential.
That push triggers ordinary independent PR validation; reviewed base policy
selects the required provider suites. It does not merge or bypass quarantine.
Already current bundles are a no-op, active runs are deduplicated, a
quarantine-held candidate receives another hourly eligibility check, and a
failed exact build is reported for investigation rather than retried forever.

Dry-run (no dispatch or push):

    sudo -u sentinelx bash /srv/ci-workflows/scripts/prepare-renovate-bundles.sh

The service supplies the existing App credential helper explicitly for
publication. The App needs Actions read/write and Contents write on
ci-workflows. Verify the unit and logs after installing the merged revision.
The local integration test uses a real Git remote and simulated GitHub API,
and runs in the existing provider contract job:

    bash scripts/test-bundle-candidate.sh
