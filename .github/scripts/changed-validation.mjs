import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { commitId, eventBaseline, git, hasCommit, treeComparison } from './git-validation-scope.mjs';

function hasControlCharacter(path) {
  for (const character of path) {
    const code = character.codePointAt(0);
    if (code < 32 || code === 127) return true;
  }
  return false;
}

function parseOperations(source) {
  const operations = JSON.parse(source);
  if (!Array.isArray(operations) || operations.length === 0) {
    throw new Error('Expected a nonempty array of path-scoped commands');
  }
  const names = new Set();
  for (const operation of operations) {
    if (!operation || typeof operation !== 'object' || Array.isArray(operation) ||
        Object.keys(operation).sort().join(',') !== 'command,name,paths') {
      throw new Error('Each operation requires exactly name, paths and command');
    }
    const { name, paths, command } = operation;
    if (typeof name !== 'string' || !/^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/u.test(name) || names.has(name)) {
      throw new Error('Expected a unique operation name');
    }
    names.add(name);
    if (typeof command !== 'string' || !command.trim()) throw new Error('Missing command for ' + name);
    if (!Array.isArray(paths) || paths.length === 0 || paths.some(path =>
      typeof path !== 'string' || path.length === 0 ||
      hasControlCharacter(path) ||
      path.split('/').some(component => ['', '.', '..'].includes(component)))) {
      throw new Error('Expected a nonempty array of literal repository-relative files or directories for ' + name);
    }
  }
  return operations;
}

function run(args) {
  const [mode, ...rest] = args;
  const github = mode === 'github';
  if (!(github && rest.length === 4 || mode === 'commits' && rest.length === 3)) {
    throw new Error('Expected github EVENT EVENT_FILE HEAD OPERATIONS_JSON or commits BASE HEAD OPERATIONS_JSON');
  }
  const [head, operationsJson] = rest.slice(-2);
  const operations = parseOperations(operationsJson);
  const rootResult = git(process.cwd(), 'rev-parse', '--show-toplevel');
  if (rootResult.status !== 0) throw new Error('Repository root unavailable');
  const root = rootResult.stdout.trimEnd();
  const actual = git(root, 'rev-parse', 'HEAD');
  if (!hasCommit(root, head) || actual.status !== 0 || actual.stdout.trim() !== head) {
    throw new Error('Candidate must be the exact checked-out commit');
  }
  const [event, eventFile] = rest;
  const payload = github ? JSON.parse(readFileSync(eventFile, 'utf8')) : null;
  const base = github ? eventBaseline(root, event, payload, head) : rest[0];
  if (github && commitId(base) && !hasCommit(root, base)) {
    // A hosted shallow checkout can omit the exact immutable baseline.
    // Fetch by object ID only. If inaccessible, qualify fully instead.
    const fetch = git(root, 'fetch', '--no-recurse-submodules', '--no-tags', 'origin', base);
    if (fetch.status !== 0) console.warn('Path-scoped validation: baseline fetch unavailable; qualifying fully');
  }
  if (!github && !hasCommit(root, base)) throw new Error('Local baseline must be an immutable commit');
  const compare = treeComparison(root, base, head);
  for (const { name, paths, command } of operations) {
    // A changed workflow can alter both the command and its declared scope.
    const pathspecs = [...new Set([...paths, '.github/workflows'])].map(path => ':(top,literal)' + path);
    const changed = compare(pathspecs);
    const prefix = 'Path-scoped validation [' + name + ']: ';
    if (changed === false) {
      console.log(prefix + 'unchanged contract (' + base + ' -> ' + head + ')');
      continue;
    }
    if (changed === true) console.log(prefix + 'changed contract (' + base + ' -> ' + head + ')');
    else console.log(prefix + 'explicit qualification or unavailable comparison');
    const result = spawnSync('bash', ['-euo', 'pipefail', '-c', command], { cwd: root, stdio: 'inherit' });
    if (result.error) throw result.error;
    if (result.status === null) throw new Error('Validation interrupted: ' + result.signal);
    if (result.status !== 0) return result.status;
  }
  return 0;
}

try {
  process.exitCode = run(process.argv.slice(2));
} catch (error) {
  console.error('Path-scoped validation: ' + error.message);
  process.exitCode = 2;
}
