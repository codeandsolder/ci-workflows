// Git is the host boundary; immutable caller source and workflow decisions
// are handed to the same digest-verified policy module used by hosted CI.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { decide } from './bridge.mjs';

const decoder = new TextDecoder('utf-8', {fatal:true});

function git(root, args) {
  return decoder.decode(execFileSync('git', ['-C', root, ...args], {maxBuffer:64 * 1024 * 1024}));
}

function entries(root, head, directory) {
  return git(root, ['ls-tree', '-r', '-z', head, '--', directory]).split('\0').filter(Boolean).map(entry => {
    const tab = entry.indexOf('\t');
    if (tab < 0) throw new Error('invalid Git tree entry');
    const [mode, type, object] = entry.slice(0, tab).split(' ');
    return {mode, type, object, name:entry.slice(tab + 1)};
  });
}

function blob(root, entry) {
  if (!/^100(644|755)$/.test(entry.mode) || entry.type !== 'blob' || !/^[0-9a-f]{40}$/.test(entry.object)) {
    throw new Error('CI input must be a tracked regular file: ' + entry.name);
  }
  return git(root, ['cat-file', 'blob', entry.object]);
}

export function request(root, base, head, branch) {
  for (const sha of [base, head]) {
    if (!/^[0-9a-f]{40}$/.test(sha) || git(root, ['rev-parse', '--verify', sha + '^{commit}']).trim() !== sha) {
      throw new Error('CI planning requires immutable base and head commit SHAs');
    }
  }
  git(root, ['check-ref-format', 'refs/heads/' + branch]);
  git(root, ['merge-base', '--is-ancestor', base, head]);
  const workflows = Object.create(null);
  for (const entry of entries(root, head, '.github/workflows')) {
    if (/^\.github\/workflows\/[^/]+\.ya?ml$/.test(entry.name)) workflows[entry.name] = blob(root, entry);
  }
  if (entries(root, head, 'rust-toolchain').length) {
    throw new Error('use a native rust-toolchain.toml rather than rust-toolchain');
  }
  const toolchain = entries(root, head, 'rust-toolchain.toml');
  if (toolchain.length > 1 || toolchain.some(entry => entry.name !== 'rust-toolchain.toml')) {
    throw new Error('rust-toolchain.toml must be a tracked regular file');
  }
  const toolchain_manifest = toolchain.length ? blob(root, toolchain[0]) : null;
  return {base, head, branch, workflows, toolchain_manifest};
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
