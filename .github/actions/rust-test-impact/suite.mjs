import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { appendFileSync, closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { extractTimings, prepareTimings, timingScopeKey } from './timings.mjs';
import { archiveArgs, installArchivedCollector, mergeArgs, phaseContext, publishArchive, restoreAssets, shardArgs, shardDirectories } from './shards.mjs';

const toolRecipe = fileURLToPath(new URL('../../../languages/tools/build.sh', import.meta.url));
const toolInstaller = fileURLToPath(new URL('../../../languages/tools/install.sh', import.meta.url));
const toolInfo = name => checkedOutput('bash', [toolRecipe, '--info', name]).split('\t');
export const nextestVersion = toolInfo('cargo-nextest')[1].replace(/^cargo-nextest-/, '');
const [collectorRepository, , collectorRevision] = toolInfo('cargo-affected');
export const collector = { repository: collectorRepository, revision: collectorRevision };

const reserved = new Set([
  '--manifest-path', '--target-dir', '--build-dir',
  '--no-run', '--message-format', '--message-format-version',
  '--no-tests', '--fail-fast', '--no-fail-fast', '--max-fail', '--rerun',
  '--partition', '--archive-file', '--binaries-metadata', '--cargo-metadata', '--workspace-remap', '--target-dir-remap', '--build-dir-remap',
]);

function argumentsArray(value, name) {
  if (!Array.isArray(value) || value.some(arg => typeof arg !== 'string' || arg.includes('\0') || arg.length === 0)) {
    throw new Error(name + ' must be an array of non-empty argument strings');
  }
  for (const arg of value) {
    const flag = arg.split('=', 1)[0];
    if (reserved.has(flag)) throw new Error(name + ' must not override ' + flag);
  }
  return value;
}

function parseSuite(config) {
  if (!config || typeof config !== 'object' || Array.isArray(config)) throw new Error('test-suite must be a JSON object');
  for (const key of Object.keys(config)) {
    if (!['name', 'directory', 'cargo', 'nextest', 'doctests', 'coverage', 'continuous', 'coverage-workspace-root', 'timing-seed', 'affected', 'prune-targets'].includes(key)) throw new Error('Unknown test-suite key: ' + key);
  }
  const name = config.name;
  if (typeof name !== 'string' || !/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/.test(name)) throw new Error('test-suite name must be a filesystem-safe identifier');
  const directory = config.directory ?? '.';
  if (typeof directory !== 'string' || !directory || /[\r\n\0]/.test(directory) || isAbsolute(directory) || directory.split(/[\\/]/).includes('..')) {
    throw new Error('test-suite directory must be relative to the caller repository');
  }
  const affected = config.affected ?? false;
  if (typeof affected !== 'boolean') throw new Error('test-suite affected must be boolean');
  const pruneTargets = config['prune-targets'] ?? false;
  if (typeof pruneTargets !== 'boolean') throw new Error('test-suite prune-targets must be boolean');
  if (pruneTargets && !affected) throw new Error('test-suite prune-targets requires affected execution');
  const coverage = config.coverage ?? !affected;
  if (typeof coverage !== 'boolean') throw new Error('test-suite coverage must be boolean');
  if (affected && coverage) throw new Error('affected execution cannot report full-suite coverage');
  const continuous = config.continuous ?? false;
  if (typeof continuous !== 'boolean') throw new Error('test-suite continuous must be boolean');
  const coverageRoot = config['coverage-workspace-root'] ?? null;
  if (coverageRoot !== null && (typeof coverageRoot !== 'string' || !isAbsolute(coverageRoot) || coverageRoot === sep || /[\r\n\0]/.test(coverageRoot))) {
    throw new Error('coverage-workspace-root must be an absolute non-root source prefix');
  }
  const timingSeed = config['timing-seed'] ?? null;
  if (timingSeed !== null && (typeof timingSeed !== 'string' || !timingSeed ||
      isAbsolute(timingSeed) || /[\r\n\0]/.test(timingSeed) ||
      timingSeed.split(/[\\/]/).includes('..'))) {
    throw new Error('timing-seed must be a workspace-relative file');
  }
  return {
    name,
    directory,
    'coverage-workspace-root': coverageRoot,
    'timing-seed': timingSeed,
    cargo: argumentsArray(config.cargo ?? ['--workspace', '--locked'], 'cargo'),
    nextest: argumentsArray(config.nextest ?? [], 'nextest'),
    doctests: config.doctests == null ? null : argumentsArray(config.doctests, 'doctests'),
    coverage,
    affected,
    'prune-targets': pruneTargets,
    continuous,
  };
}

export function parseSuites(source) {
  const configs = JSON.parse(source);
  if (!Array.isArray(configs) || configs.length === 0) throw new Error('test-suites must be a nonempty JSON array');
  const suites = configs.map(parseSuite);
  if (new Set(suites.map(suite => suite.name)).size !== suites.length) throw new Error('test-suite names must be unique');
  return suites;
}

export function collectArgs(suite, impactDir, stateDir) {
  return [
    'affected', 'collect', '--state-dir', stateDir,
    ...(suite.continuous ? ['--continuous'] : []),
    ...(suite['coverage-workspace-root'] ? ['--coverage-workspace-root', suite['coverage-workspace-root']] : []),
    '--report-json', join(impactDir, 'selection.json'), '--report-detail', 'full',
    ...(suite.coverage ? [
      '--aggregate-profile', join(impactDir, 'aggregate.profdata'),
      '--build-info-json', join(impactDir, 'build.json'),
    ] : []),
    '--', '--no-fail-fast', '--message-format', 'libtest-json-plus',
    ...suite.cargo, ...suite.nextest,
  ];
}

// An affected scope uses ordinary Nextest executables and the last qualified
// coverage baseline. A missing or expired baseline is collected in one full
// execution, not a separate test run followed by collection.
export function affectedArgs(suite, impactDir, stateDir) {
  return [
    'affected', 'run', '--state-dir', stateDir,
    ...(suite['prune-targets'] ? ['--prune-targets'] : []),
    ...(suite.continuous ? ['--continuous'] : []),
    '--report-json', join(impactDir, 'selection.json'), '--report-detail', 'full',
    '--', '--no-fail-fast', '--message-format', 'libtest-json-plus',
    ...suite.cargo, ...suite.nextest,
  ];
}

export function useAffectedBaseline(suite, baseline, env = process.env, now = Date.now()) {
  if (!suite.affected || !existsSync(baseline) ||
      env.GITHUB_REF_TYPE === 'tag' || env.GITHUB_EVENT_NAME === 'workflow_dispatch') return false;
  try {
    const { collectedAt } = JSON.parse(readFileSync(baseline + '.json', 'utf8'));
    return Number.isFinite(collectedAt) && collectedAt <= now &&
      now - collectedAt < 24 * 60 * 60 * 1000;
  } catch {
    return false;
  }
}

// Use the exact instrumented objects and producer source roots. No
// Cargo invocation, directory guessing or compilation during reporting.
export function coverageArgs(info, cwd, gitRoot, profile) {
  const objects = info['coverage-objects'];
  if (!Array.isArray(objects) || !objects.length || objects.some(path => typeof path !== 'string' || !isAbsolute(path))) {
    throw new Error('Collector did not report absolute coverage object paths');
  }
  const sourceRoots = [
    [info['coverage-git-root'], gitRoot],
    [info['coverage-workspace-root'], cwd],
    [info['canonical-coverage-workspace-root'], cwd],
  ];
  const mappings = new Map();
  const roots = new Set([gitRoot, cwd]);
  for (const [from, to] of sourceRoots) {
    if (from === null) continue;
    if (typeof from !== 'string' || !isAbsolute(from) || from === sep) throw new Error('Invalid coverage source root');
    if (from.includes(',') || to.includes(',')) throw new Error('LLVM path equivalence cannot represent commas');
    roots.add(from);
    if (from !== to) {
      if (mappings.has(from) && mappings.get(from) !== to) throw new Error('Conflicting coverage path equivalence');
      mappings.set(from, to);
    }
  }
  const escaped = [...roots].map(root => root.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '/');
  return [
    '--instr-profile=' + profile,
    ...[...mappings].sort(([a], [b]) => b.length - a.length).map(([from, to]) => '--path-equivalence=' + from + ',' + to),
    '--include-filename-regex=^(' + escaped.join('|') + ')',
    objects[0], ...objects.slice(1).map(path => '--object=' + path),
  ];
}

function invoke(args, options = {}) {
  const result = spawnSync('cargo', args, { stdio: 'inherit', ...options });
  if (result.error) throw result.error;
  if (result.signal) throw new Error('Cargo was terminated by ' + result.signal);
  if (result.status !== 0) throw new Error('Cargo exited with status ' + result.status + ': ' + args.slice(0, 2).join(' '));
}

function checkedOutput(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(command + ' failed: ' + result.status);
  return result.stdout.trim();
}

function callerDirectory(suite) {
  const root = realpathSync(process.env.GITHUB_WORKSPACE);
  const cwd = realpathSync(resolve(root, suite.directory));
  const rel = relative(root, cwd);
  if (isAbsolute(rel) || rel === '..' || rel.startsWith('..' + sep)) throw new Error('test-suite escapes the caller repository');
  return cwd;
}

function digest(value) {
  return createHash('sha256').update(JSON.stringify(value)).digest('hex').slice(0, 24);
}

// A runner-local state directory is scoped to the logical workspace and
// suite name. The collector/version/flag-sensitive baseline key remains
// separate: changing the reporter must not move all generated compiler
// inputs to a new absolute path and invalidate the object cache.
export function suiteStateDirectory(target, relativeWorkspace, name) {
  return join(target, 'test-impact-state', digest([relativeWorkspace, name]));
}

function prepare(suites, context, localBaselineRoot) {
  if (context.phase !== 'full' && suites.some(suite => suite.affected)) {
    throw new Error('Affected selection is only supported for ordinary test execution');
  }
  const root = realpathSync(process.env.GITHUB_WORKSPACE);
  const dir = mkdtempSync(join(process.env.RUNNER_TEMP, 'rust-test-suite-'));
  const impact = join(dir, 'impact');
  const coverage = join(dir, 'coverage');
  mkdirSync(impact);
  mkdirSync(coverage);
  const compiler = suites.map(suite => {
    const cwd = callerDirectory(suite);
    const manifest = checkedOutput('cargo', ['locate-project', '--workspace', '--message-format', 'plain'], cwd);
    if (realpathSync(dirname(manifest)) !== cwd) throw new Error('test-suite directory must be the Cargo workspace root');
    return { cwd, suite, version: checkedOutput('rustc', ['-vV'], cwd) };
  });
  const identity = [
    collector.repository, collector.revision, nextestVersion, process.platform, process.arch,
    process.env.RUSTFLAGS ?? '', process.env.CARGO_ENCODED_RUSTFLAGS ?? '', process.env.CARGO_BUILD_TARGET ?? '',
  ];
  // Keep cache transport separate from builds. An argument change invalidates
  // only that scope's database, even when other scopes share a job.
  const group = digest([identity, compiler.map(({ suite, cwd, version }) => [suite.name, relative(root, cwd), version]).sort()]);
  const target = process.env.CARGO_TARGET_DIR;
  if (!target || !isAbsolute(target)) throw new Error('Unified test suites require the provider runner-local Cargo target directory');
  const baselineDir = localBaselineRoot ? join(localBaselineRoot, group) : join(target, 'test-impact-baselines', group);
  const timingGroup = digest(timingScopeKey(
    compiler.map(({suite, cwd}) => ({suite, workspace: relative(root, cwd)})),
    [process.platform, process.arch, process.env.ImageOS ?? '', nextestVersion,
      process.env.RUSTFLAGS ?? '', process.env.CARGO_ENCODED_RUSTFLAGS ?? '', process.env.CARGO_BUILD_TARGET ?? ''],
  ));
  const timingDir = join(target, 'test-impact-timings', timingGroup);
  const entries = compiler.map(({ suite, cwd, version }) => {
    const scope = digest([identity, version, relative(root, cwd), suite.name, suite.cargo, suite.nextest, suite.continuous, suite['coverage-workspace-root'], suite.affected]);
    const stateDir = suiteStateDirectory(target, relative(root, cwd), suite.name);
    const impactDir = join(impact, suite.name);
    const coverageDir = join(coverage, suite.name);
    mkdirSync(impactDir);
    if (suite.coverage) mkdirSync(coverageDir);
    return {
      suite, cwd, stateDir, impactDir, coverageDir,
      baseline: join(baselineDir, scope + '.db'), timing: join(timingDir, suite.name + '.json'),
    };
  });
  mkdirSync(baselineDir, { recursive: true });
  mkdirSync(timingDir, { recursive: true });
  const plan = join(dir, 'plan.json');
  writeFileSync(plan, JSON.stringify({ entries, baselineDir, context }));
  const outputs = {
    prefix: 'rust-test-impact-v3-' + group + '-',
    'baseline-dir': baselineDir,
    'timing-dir': timingDir,
    'timing-prefix': 'rust-test-timings-v1-' + timingGroup + '-',
    plan,
    'impact-dir': impact,
    'coverage-dir': coverage,
    'artifact-suffix': basename(dir).slice('rust-test-suite-'.length),
    coverage: String(['full', 'merge'].includes(context.phase) && suites.some(suite => suite.coverage)),
  };
  appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(outputs).map(([key, value]) => key + '=' + value + '\n').join(''));
}

