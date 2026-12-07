import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const workflow = fileURLToPath(new URL('../.github/workflows/provider-ci.yml', import.meta.url));
const quarantineSeconds = 7 * 24 * 60 * 60;
const reference = /(\buses:\s*codeandsolder\/ci-workflows\/\.github\/workflows\/[a-z0-9-]+\.yml@)([^\s#]+)([^\n]*)/g;

export function verifyPin(source, mainHistory, approvedHistory, now) {
  const pins = [...source.matchAll(reference)];
  if (pins.length === 0) throw new Error('No pinned shared provider workflows');
  if (pins.some(pin => pin[3].trim() !== '# ci-for-ci')) throw new Error('Provider self-pins must track ci-for-ci');
  const revisions = new Set(pins.map(pin => pin[2]));
  if (revisions.size !== 1) throw new Error('Shared provider workflows must use one revision');
  const [revision] = revisions;
  if (!/^[a-f0-9]{40}$/.test(revision)) throw new Error('Provider must be pinned to an immutable SHA');
  if (!approvedHistory.includes(revision)) throw new Error('Provider revision is outside ci-for-ci first-parent history');
  const commit = mainHistory.find(entry => entry.sha === revision);
  if (!commit) throw new Error('Provider revision is not on first-parent main history');
  if (!Number.isSafeInteger(commit.time) || now - commit.time < quarantineSeconds) {
    throw new Error('Provider revision has not completed its seven-day quarantine');
  }
  return revision;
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
  console.log(verifyPin(readFileSync(workflow, 'utf8'), mainHistory, approvedHistory, Math.floor(Date.now() / 1000)));
}
