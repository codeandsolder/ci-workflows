// Git is the host boundary; immutable caller source and workflow decisions
// are handed to the same digest-verified policy module used by hosted CI.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { decide } from './bridge.mjs';

function git(root, args) {
  return execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
}

export function request(root, base, head, branch) {
  if (!/^[0-9a-f]{40}$/.test(base) || !/^[0-9a-f]{40}$/.test(head)) {
    throw new Error('CI planning requires immutable base and head commit SHAs');
  }
  git(root, ['check-ref-format', 'refs/heads/' + branch]);
  git(root, ['merge-base', '--is-ancestor', base, head]);
  if (git(root, ['rev-parse', '--verify', head + '^{commit}']).trim() !== head) {
    throw new Error('plan head is not a commit');
  }
  const paths = git(root, ['ls-tree', '-r', '-z', head, '--', '.github/workflows']).split('\0').filter(Boolean);
  const workflows = Object.create(null);
  for (const entry of paths) {
    const tab = entry.indexOf('\t');
    const [mode, type, object] = entry.slice(0, tab).split(' ');
    const name = entry.slice(tab + 1);
    if (!/^\.github\/workflows\/[^/]+\.ya?ml$/.test(name)) continue;
    if (!/^100(644|755)$/.test(mode) || type !== 'blob') throw new Error('workflow must be a tracked regular file: ' + name);
    workflows[name] = git(root, ['cat-file', 'blob', object]);
  }
  const toolchainEntry = git(root, ['ls-tree', head, '--', 'rust-toolchain.toml']);
  const toolchain_manifest = toolchainEntry ? git(root, ['show', head + ':rust-toolchain.toml']) : null;
  return { base, head, branch, workflows, toolchain_manifest };
}

export function plan(module, root, base, head, branch) {
  return decide('ci-plan', request(root, base, head, branch), module);
}

export function verify(module, root, report) {
  if (git(root, ['rev-parse', 'HEAD']).trim() !== report.head) throw new Error('validation evidence is for a different HEAD');
  return decide('ci-verify', { ...report, request: request(root, report.base, report.head, report.plan.branch) }, module);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [operation, module, root, ...args] = process.argv.slice(2);
  let result;
  if (operation === 'plan' && args.length === 3) result = plan(module, root, ...args);
  else if (operation === 'contract' && args.length === 2) result = decide('ci-contract', {workflow: readFileSync(args[0], 'utf8'), inputs: JSON.parse(args[1])}, module);
  else if (operation === 'verify' && args.length === 1) result = verify(module, root, JSON.parse(readFileSync(args[0], 'utf8')));
  else throw new Error('usage: ci-plan.mjs plan MODULE ROOT BASE HEAD BRANCH | contract MODULE ROOT WORKFLOW.json-or-yaml INPUTS_JSON | verify MODULE ROOT REPORT.json');
  process.stdout.write(JSON.stringify(result) + '\n');
}
