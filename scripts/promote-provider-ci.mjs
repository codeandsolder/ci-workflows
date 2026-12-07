import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const workflow = fileURLToPath(new URL('../.github/workflows/provider-ci.yml', import.meta.url));
const quarantineSeconds = 7 * 24 * 60 * 60;
const reference = /(\buses:\s*codeandsolder\/ci-workflows\/\.github\/workflows\/[a-z0-9-]+\.yml@)([^\s#]+)/g;

export function verifyPin(source, mainHistory, now) {
  const pins = [...source.matchAll(reference)];
  if (pins.length === 0) throw new Error('No pinned shared provider workflows');
  const revisions = new Set(pins.map(pin => pin[2]));
  if (revisions.size !== 1) throw new Error('Shared provider workflows must use one revision');
  const [revision] = revisions;
  if (!/^[a-f0-9]{40}$/.test(revision)) throw new Error('Provider must be pinned to an immutable SHA');
  const commit = mainHistory.find(entry => entry.sha === revision);
  if (!commit) throw new Error('Provider revision is not on first-parent main history');
  if (!Number.isSafeInteger(commit.time) || now - commit.time < quarantineSeconds) {
    throw new Error('Provider revision has not completed its seven-day quarantine');
  }
  return revision;
}

export function eligibleRevision(mainHistory, now) {
  const commit = mainHistory.find(entry =>
    Number.isSafeInteger(entry.time) && now - entry.time >= quarantineSeconds);
  if (!commit) throw new Error('No provider revision has completed its seven-day quarantine');
  return commit.sha;
}

function history() {
  const result = execFileSync('git', ['log', '--first-parent', '--format=%H %ct', 'refs/remotes/origin/main'], {encoding: 'utf8'});
  return result.trim().split('\n').map(line => {
    const [sha, time] = line.split(' ');
    return {sha, time: Number(time)};
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  if (args.length > 1 || (args.length && args[0] !== '--promote')) {
    throw new Error('Usage: node scripts/promote-provider-ci.mjs [--promote]');
  }
  const mainHistory = history();
  const now = Math.floor(Date.now() / 1000);
  let source = readFileSync(workflow, 'utf8');
  if (args.length) {
    const next = eligibleRevision(mainHistory, now);
    source = source.replace(reference, (_match, prefix) => prefix + next);
    verifyPin(source, mainHistory, now);
    writeFileSync(workflow, source);
  }
  console.log(verifyPin(source, mainHistory, now));
}