async function installCollector(localToolRoot) {
  const context = phaseContext(process.env, collector);
  if (['shard', 'merge'].includes(context.phase)) {
    appendFileSync(process.env.GITHUB_PATH, await installArchivedCollector(context) + '\n');
    return;
  }
  const toolRoot = localToolRoot ? join(localToolRoot, collector.revision) : join(process.env.RUNNER_TEMP, 'cargo-affected-install');
  checkedOutput('bash', [toolInstaller, 'cargo-affected', join(toolRoot, 'bin')]);
  appendFileSync(process.env.GITHUB_PATH, join(toolRoot, 'bin') + '\n');
}

function runFull(suite, cwd, impactDir, stateDir) {
  runLogged(collectArgs(suite, impactDir, stateDir), cwd, join(impactDir, 'nextest.jsonl'));
}

function runLogged(args, cwd, log) {
  const fd = openSync(log, 'w');
  try {
    invoke(args, {
      cwd,
      env: { ...process.env, NEXTEST_EXPERIMENTAL_LIBTEST_JSON: '1' },
      stdio: ['inherit', fd, 'inherit'],
    });
  } catch (error) {
    // Nextest's machine-readable results include failed test output. Surface
    // the failing identities in CI logs as well as keeping the raw artifact.
    for (const line of readFileSync(log, 'utf8').split(/\r?\n/)) {
      let event;
      try { event = JSON.parse(line); } catch { continue; }
      if (event.type === 'test' && ['failed', 'timeout', 'exec-fail'].includes(event.event)) {
        process.stderr.write(JSON.stringify(event) + '\n');
      }
    }
    throw error;
  } finally {
    closeSync(fd);
  }
}

