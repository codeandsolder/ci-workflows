import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';

test('skip duplicate policy fixtures only for valid byte-identical compiler output', t => {
  const scratch = mkdtempSync(join(tmpdir(), 'policy-package-'));
  t.after(() => rmSync(scratch, {recursive: true, force: true}));
  const manifest = JSON.parse(readFileSync(new URL('./module.json', import.meta.url), 'utf8'));
  const bundled = gunzipSync(readFileSync(new URL('./module.wasm.gz', import.meta.url)));
  // A valid empty custom section produces a different module with the
  // same executable behavior. It must still be independently qualified.
  const distinct = Buffer.concat([bundled, Buffer.from([0, 1, 0])]);
  assert.ok(WebAssembly.validate(distinct));
  const otherCompiler = manifest.compiler === 'nightly-2026-11-26' ?
    'nightly-2026-12-03' : 'nightly-2026-11-26';
  const module = join(scratch, 'candidate.wasm');
  const output = join(scratch, 'output');
  const verify = (bytes, compiler, expected) => {
    writeFileSync(module, bytes);
    writeFileSync(output, '');
    const result = spawnSync(process.execPath, [
      fileURLToPath(new URL('./package.mjs', import.meta.url)), 'verify', module, compiler,
    ], {encoding: 'utf8', env: {...process.env, GITHUB_OUTPUT: output}});
    if (expected === null) {
      assert.notEqual(result.status, 0, result.stdout + result.stderr);
      assert.equal(readFileSync(output, 'utf8'), '');
    } else {
      assert.equal(result.status, 0, result.stdout + result.stderr);
      assert.equal(readFileSync(output, 'utf8'), 'identical=' + expected + '\n');
    }
  };
  verify(bundled, manifest.compiler, true);
  verify(bundled, otherCompiler, true);
  verify(distinct, otherCompiler, false);
  verify(distinct, manifest.compiler, null);
  verify(Buffer.from('not wasm'), otherCompiler, null);
});
