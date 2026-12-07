import { eventBaseline, git, treeComparison } from './git-validation-scope.mjs';
import { appendFileSync, readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const commonPaths = [
  '.github/provider-validation-scopes.json',
  '.github/scripts/provider-scope.mjs',
  '.github/scripts/git-validation-scope.mjs',
  '.github/scripts/provider-scope.test.mjs',
  '.github/workflows/provider-ci.yml',
  '.github/workflows/merge-gate.yml',
  '.github/actions/merge-gate/**',
];

function specs(paths) {
  // A positive pathspec can select a suite; an unknown diff can never waive it.
  if (!Array.isArray(paths) || paths.length === 0 ||
      paths.some(path => typeof path !== 'string' || path.length === 0 ||
        path.startsWith('!') || path.startsWith(':') || path.startsWith('/') ||
        /[?+[\]\\]/u.test(path))) {
    throw new Error('Expected non-empty positive Git-compatible path globs');
  }
  return [...new Set(paths)].map(path => ':(top,glob)' + path);
}

export function selectAll(root, event, payload, scopes) {
  const entries = Object.entries(scopes).map(([name, paths]) => [name, specs(paths)]);
  const head = git(root, 'rev-parse', 'HEAD');
  const candidate = head.stdout?.trim();
  const base = eventBaseline(root, event, payload, candidate);
  const compare = treeComparison(root, base, candidate);
  // Shared orchestration changes and unprovable history require every suite.
  const commonChanged = compare(specs(commonPaths)) !== false;
  return Object.fromEntries(entries.map(([name, paths]) =>
    [name, commonChanged || compare(paths) !== false]));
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
