import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const workflow = fileURLToPath(new URL('../.github/workflows/provider-ci.yml', import.meta.url));
const quarantineSeconds = 7 * 24 * 60 * 60;
const reference = /(\buses:\s*codeandsolder\/ci-workflows\/\.github\/workflows\/[a-z0-9-]+\.yml@)([^\s#]+)([^\n]*)/g;

// Temporary security-policy bootstrap. The approved old provider cannot
// express an independent quarantine-action pin. Only this exact action
// substitution is permitted, not an early upgrade of the rest of the provider.
const securityPolicy = '8de5c29b43d0dca1c58ee0753911a234bf6717ca';
const strictWorkflow = '.github/workflows/rust-sccache.yml';
const oldQuarantine = 'uses: ./.ci-workflows/.github/actions/cargo-release-quarantine';
const newQuarantine = 'uses: codeandsolder/ci-workflows/.github/actions/cargo-release-quarantine@' + securityPolicy;

export function verifySecurityOverlay(base, overlay, evidence, mainHistory) {
  if (evidence.parents.length !== 1 || evidence.parents[0] !== base ||
      evidence.paths.length !== 1 || evidence.paths[0] !== strictWorkflow ||
      !evidence.before.includes(oldQuarantine) ||
      evidence.before.split(oldQuarantine).length !== 2 ||
      evidence.after !== evidence.before.replace(oldQuarantine, newQuarantine) ||
      !mainHistory.some(entry => entry.sha === securityPolicy)) {
    throw new Error('Security bootstrap must change only the pinned quarantine action on the aged provider');
  }
  if (!/^[a-f0-9]{40}$/.test(overlay)) throw new Error('Security overlay must use an immutable SHA');
}

export function verifyPin(source, mainHistory, approvedHistory, now, readOverlay) {
  const pins = [...source.matchAll(reference)];
  if (pins.length === 0) throw new Error('No pinned shared provider workflows');
  const security = pins.filter(pin => pin[3].trim() === '# ci-for-ci-security');
  const ordinary = pins.filter(pin => pin[3].trim() === '# ci-for-ci');
  if (ordinary.length + security.length !== pins.length || ordinary.length === 0) {
    throw new Error('Provider self-pins must track ci-for-ci');
  }
  const revisions = new Set(ordinary.map(pin => pin[2]));
  if (revisions.size !== 1) throw new Error('Shared provider workflows must use one revision');
  const [revision] = revisions;
  if (!/^[a-f0-9]{40}$/.test(revision)) throw new Error('Provider must be pinned to an immutable SHA');
  if (!approvedHistory.includes(revision)) throw new Error('Provider revision is outside ci-for-ci first-parent history');
  const commit = mainHistory.find(entry => entry.sha === revision);
  if (!commit) throw new Error('Provider revision is not on first-parent main history');
  if (!Number.isSafeInteger(commit.time) || now - commit.time < quarantineSeconds) {
    throw new Error('Provider revision has not completed its seven-day quarantine');
  }
  if (security.length !== 0) {
    if (security.length !== 1 || !security[0][1].endsWith(strictWorkflow + '@') ||
        !/^[a-f0-9]{40}$/.test(security[0][2]) || !readOverlay) {
      throw new Error('Only the strict workflow may use the immutable security overlay');
    }
    const overlay = security[0][2];
    verifySecurityOverlay(revision, overlay, readOverlay(revision, overlay), mainHistory);
  }
  return revision;
}

function overlayEvidence(base, overlay) {
  const git = (...args) => execFileSync('git', args, {encoding: 'utf8'});
  const lineage = git('rev-list', '--first-parent', 'refs/remotes/origin/ci-for-ci-security').trim().split('\n');
  if (!lineage.includes(overlay)) throw new Error('Overlay is not on the reviewed security branch');
  return {
    parents: git('show', '-s', '--format=%P', overlay).trim().split(' '),
    paths: git('diff', '--name-only', base, overlay).trim().split('\n'),
    before: git('show', base + ':' + strictWorkflow),
    after: git('show', overlay + ':' + strictWorkflow),
  };
}

function history(ref) {
  const result = execFileSync('git', ['log', '--first-parent', '--format=%H %ct', ref], {encoding: 'utf8'});
  return result.trim().split('\n').map(line => {
    const [sha, time] = line.split(' ');
    return {sha, time: Number(time)};
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const mainHistory = history('refs/remotes/origin/main');
  const approvedHistory = history('refs/remotes/origin/ci-for-ci').map(entry => entry.sha);
  console.log(verifyPin(readFileSync(workflow, 'utf8'), mainHistory, approvedHistory, Math.floor(Date.now() / 1000), overlayEvidence));
}
