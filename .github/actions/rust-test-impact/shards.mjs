import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, createReadStream, existsSync, readFileSync, readdirSync, realpathSync, writeFileSync } from 'node:fs';
import { isAbsolute, join, relative, sep } from 'node:path';

const groupPattern = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/;

export function parseAssets(source) {
  const paths = JSON.parse(source);
  if (!Array.isArray(paths) || paths.some(path =>
    typeof path !== 'string' || !path || isAbsolute(path) ||
    /[\0\r\n\\]/.test(path) || path.split('/').some(part => !part || part === '.' || part === '..' || part.startsWith('-')))) {
    throw new Error('test-archive-assets must contain target-relative paths');
  }
  if (new Set(paths).size !== paths.length || paths.some(path => paths.some(other => other !== path && path.startsWith(other + '/')))) {
    throw new Error('test-archive-assets must be unique nonoverlapping paths');
  }
  return paths;
}

function count(value) {
  const result = Number(value);
  if (!Number.isSafeInteger(result) || result < 2 || result > 256) throw new Error('test-shard-count must be an integer from 2 through 256');
  return result;
}

export function phaseContext(env, collector) {
  const phase = env.TEST_PHASE || 'full';
  if (!['full', 'archive', 'shard', 'merge'].includes(phase)) throw new Error('Unknown test phase: ' + phase);
  if (phase === 'full') return { phase };
  const group = env.TEST_ARTIFACT_GROUP;
  if (!groupPattern.test(group ?? '')) throw new Error('Sharded execution requires a unique filesystem-safe test-artifact-group');
  if (process.platform !== 'linux' || process.arch !== 'x64') throw new Error('Sharded provider execution requires native Linux X64');
  const archiveRoot = join(env.RUNNER_TEMP, 'rust-test-archive-' + group);
  const shardsRoot = join(env.RUNNER_TEMP, 'rust-test-shards-' + group);
  const context = { phase, group, archiveRoot, shardsRoot };
  if (phase === 'archive') return {
    ...context, count: count(env.TEST_SHARD_COUNT), assets: parseAssets(env.TEST_ARCHIVE_ASSETS || '[]'),
  };
  const manifest = JSON.parse(readFileSync(join(archiveRoot, 'manifest.json'), 'utf8'));
  if (manifest.version !== 2 || manifest.group !== group || manifest.collector !== collector.revision) {
    throw new Error('Archive artifact belongs to a different provider or group');
  }
  const total = count(manifest.count);
  const index = Number(env.TEST_SHARD_INDEX);
  if (phase === 'shard' && (!Number.isSafeInteger(index) || index < 1 || index > total)) throw new Error('Shard index outside archive matrix');
  return {
    ...context, count: total, index, manifest, assets: parseAssets(JSON.stringify(manifest.assets)),
    shardRoot: join(env.RUNNER_TEMP, 'rust-test-shard-' + group + '-' + index),
  };
}

export function archiveArgs(suite, stateDir, archive) {
  return ['affected', 'archive', '--state-dir', stateDir, '--output', archive,
    ...(suite.continuous ? ['--continuous'] : []),
    ...(suite['coverage-workspace-root'] ? ['--coverage-workspace-root', suite['coverage-workspace-root']] : []),
    '--', ...suite.cargo];
}

export function shardArgs(suite, stateDir, archive, output, index, total, timings) {
  return ['affected', 'collect', '--state-dir', stateDir, '--archive', archive,
    '--shard-output', output, '--weighted-partition', index + '/' + total, '--test-timings', timings, ...(suite.continuous ? ['--continuous'] : []),
    '--', '--no-fail-fast', '--message-format', 'libtest-json-plus',
    ...suite.nextest];
}

