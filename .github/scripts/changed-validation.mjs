import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { commitId, eventBaseline, git, hasCommit, treeChanged } from './git-validation-scope.mjs';

function run(args) {
  const [mode, ...rest] = args;
  const github = mode === 'github';
  if (!(github && rest.length === 5 || mode === 'commits' && rest.length === 4)) {
    throw new Error('Expected github EVENT EVENT_FILE HEAD PATHS_JSON COMMAND or commits BASE HEAD PATHS_JSON COMMAND');
  }
  const [head, pathsJson, command] = rest.slice(-3);
  if (!pathsJson || !command.trim()) throw new Error('Both changed-command and changed-command-paths are required');
  const paths = JSON.parse(pathsJson);
  if (!Array.isArray(paths) || paths.length === 0 || paths.some(path =>
    typeof path !== 'string' || path.length === 0 ||
    /[\u0000-\u001f\u007f]/u.test(path) ||
    path.split('/').some(component => ['', '.', '..'].includes(component)))) {
    throw new Error('Expected a nonempty array of literal repository-relative files or directories');
  }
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
  // A changed workflow can alter both the command and its declared scope.
  const pathspecs = [...new Set([...paths, '.github/workflows'])].map(path => ':(top,literal)' + path);
  const changed = treeChanged(root, base, head, pathspecs);
  if (changed === false) {
    console.log('Path-scoped validation: unchanged contract (' + base + ' -> ' + head + ')');
    return 0;
  }
  if (changed === true) console.log('Path-scoped validation: changed contract (' + base + ' -> ' + head + ')');
  else console.log('Path-scoped validation: explicit qualification or unavailable comparison');
  const result = spawnSync('bash', ['-euo', 'pipefail', '-c', command], { cwd: root, stdio: 'inherit' });
  if (result.error) throw result.error;
  if (result.status === null) throw new Error('Validation interrupted: ' + result.signal);
  return result.status;
}

try {
  process.exitCode = run(process.argv.slice(2));
} catch (error) {
  console.error('Path-scoped validation: ' + error.message);
  process.exitCode = 2;
}
