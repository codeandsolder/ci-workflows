import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parsePlainSuites, runPlainSuites } from './plain-test-suites.mjs';

test('full native test scope preserves exact compile, ignored, and doctest selectors', () => {
  const root = mkdtempSync(join(tmpdir(), 'plain-suite-'));
  try {
    mkdirSync(join(root, 'nested'));
    writeFileSync(join(root, 'nested', 'Cargo.toml'), '');
    const cargo = ['--workspace', '--locked', '--all-targets', '--config', 'target.runner="reference runner"'];
    const doc = ['--workspace', '--locked'];
    const scope = parsePlainSuites(JSON.stringify([{name:'native', directory:'nested', cargo,
      'ignored-filter':'binary(=reference)', doctests:doc}]), root)[0];
    assert.deepEqual(scope.cargo, cargo);
    assert.deepEqual(scope.doctests, doc);
    assert.equal(scope.ignored, 'binary(=reference)');
    assert.equal(scope.cwd, join(root, 'nested'));
  } finally { rmSync(root, {recursive:true, force:true}); }
});

test('reject ambiguous selection or paths and unpinned Cargo resolution', () => {
  const root = mkdtempSync(join(tmpdir(), 'plain-suite-invalid-'));
  try {
    writeFileSync(join(root, 'Cargo.toml'), '');
    symlinkSync(tmpdir(), join(root, 'escape'));
    const invalid = [
      {cargo:['--workspace']}, {cargo:['--locked', '--no-run']},
      {cargo:['--locked', '--message-format=json']}, {cargo:['--locked', '--']},
      {cargo:['--locked', '--features']}, {cargo:['--locked', '--target-dir', '/tmp']},
      {directory:'../'}, {directory:'escape'}, {'ignored-filter':42}, {unknown:true},
      {doctests:['--workspace']},
    ];
    for (const value of invalid) {
      assert.throws(() => parsePlainSuites(JSON.stringify([{name:'invalid', ...value}]), root));
    }
    assert.throws(() => parsePlainSuites('[{"name":"same"},{"name":"same"}]', root));
  } finally { rmSync(root, {recursive:true, force:true}); }
});

test('binary metadata and execution share a job-owned build directory', () => {
  const root = mkdtempSync(join(tmpdir(), 'plain-suite-build-'));
  try {
    writeFileSync(join(root, 'Cargo.toml'), '');
    const target = join(root, 'target');
    const spec = '[{"name":"native","cargo":["--locked"]}]';
    const calls = [];
    const spawn = (cmd, args, options) => {
      calls.push({cmd, args, options});
      return {status: 0};
    };
    runPlainSuites(spec, root, spawn, {RUSTC_WRAPPER:'/managed/sccache', CARGO_TARGET_DIR:target});
    assert.equal(calls.at(-1).options.env.CARGO_BUILD_BUILD_DIR, target);
    const explicit = join(root, 'build');
    runPlainSuites(spec, root, spawn, {RUSTC_WRAPPER:'/managed/sccache', CARGO_TARGET_DIR:target, CARGO_BUILD_BUILD_DIR:explicit});
    assert.equal(calls.at(-1).options.env.CARGO_BUILD_BUILD_DIR, explicit);
    assert.throws(() => runPlainSuites(spec, root, spawn, {RUSTC_WRAPPER:'/managed/sccache'}));
  } finally { rmSync(root, {recursive:true, force:true}); }
});
