import { eventBaseline, git, treeChanged } from './git-validation-scope.mjs';
import { appendFileSync, readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const commonPaths = [
  '.github/provider-validation-scopes.json',
  '.github/scripts/provider-scope.mjs',
  '.github/scripts/git-validation-scope.mjs',
  '.github/scripts/provider-scope.test.mjs',
  '.github/workflows/provider-scope.yml',
  '.github/workflows/merge-gate.yml',
  '.github/workflows/merge-gate-smoke.yml',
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
  const head = git(root, 'rev-parse', 'HEAD');
  if (head.status !== 0) return true;
  const candidate = head.stdout.trim();
  const base = eventBaseline(root, event, payload, candidate);
  const specs = [...new Set([...paths, ...commonPaths])].map(path => ':(top,glob)' + path);
  return treeChanged(root, base, candidate, specs) !== false;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const name = process.argv[2];
  const scopes = JSON.parse(readFileSync(new URL('../provider-validation-scopes.json', import.meta.url), 'utf8'));
  if (!Object.hasOwn(scopes, name)) throw new Error('Unknown provider validation scope: ' + name);
  const payload = JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, 'utf8'));
  const required = selected(process.cwd(), process.env.GITHUB_EVENT_NAME, payload, scopes[name]);
  console.log(name + ': selected=' + required);
  appendFileSync(process.env.GITHUB_OUTPUT, 'selected=' + required + '\n');
}
