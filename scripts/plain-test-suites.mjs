// Uninstrumented full-suite execution. Explicit immutable native scope inputs
// are resolved once; the managed runtime retains the test binaries through all
// requested execution passes. No affected baseline or coverage collector.
import { spawnSync } from 'node:child_process';
import { existsSync, realpathSync, statSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const flags = new Set([
  '--workspace', '--locked', '--offline', '--frozen', '--all-targets',
  '--all-features', '--no-default-features', '--lib', '--bins', '--examples',
  '--tests', '--benches', '--keep-going',
]);
const valued = new Set([
  '-p', '--package', '--exclude', '--features', '--target', '--config',
  '--bin', '--example', '--test', '--bench',
]);

function selectors(value, label) {
  if (!Array.isArray(value) || !value.length ||
      value.some(arg => typeof arg !== 'string' || !arg || /[\0\r\n]/.test(arg))) {
    throw new Error(label + ' must contain nonempty Cargo selector strings');
  }
  for (let i = 0; i < value.length; i++) {
    const arg = value[i];
    const equal = arg.indexOf('=');
    const key = equal < 0 ? arg : arg.slice(0, equal);
    if (flags.has(arg)) continue;
    if (!valued.has(key)) throw new Error(label + ' unsupported selector: ' + arg);
    const argument = equal < 0 ? value[++i] : arg.slice(equal + 1);
    if (!argument || argument.startsWith('-')) throw new Error(label + ' missing selector value: ' + key);
  }
  if (!value.includes('--locked') && !value.includes('--frozen')) {
    throw new Error(label + ' requires locked Cargo resolution');
  }
  return value;
}

export function parsePlainSuites(source, root) {
  const values = JSON.parse(source);
  if (!Array.isArray(values) || !values.length) throw new Error('plain-test-suites requires a nonempty array');
  const canonical = realpathSync(root);
  const names = new Set();
  return values.map(value => {
    if (!value || Array.isArray(value) || typeof value !== 'object') throw new Error('invalid plain test scope');
    for (const key of Object.keys(value)) {
      if (!['name', 'directory', 'cargo', 'ignored-filter', 'doctests'].includes(key)) {
        throw new Error('unknown plain test scope key: ' + key);
      }
    }
    const { name, directory = '.', cargo = ['--workspace', '--locked'], doctests = null } = value;
    const ignored = value['ignored-filter'] ?? '';
    if (typeof name !== 'string' || !/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/.test(name) || names.has(name)) {
      throw new Error('invalid or duplicate plain test scope name');
    }
    names.add(name);
    if (typeof directory !== 'string' || !directory || isAbsolute(directory) ||
        /[\0\r\n\\]/.test(directory) || directory.split('/').includes('..')) {
      throw new Error('plain test scope must use a repository-relative directory');
    }
    const cwd = realpathSync(resolve(canonical, directory));
    const rel = relative(canonical, cwd);
    if (isAbsolute(rel) || rel === '..' || rel.startsWith('..' + sep) ||
        !statSync(resolve(cwd, 'Cargo.toml')).isFile()) throw new Error('plain test scope must be a Cargo workspace inside the checkout');
    if (typeof ignored !== 'string' || /[\0\r\n]/.test(ignored)) throw new Error('invalid ignored test filter');
    return { name, cwd, cargo: selectors(cargo, name), ignored,
      doctests: doctests === null ? [] : selectors(doctests, name + ' doctests') };
  });
}

export function runPlainSuites(source, root, spawn = spawnSync, env = process.env) {
  if (!env.RUSTC_WRAPPER) throw new Error('mandatory managed sccache required');
  if (!env.CARGO_TARGET_DIR || !isAbsolute(env.CARGO_TARGET_DIR)) {
    throw new Error('absolute job-owned Cargo target directory required');
  }
  // Managed Cargo can otherwise assign a disposable intermediate lease to
  // nextest's internal cargo invocation. Its binaries disappear before the
  // separate metadata-driven execution begins. Preserve the explicit build
  // directory across the entire scope, just as the local validator does.
  env = { ...env, CARGO_BUILD_BUILD_DIR: env.CARGO_BUILD_BUILD_DIR || env.CARGO_TARGET_DIR };
  if (!isAbsolute(env.CARGO_BUILD_BUILD_DIR)) throw new Error('absolute Cargo build directory required');
  const scopes = parsePlainSuites(source, root);
  const runner = resolve(dirname(fileURLToPath(import.meta.url)), 'run-plain-test-suite.sh');
  const managed = !existsSync('/run/sccache-runtime-session') &&
    spawn('bash', ['-c', 'command -v sccache-runtime >/dev/null'], { env, stdio: 'ignore' }).status === 0;
  let failed = false;
  for (const scope of scopes) {
    console.log('Native full test scope: ' + scope.name);
    const command = ['bash', runner, scope.ignored, String(scope.doctests.length), ...scope.doctests, ...scope.cargo];
    const args = managed
      ? ['sccache-runtime', '--project-dir', scope.cwd, '--host-toolchain', '--leased-intermediates', '--', ...command]
      : command;
    const result = spawn(args[0], args.slice(1), { cwd: scope.cwd, env, stdio: 'inherit' });
    if (result.status !== 0 || result.error) {
      console.error(scope.name + ': ' + (result.error?.message ?? result.signal ?? result.status));
      failed = true;
    }
  }
  if (failed) throw new Error('native full test scope failed');
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  if (process.argv.length !== 3) throw new Error('usage: plain-test-suites.mjs SPEC_JSON');
  runPlainSuites(process.argv[2], process.cwd());
}
