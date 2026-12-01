import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtempSync, writeFileSync, mkdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { loadCompilerPin, chooseToolchain } from '../../.github/actions/resolve-rust-toolchain/select.mjs';

const wgslCompiler = (caller, provider) => chooseToolchain({tier: 'routine', requested: '', caller: loadCompilerPin(caller, provider)});

test('WGSL uses a caller pin, otherwise the provider pin; invalid pins do not fall back', () => {
  const root = mkdtempSync(join(tmpdir(), 'wgsl-compiler-'));
  try {
    const caller = join(root, 'caller');
    const provider = join(root, 'provider');
    mkdirSync(caller);
    mkdirSync(provider);
    const pin = (root, channel) => writeFileSync(join(root, 'rust-toolchain.toml'), '[toolchain]\nchannel = "' + channel + '"\n');
    pin(provider, 'nightly-2026-11-26');
    assert.equal(wgslCompiler(caller, provider), 'nightly-2026-11-26');
    pin(caller, 'nightly-2026-11-19');
    assert.equal(wgslCompiler(caller, provider), 'nightly-2026-11-19');
    pin(caller, 'stable');
    assert.throws(() => wgslCompiler(caller, provider), /dated nightly/);
  } finally {
    rmSync(root, {recursive: true, force: true});
  }
});
