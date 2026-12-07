import { spawnSync } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const commonPaths = [
  '.github/provider-validation-scopes.json',
  '.github/scripts/provider-scope.mjs',
  '.github/scripts/provider-scope.test.mjs',
  '.github/workflows/provider-ci.yml',
  '.github/workflows/merge-gate.yml',
  '.github/actions/merge-gate/**',
];

export function selected(root, event, payload, paths) {
  // A positive pathspec can select a suite; an unknown diff can never waive it.
  if (!Array.isArray(paths) || paths.length === 0 ||
      paths.some(path => typeof path !== 'string' || path.length === 0 ||
        path.startsWith('!') || path.startsWith(':') || path.startsWith('/') ||
        /[?+[\]\\]/u.test(path))) {
    throw new Error('Expected non-empty positive Git-compatible path globs');
  }
  const git = (...args) => spawnSync('git', ['-C', root, ...args], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  let base;
  switch (event) {
    case 'pull_request': {
      const result = git('show', '-s', '--format=%P', 'HEAD');
      if (result.status !== 0) return true;
      const parents = result.stdout.trim().split(/\s+/u);
      if (parents.length !== 2) return true;
      // Use the actual tested merge commit, not a possibly older API base.
      [base] = parents;
      break;
    }
    case 'push':
      base = payload.before;
      break;
    case 'merge_group':
      base = payload.merge_group?.base_sha;
      break;
    default:
      return true;
  }
  if (typeof base !== 'string' || !/^[0-9a-f]{40}$/u.test(base) ||
      git('cat-file', '-e', base + '^{commit}').status !== 0) {
    return true;
  }
  const specs = [...new Set([...paths, ...commonPaths])].map(path => ':(top,glob)' + path);
  const result = git('diff', '--quiet', '--no-ext-diff', '--no-renames',
    '--ignore-submodules=none', base, 'HEAD', '--', ...specs);
  // 0 proves no matching difference, 1 means changed, anything else is unknown.
  return result.status !== 0;
}

export function selectAll(root, event, payload, scopes) {
  return Object.fromEntries(Object.entries(scopes).map(([name, paths]) =>
    [name, selected(root, event, payload, paths)]));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  const payload = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, 'utf8'));
  const results = selectAll(process.cwd(), process.env.GITHUB_EVENT_NAME, payload, scopes);
  for (const [name, required] of Object.entries(results)) {
    console.log(name + ': selected=' + required);
    appendFileSync(process.env.GITHUB_OUTPUT, name + '=' + required + '\n');
  }
}
