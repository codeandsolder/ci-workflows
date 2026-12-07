import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { collector, nextestVersion } from './suite.mjs';

test('collector and Nextest report the same source identities as the tool bundle', () => {
  const recipe = fileURLToPath(new URL('../../../languages/tools/build.sh', import.meta.url));
  const info = name => execFileSync('bash', [recipe, '--info', name], {encoding: 'utf8'}).trim().split('\t');
  const [repository, , revision] = info('cargo-affected');
  assert.deepEqual(collector, {repository, revision});
  assert.equal(info('cargo-nextest')[1], 'cargo-nextest-' + nextestVersion);
});