function generateCoverage(cwd, impactDir, coverageDir) {
  const info = JSON.parse(readFileSync(join(impactDir, 'build.json'), 'utf8'));
  if (realpathSync(info['workspace-root']) !== cwd) throw new Error('Coverage build belongs to a different workspace');
  const sysroot = checkedOutput('rustc', ['--print', 'sysroot'], cwd);
  const host = checkedOutput('rustc', ['-vV'], cwd).split(/\r?\n/).find(line => line.startsWith('host: '))?.slice(6);
  if (!host) throw new Error('Rust compiler did not report host triple');
  const llvm = join(sysroot, 'lib', 'rustlib', host, 'bin', 'llvm-cov' + (process.platform === 'win32' ? '.exe' : ''));
  const root = realpathSync(checkedOutput('git', ['rev-parse', '--show-toplevel'], cwd));
  const args = coverageArgs(info, cwd, root, join(impactDir, 'aggregate.profdata'));
  function report(command, extra, output) {
    const fd = output ? openSync(output, 'w') : null;
    try {
      const result = spawnSync(llvm, [command, ...args, ...extra], { cwd, stdio: ['ignore', fd ?? 'inherit', 'inherit'] });
      if (result.error) throw result.error;
      if (result.status !== 0) throw new Error('LLVM coverage report failed: ' + result.status);
    } finally { if (fd !== null) closeSync(fd); }
  }
  report('show', ['--format=html', '--output-dir=' + join(coverageDir, 'html')]);
  report('export', ['--format=lcov'], join(coverageDir, 'lcov.info'));
  report('export', ['--format=text'], join(coverageDir, 'coverage.json'));
}

