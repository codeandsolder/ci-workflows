import { readFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { decide } from '../../../policy-wasm/bridge.mjs';

// Native transport only: the Rust/WASI module owns the compiler policy.
export function nightlyDate(channel, module) {
  return decide('toolchain', {op:'nightly-date', channel}, module);
}

export function readPin(manifest, module) {
  return decide('toolchain', {op:'pin', manifest}, module);
}

export function chooseToolchain({tier, requested, caller}, module) {
  return decide('toolchain', {op:'choose', tier, requested, caller}, module);
}

export function publicationTime(channel, lastModified, now, module) {
  return decide('toolchain', {op:'publication', channel, last_modified:lastModified, now_ms:now}, module);
}

export async function publication(channel, now = Date.now(), request = fetch, module) {
  nightlyDate(channel, module);
  const response = await request('https://static.rust-lang.org/dist/' + channel.slice(8) +
    '/channel-rust-nightly.toml', {method:'HEAD', signal:AbortSignal.timeout(20_000)});
  if (response.status === 404 || response.status === 403) return null;
  if (!response.ok) throw Error('nightly manifest lookup returned HTTP ' + response.status);
  return publicationTime(channel, response.headers.get('last-modified'), now, module);
}

export async function requireAge(channel, now = Date.now(), lookup, module) {
  const published = await (lookup ? lookup(channel, now) : publication(channel, now, fetch, module));
  return decide('toolchain', {op:'age', channel, published_ms:published, now_ms:now}, module);
}

export function loadCaller(path, module) {
  const manifest = join(path, 'rust-toolchain.toml');
  if (existsSync(join(path, 'rust-toolchain'))) throw Error('use a native rust-toolchain.toml rather than rust-toolchain');
  return existsSync(manifest) ? readPin(readFileSync(manifest, 'utf8'), module) : null;
}

// A source-only tool may explicitly select a provider pin when the caller
// has no Rust manifest. Invalid caller manifests are never ignored.
export function loadCompilerPin(callerDir, fallbackDir, module) {
  return loadCaller(callerDir, module) ?? (fallbackDir ? loadCaller(fallbackDir, module) : null);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const [mode, ...args] = process.argv.slice(2);
    if (mode === 'age' && args.length === 1) {
      console.log(new Date(await requireAge(args[0])).toISOString());
    } else if (mode === 'resolve' && (args.length === 3 || args.length === 4)) {
      const [tier, requested, callerDir, fallbackDir] = args;
      const channel = chooseToolchain({tier, requested, caller:loadCompilerPin(callerDir, fallbackDir)});
      if (channel.startsWith('nightly')) await requireAge(channel);
      console.log(channel);
    } else {
      throw Error('usage: select.mjs age CHANNEL | resolve TIER REQUESTED CALLER_DIR [FALLBACK_DIR]');
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
