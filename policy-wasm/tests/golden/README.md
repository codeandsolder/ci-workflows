# Clone-regression classifier acceptance corpus

`clone-policy.json` is a **frozen decision corpus**, recorded once from the
retired independent Python classifier before removing it. It contains 23
case configurations, filesystem/source fixtures and **complete expected
classification reports** (16 accepted and 7 deliberately rejected policies).

The acceptance cases cover nested Rust block comments, normal/raw strings,
false test attributes inside literals, `#[cfg(test)]` modules, direct
`#[test]`, async test attributes, mixed production/test clones, test-file
naming conventions, missing and escaping source files, exact 100/140-token
boundaries, custom valid thresholds, case-insensitive fingerprint
acceptances, configuration attempts to override central scanner settings,
scope-restricted scans, and preservation of unknown scanner fields.
Rejected cases check malformed, non-hex, duplicated or inadequately explained
exceptions and invalid threshold combinations.

The native Rust test creates isolated source trees and invokes the real classifier directly for every case, comparing complete JSON results to the literal snapshots. The WASI boundary smoke retains representative success and rejection fixtures, filesystem escape checks and host report serialization. The native tests run once; only actual runtime boundaries are tested across operating systems.

The separate `.github/scripts/test-clone-regression.sh` exercises the **real
pinned doppelscan binary** against Git history, including renamed clones,
test-only duplicates, cross-boundary production clones, reviewed accepts,
synthetic merge parents, shallow checkouts and corrupt archive rejection.

Do not regenerate the corpus from the Rust implementation under test.
Review source changes, intended outcomes and scanner behavior before editing
expected values. The temporary Python script used for the one-time legacy
capture lives outside this repository.