function runNode(file, args, env = process.env) {
  const result = spawnSync(process.execPath, [fileURLToPath(new URL(file, import.meta.url)), ...args], {
    env, stdio: 'inherit',
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(file + ' exited with status ' + result.status);
}

function logWarning(message) {
  process.stderr.write('warning: ' + message + '\n');
}

function summaryHeading(name) {
  const line = '\n# Rust test scope: ' + name + '\n\n';
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, line);
  else process.stdout.write(line);
}

// Git's porcelain output is rooted at the repository even for nested
// workspaces, and excludes ignored build outputs. Keep the exact paths in
// diagnostics; do not clean a checkout or pass --allow-dirty to the collector.
export function checkoutChanges(cwd) {
  const result = spawnSync('git', ['status', '--porcelain=v1', '--untracked-files=all'], {
    cwd, encoding: 'utf8', maxBuffer: 8 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error('git status failed: ' + result.stderr.trim());
  return result.stdout.trimEnd();
}

function checkCheckout(cwd, phase) {
  const changes = checkoutChanges(cwd);
  if (changes) throw new Error(phase + ' left a dirty checkout:\n' + changes);
}

async function executeArchive(plan) {
  const { context: ctx } = plan;
  mkdirSync(ctx.archiveRoot);
  for (const entry of plan.entries) {
    const { suite, cwd, stateDir } = entry;
    checkCheckout(cwd, suite.name + ' archive preflight');
    const dir = join(ctx.archiveRoot, suite.name);
    mkdirSync(dir);
    const measured = prepareTimings(entry, join(dir, 'timings.json'), logWarning);
    process.stdout.write(suite.name + ': loaded ' + measured + ' historical test durations\n');
    invoke(archiveArgs(suite, stateDir, join(dir, 'tests.tar.zst')), { cwd });
    if (suite.doctests !== null) invoke(['test', '--doc', ...suite.doctests], { cwd });
    checkCheckout(cwd, suite.name + ' archive');
    rmSync(stateDir, { recursive: true, force: true });
  }
  await publishArchive(plan, collector, join(process.env.RUNNER_TEMP, 'cargo-affected-install', 'bin', 'cargo-affected'));
}

function executeShard(plan) {
  const { context: ctx } = plan;
  restoreAssets(ctx);
  mkdirSync(ctx.shardRoot);
  let failed = false;
  for (const { suite, cwd, stateDir } of plan.entries) {
    const dir = join(ctx.shardRoot, suite.name);
    mkdirSync(dir);
    try {
      checkCheckout(cwd, suite.name + ' shard preflight');
      runLogged(shardArgs(suite, stateDir, join(ctx.archiveRoot, suite.name, 'tests.tar.zst'),
        join(dir, 'bundle'), ctx.index, ctx.count, join(ctx.archiveRoot, suite.name, 'timings.json')), cwd, join(dir, 'nextest.jsonl'));
      checkCheckout(cwd, suite.name + ' shard');
    } catch (error) {
      process.stderr.write(suite.name + ': ' + error.message + '\n');
      failed = true;
    } finally { rmSync(stateDir, { recursive: true, force: true }); }
  }
  if (failed) throw new Error('One or more authoritative test scopes failed');
}

function runMerge(suite, cwd, impactDir, stateDir, ctx) {
  const dirs = shardDirectories(ctx).map(dir => join(dir, suite.name));
  const log = join(impactDir, 'nextest.jsonl');
  writeFileSync(log, dirs.map(dir => readFileSync(join(dir, 'nextest.jsonl'), 'utf8').trimEnd()).join('\n') + '\n');
  invoke(mergeArgs(suite, stateDir, join(ctx.archiveRoot, suite.name, 'tests.tar.zst'),
    impactDir, dirs.map(dir => join(dir, 'bundle'))), { cwd });
}

async function execute(plan) {
  if (plan.context.phase === 'archive') return executeArchive(plan);
  if (plan.context.phase === 'shard') return executeShard(plan);
  if (plan.context.phase === 'merge') restoreAssets(plan.context);
  let failed = false;
  for (const { suite, cwd, stateDir, impactDir, coverageDir, baseline, timing } of plan.entries) {
    summaryHeading(suite.name);
    process.stdout.write('Executing test scope: ' + suite.name + '\n');
    let full = false;
    const selective = plan.context.phase === 'full' && useAffectedBaseline(suite, baseline);
    try {
      mkdirSync(stateDir, { recursive: true });
      if (existsSync(baseline)) {
        try { copyFileSync(baseline, join(stateDir, 'coverage.db')); }
        catch (error) { if (selective) throw error; logWarning(suite.name + ': baseline restore: ' + error.message); }
      }
      checkCheckout(cwd, suite.name + ' preflight');
      if (selective) {
        process.stdout.write('Executing affected-test selection against retained baseline\n');
        runLogged(affectedArgs(suite, impactDir, stateDir), cwd, join(impactDir, 'nextest.jsonl'));
        const report = JSON.parse(readFileSync(join(impactDir, 'selection.json'), 'utf8'));
        process.stdout.write('Affected-test result: ' + JSON.stringify({
          cache: report.cache?.status, summary: report.selection?.summary,
        }) + '\n');
        // On a cache miss the collector ran the complete suite without
        // coverage. Recollect on the next invocation rather than run it twice.
        if (!report.cache?.status?.startsWith('hit-')) {
          rmSync(baseline + '.json', { force: true });
        }
      } else {
        if (plan.context.phase === 'merge') runMerge(suite, cwd, impactDir, stateDir, plan.context);
        else runFull(suite, cwd, impactDir, stateDir);
        full = true;
        checkCheckout(cwd, suite.name + ' collection');
        try {
          copyFileSync(join(stateDir, 'coverage.db'), baseline);
          if (suite.affected) writeFileSync(baseline + '.json', JSON.stringify({ collectedAt: Date.now() }) + '\n');
        } catch (error) { logWarning(suite.name + ': baseline save: ' + error.message); }
      }
      checkCheckout(cwd, suite.name + ' execution');
      try {
        const records = extractTimings(readFileSync(join(impactDir, 'nextest.jsonl'), 'utf8'));
        if (records.length) writeFileSync(timing, JSON.stringify(records) + '\n');
      } catch (error) { logWarning(suite.name + ': timing history: ' + error.message); }
    } catch (error) {
      process.stderr.write(suite.name + ': ' + error.message + '\n');
      try {
        const changes = checkoutChanges(cwd);
        if (changes) process.stderr.write('Checkout status after ' + suite.name + ':\n' + changes + '\n');
      } catch (statusError) { logWarning(statusError.message); }
      failed = true;
    }
    try {
      if (!selective) runNode('./compare.mjs', [join(impactDir, 'selection.json'), join(impactDir, 'nextest.jsonl'), String(full), join(impactDir, 'comparison.json')]);
    } catch (error) {
      logWarning(suite.name + ': ' + error.message);
    }
    let coverageStatus = 'skipped';
    if (full && suite.coverage) {
      try {
        generateCoverage(cwd, impactDir, coverageDir);
        coverageStatus = 'success';
      } catch (error) {
        coverageStatus = 'failure';
        logWarning(suite.name + ': ' + error.message);
      }
    }
    if (suite.coverage) {
      writeFileSync(join(coverageDir, 'status.json'), JSON.stringify({ status: coverageStatus }));
    }
    // The instrumented executable is needed only until the reports have been
    // written. Keep DBs in the separate transport directory and release disk
    // before compiling the next distinct scope.
    rmSync(join(stateDir, 'build'), { recursive: true, force: true });
    rmSync(join(impactDir, 'aggregate.profdata'), { force: true });
    rmSync(join(impactDir, 'build.json'), { force: true });
    if (plan.context.phase === 'full' && suite.doctests !== null) {
      try {
        invoke(['test', '--doc', ...suite.doctests], { cwd });
      } catch (error) {
        process.stderr.write(suite.name + ' doctests: ' + error.message + '\n');
        failed = true;
      }
    }
    try { checkCheckout(cwd, suite.name + ' reports/doctests'); }
    catch (error) {
      process.stderr.write(error.message + '\n');
      failed = true;
    }
  }
  if (failed) throw new Error('One or more authoritative test scopes failed');
  // Do not accumulate obsolete argument hashes in the transported cache.
  const active = new Set(plan.entries.map(entry => basename(entry.baseline)));
  for (const file of readdirSync(plan.baselineDir)) {
    if ((file.endsWith('.db') && !active.has(file)) ||
        (file.endsWith('.db.json') && !active.has(file.slice(0, -5)))) rmSync(join(plan.baselineDir, file));
  }
}

function summarize(plan) {
  for (const { suite, coverageDir } of plan.entries) {
    if (!suite.coverage) continue;
    summaryHeading(suite.name);
    let status = 'skipped';
    try { status = JSON.parse(readFileSync(join(coverageDir, 'status.json'), 'utf8')).status; }
    catch (error) { logWarning(error.message); }
    runNode('./coverage-summary.mjs', [], {
      ...process.env,
      COVERAGE_JSON: join(coverageDir, 'coverage.json'),
      COVERAGE_STATUS: status,
      COVERAGE_DIRECTORY: suite.directory + ' (' + suite.name + ')',
      COVERAGE_ARTIFACT_SUBDIR: suite.name,
    });
  }
}

async function main() {
  const phase = process.argv[2];
  if (phase === 'install') return installCollector(process.argv[3]);
  if (phase === 'prepare') {
    const context = phaseContext(process.env, collector);
    const source = context.manifest ? JSON.stringify(context.manifest.suites) : process.env.TEST_SUITES;
    return prepare(parseSuites(source), context, process.argv[3]);
  }
  const plan = JSON.parse(readFileSync(process.env.TEST_SUITE_PLAN, 'utf8'));
  switch (phase) {
    case 'execute': return execute(plan);
    case 'summarize': return summarize(plan);
    default: throw new Error('Unknown test-suite phase: ' + phase);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  try { await main(); } catch (error) {
    process.stderr.write(error.message + '\n');
    process.exitCode = 1;
  }
}
