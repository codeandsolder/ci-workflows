import { mkdtempSync, mkdirSync, rmSync, symlinkSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { parseAdvisoryOutput, parseMacheteOutput, summarize, workspaceDirectories } from './run.mjs';
const cleanAnoint = { findings: [], packages: 1, version: '0.4.1', failed: false };

test('RustSec JSON diagnostics and warnings are counted', () => {
  const json = [
    { type: 'diagnostic', fields: { severity: 'error', code: 'vulnerability', message: 'affected crate' } },
    { type: 'diagnostic', fields: { severity: 'warning', code: 'yanked', message: 'yanked version' } },
    { type: 'log', fields: { level: 'INFO', message: 'auditing' } },
  ].map(JSON.stringify).join('\n');
  const report = parseAdvisoryOutput(json, 1);
  assert.equal(report.findings.length, 2);
  assert.equal(report.failed, false);
  assert.match(summarize(report, { findings: [], failed: false }, cleanAnoint), /Review advisories/);
});

test('cargo-deny errors are not silently reported clean', () => {
  const parsed = parseAdvisoryOutput(JSON.stringify({ type: 'log', fields: { level: 'ERROR', message: 'database unreachable' } }), 1);
  assert.equal(parsed.failed, true);
  assert.match(summarize(parsed, { findings: [], failed: false }, cleanAnoint), /Unavailable/);
});

test('cargo machete JSON flags candidates but does not enforce removal', () => {
  const parsed = parseMacheteOutput(JSON.stringify({ crates: [{ package_name: 'app', manifest_path: '/x/Cargo.toml', unused: ['foo'], ignored_used: [] }] }), 1);
  assert.equal(parsed.failed, false);
  assert.deepEqual(parsed.findings.map((x) => x.dependency), ['foo']);
  assert.match(summarize({ findings: [], failed: false }, parsed, cleanAnoint), /Potentially unused dependencies/);
});

test('cargo machete empty results and invalid diagnostics', () => {
  assert.deepEqual(parseMacheteOutput('{}', 0), { findings: [], failed: false });
  assert.equal(parseMacheteOutput('{}', 1).failed, true);
  assert.equal(parseMacheteOutput('broken', 2).failed, true);
});

test('workspace batch is canonical, ordered, and deduplicated', t => {
  const root = mkdtempSync(join(tmpdir(), 'dependency-workspaces-'));
  t.after(() => rmSync(root, {recursive:true,force:true}));
  mkdirSync(join(root,'a'));
  mkdirSync(join(root,'b'));
  symlinkSync(join(root,'a'), join(root,'alias'));
  assert.deepEqual(workspaceDirectories('["a","b","a","alias","."]',root), ['a','b','.']);
  symlinkSync(tmpdir(), join(root,'escape'));
  assert.throws(() => workspaceDirectories('["escape"]',root), /escapes/);
  for (const input of ['[]','["../outside"]','[1]','["/"]','null']) {
    assert.throws(() => workspaceDirectories(input,root));
  }
});

test('failed local scanner reports the actual diagnostic and keeps raw artifacts', t => {
  const root = mkdtempSync(join(tmpdir(), 'dependency-failure-'));
  t.after(() => rmSync(root, {recursive:true,force:true}));
  writeFileSync(join(root, 'Cargo.toml'), '[workspace]\n');
  const binary = join(root, 'cargo-anoint');
  const reportRoot = join(root, 'rust-dependency-quality');
  const invoke = () => spawnSync(process.execPath, [
    fileURLToPath(new URL('./run.mjs', import.meta.url))
  ], {
    cwd: root,
    encoding: 'utf8',
    env: {
      ...process.env,
      GITHUB_WORKSPACE: root,
      RUNNER_TEMP: root,
      GITHUB_STEP_SUMMARY: join(root, 'summary'),
      DEPENDENCY_DIRECTORIES: '["."]',
      DEPENDENCY_ANOINT_BINARY: binary,
      DEPENDENCY_SCANNERS_INSTALLED: 'false',
    },
  });
  const diagnostic = 'error: failed to download dependency in offline mode';
  writeFileSync(binary, '#!/usr/bin/env bash\nprintf "%s\\n" "' + diagnostic + '" >&2\nexit 101\n', {mode:0o755});
  const result = invoke();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /cargo-anoint unavailable or invalid report: exit 101/);
  assert(result.stderr.includes(diagnostic));
  const raw = JSON.parse(readFileSync(join(reportRoot,'workspace-0','results.json'),'utf8'));
  assert.equal(raw.anointExitCode, 101);
  assert(raw.anointStderr.includes(diagnostic));

  writeFileSync(binary, '#!/usr/bin/env bash\nprintf "%s\\n" broken\n', {mode:0o755});
  const invalid = invoke();
  assert.notEqual(invalid.status, 0);
  assert.match(invalid.stderr, /invalid workspace JSON report/);
});
