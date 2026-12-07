import { spawnSync } from 'node:child_process';

export function git(root, ...args) {
  return spawnSync('git', ['-C', root, ...args], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

export function commitId(value) {
  return typeof value === 'string' && /^[0-9a-f]{40}$/u.test(value) && !/^0+$/u.test(value);
}

export function hasCommit(root, value) {
  if (!commitId(value)) return false;
  const result = git(root, 'cat-file', '-t', value);
  return result.status === 0 && result.stdout.trim() === 'commit';
}

// Use the actual candidate, not an event API snapshot of the PR base.
// Reading raw commit headers works even in a shallow checkout.
export function eventBaseline(root, event, payload, head) {
  switch (event) {
    case 'pull_request': {
      if (!hasCommit(root, head)) return undefined;
      const result = git(root, 'cat-file', '-p', head);
      if (result.status !== 0) return undefined;
      const parents = result.stdout.split('\n\n', 1)[0].split('\n')
        .filter(line => /^parent [0-9a-f]{40}$/u.test(line))
        .map(line => line.slice(7));
      return parents.length === 2 ? parents[0] : undefined;
    }
    case 'push':
      return typeof payload.ref === 'string' && !payload.ref.startsWith('refs/heads/') ?
        undefined : payload.before;
    case 'merge_group':
      return payload.merge_group?.base_sha;
    default:
      return undefined;
  }
}

// Compare exact commit trees, not a merge base or the working tree.
// Return undefined when Git cannot prove the comparison; callers must
// never use that state to waive required validation.
export function treeComparison(root, base, head) {
  if (!hasCommit(root, base) || !hasCommit(root, head)) return () => undefined;
  return pathspecs => {
    const result = git(root, 'diff', '--quiet', '--no-ext-diff', '--no-textconv',
      '--no-renames', '--ignore-submodules=none', base, head, '--', ...pathspecs);
    if (result.status === 0) return false;
    if (result.status === 1) return true;
    return undefined;
  };
}
