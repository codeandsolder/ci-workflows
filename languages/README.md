# Conditional language quality modules

The reusable workflow .github/workflows/source-quality.yml uses one Linux X64 runner and the existing Git-index source detector. It runs only the modules whose sources are tracked in the caller, skipping all irrelevant language installation. Public callers use the fleet-managed Ubuntu runner; private callers use the established local-ci pool.

## Pinning and defaults

Invoke the reusable workflow as a normal job, pinned to a full merged commit SHA followed by the branch comment "# main" so Renovate can advance it.

The default checks are blocking ShellCheck for Bash/POSIX scripts, shfmt syntax parsing (also parses Zsh), a repository-wide ban on tracked JavaScript/TypeScript (Oxlint correctness only for explicit exceptions), Java PMD 7.29.0, and CPU-only Naga 30.0.2 WGSL parsing and semantic validation. Versioned binaries (ShellCheck 0.11.0, shfmt 3.14.1 and Oxlint 1.95.0) are installed in runner temp and SHA256-verified.

Optional workflow inputs:
- shell-format: true — enforce shfmt formatting, not just syntax. Enable only after normalizing each consumer.
- python-quality: true — run the existing strict rust-skills2 Ruff + ty policy for Python-first projects, without the Rust-only restriction on non-CI Python source. Rust callers already running strict Rust must not duplicate this pass.
- ban-javascript: false — explicitly permit JavaScript/TypeScript. Default true; all eight source extensions (js, mjs, cjs, jsx, ts, mts, cts, tsx) are forbidden anywhere in the caller Git index, case-insensitively, including CI and test tools. Checked-in generated files count; untracked outputs do not. This checks file types, not embedded scripts.
- javascript: false — skip Oxlint for an explicit JS/TS exception; this does not disable the ban.
- shell: false, wgsl: false, java: false — skip a module when the caller already has equivalent native checks, not as an unrecorded lint exemption.

### Maintained downstream forks

Set `upstream-baseline` to the full commit ID of the inherited upstream ancestor. The workflow fetches history and verifies that the commit is reachable from the checked-out candidate. It checks the complete tracked downstream difference, not only files in the latest PR. Renamed destinations, changes outside a dedicated downstream directory and all new tracked sources are included; deletions are not passed to file-based linters. A missing, mutable, abbreviated or unrelated baseline is an error. When advancing upstream, update this reviewed pin to the new inherited ancestor. Leaving the input empty retains full-repository source quality for first-party projects.

Every language analyzer consumes the same selected inventory. The separate default JavaScript prohibition continues to inspect the full tracked repository; a maintained fork that intentionally retains upstream JavaScript must explicitly opt out of that prohibition. WGSL additionally retains the complete tracked fragment inventory so a touched shader is validated together with its unchanged upstream dependencies. A changed composition file triggers revalidation of all remaining shaders; deletions trigger validation even when no selected WGSL file remains, so dangling composition references fail. Python Ruff and ty receive the selected manifest and verify that its entries are tracked regular files.

The detector recognizes Bash/POSIX extensions and extensionless shell shebangs. ShellCheck cannot analyze Zsh; such scripts are still parsed by shfmt. Filenames with spaces are safe, and source paths are checked against the caller root. No untracked build outputs or injected provider source are analyzed.

## Assembled WGSL modules

Many Rust applications concatenate several WGSL snippets into an actual shader module. Checking each source fragment alone is incorrect. When the caller ships composed shaders, declare ordered source groups in .github/wgsl-quality.json using this schema:

    {
      "format": 1,
      "modules": [
        {"name": "compaction", "sources": ["src/gpu_instance.wgsl", "src/compact.wgsl"]}
      ],
      "negative_tests": []
    }

All referenced sources must be Git-tracked regular files in the caller checkout. Every declared group is validated as one complete shader; any unreferenced WGSL is independently validated. Deliberately invalid fixtures can be listed under negative_tests, and must actually fail validation. There are no generic ignore globs or silent exclusions. If shader text is generated dynamically, native application tests must continue to test that generated text; this source-only gate does not replace them.

The Naga Cargo manifest declares its own empty workspace, so the checked-out policy remains independent of arbitrary caller Cargo workspaces (including root workspace lints, patches and lockfiles). A hosted regression checks this in a synthetic nested workspace. The Naga validator is locked in languages/wgsl/Cargo.lock and compiled using the existing managed sccache on stable Rust only when WGSL is present. It runs in the default debug profile, because Naga source validation does not benefit from release optimizations and those can turn a small check into minutes of compiler work. Build outputs remain in runner temp.

## GitHub Actions quality

The existing workflow-concurrency.yml reusable policy now also checks actual tracked caller workflows using actionlint 1.7.12 in the same runner. Its separate ShellCheck and Python integrations are disabled to avoid duplicated analysis. Narrow false-positive exceptions cover GitHub hosted ubuntu-26.04 and the currently unsupported reusable-workflow fields job.workflow_repository / job.workflow_sha; the local-ci runner label is explicitly known. All other expression, workflow metadata and YAML findings remain fatal.

No project C/C++ compilation, TypeScript application typechecking, runtime dependency installation, Rust lint policy or external Cargo quarantine behavior changes.