export function mergeArgs(suite, stateDir, archive, impactDir, bundles) {
  return ['affected', 'merge-shards', '--state-dir', stateDir, '--archive', archive,
    ...bundles.flatMap(bundle => ['--shard', bundle]),
    ...(suite.continuous ? ['--continuous'] : []),
    '--aggregate-profile', join(impactDir, 'aggregate.profdata'),
    '--report-json', join(impactDir, 'selection.json'), '--report-detail', 'full',
    ...(suite.coverage ? ['--build-info-json', join(impactDir, 'build.json')] : []),
    '--', ...suite.nextest];
}

async function hashFile(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

function tar(args) {
  const result = spawnSync('tar', args, { stdio: 'inherit' });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error('Test asset archive failed: ' + result.status);
}

export async function publishArchive(plan, collector, installedCollector) {
  const ctx = plan.context;
  const destination = join(ctx.archiveRoot, 'cargo-affected');
  copyFileSync(installedCollector, destination);
  const target = realpathSync(process.env.CARGO_TARGET_DIR);
  for (const asset of ctx.assets) {
    const rel = relative(target, realpathSync(join(target, asset)));
    if (!rel || isAbsolute(rel) || rel === '..' || rel.startsWith('..' + sep)) throw new Error('Test asset escapes target directory: ' + asset);
  }
  let assetsSha256 = null;
  if (ctx.assets.length) {
    const path = join(ctx.archiveRoot, 'assets.tar');
    tar(['-cf', path, '-C', target, '--', ...ctx.assets]);
    assetsSha256 = await hashFile(path);
  }
  const timings = Object.fromEntries(await Promise.all(plan.entries.map(async ({suite}) =>
    [suite.name, await hashFile(join(ctx.archiveRoot, suite.name, 'timings.json'))])));
  writeFileSync(join(ctx.archiveRoot, 'manifest.json'), JSON.stringify({
    version: 2, timings, group: ctx.group, count: ctx.count, collector: collector.revision,
    collectorSha256: await hashFile(destination), assets: ctx.assets, assetsSha256,
    suites: plan.entries.map(entry => entry.suite),
  }));
}

export async function installArchivedCollector(ctx) {
  const path = join(ctx.archiveRoot, 'cargo-affected');
  if (await hashFile(path) !== ctx.manifest.collectorSha256) throw new Error('Archived collector digest mismatch');
  if (ctx.assets.length && await hashFile(join(ctx.archiveRoot, 'assets.tar')) !== ctx.manifest.assetsSha256) {
    throw new Error('Archived runtime assets digest mismatch');
  }
  if (!Array.isArray(ctx.manifest.suites)) throw new Error('Invalid archive suite specification');
  const names = ctx.manifest.suites.map(suite => suite.name);
  if (names.some(name => !groupPattern.test(name ?? '')) ||
      new Set(names).size !== names.length ||
      JSON.stringify([...names].sort()) !== JSON.stringify(Object.keys(ctx.manifest.timings ?? {}).sort())) {
    throw new Error('Invalid archive timing inventory');
  }
  for (const name of names) {
    if (await hashFile(join(ctx.archiveRoot, name, 'timings.json')) !== ctx.manifest.timings[name]) {
      throw new Error('Archived test timings digest mismatch: ' + name);
    }
  }
  chmodSync(path, 0o755);
  return ctx.archiveRoot;
}

export function restoreAssets(ctx) {
  if (!ctx.assets.length) return;
  const target = realpathSync(process.env.CARGO_TARGET_DIR);
  for (const asset of ctx.assets) {
    if (existsSync(join(target, asset))) throw new Error('Test asset already exists: ' + asset);
  }
  tar(['-xf', join(ctx.archiveRoot, 'assets.tar'), '-C', target]);
}

export function shardDirectories(ctx) {
  const expected = Array.from({ length: ctx.count }, (_, i) => 'rust-test-shard-' + ctx.group + '-' + (i + 1));
  const actual = readdirSync(ctx.shardsRoot).sort();
  if (JSON.stringify(actual) !== JSON.stringify([...expected].sort())) throw new Error('Incomplete or unexpected shard artifacts');
  return expected.map(name => join(ctx.shardsRoot, name));
}
