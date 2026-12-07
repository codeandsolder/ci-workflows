import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

// The two literal pins are needed by GitHub Actions and by the immutable
// local CI planner. Promote them in one reviewed provider PR, through the validated source-only ci-policy branch.
const targets = [
  ['../.github/workflows/rust-sccache.yml', /(repository: codeandsolder\/rust-skills2\n\s+ref: )([a-f0-9]{40})( # ci-policy)/g],
  ['../.github/workflows/source-quality.yml', /(uses: codeandsolder\/rust-skills2\/\.github\/actions\/python-strict@)([a-f0-9]{40})( # ci-policy)/g],
];

function pins() {
  return targets.map(([name, pattern]) => {
    const path = fileURLToPath(new URL(name, import.meta.url));
    const content = readFileSync(path, 'utf8');
    const matches = [...content.matchAll(pattern)];
    if (matches.length !== 1) throw new Error('Expected exactly one strict policy pin in ' + name);
    return {path, content, pattern, revision: matches[0][2]};
  });
}

export function verifyPins() {
  const revisions = new Set(pins().map(pin => pin.revision));
  if (revisions.size !== 1) throw new Error('Integrated Rust and Python strict policy pins differ');
  return [...revisions][0];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.length === 2) console.log(verifyPins());
  else {
    if (process.argv.length !== 4) throw new Error('Usage: promote-strict-policy.mjs [RUST_SKILLS2_MIRROR MERGED_SHA]');
    const [, , mirror, revision] = process.argv;
    if (!/^[a-f0-9]{40}$/.test(revision)) throw new Error('Expected full immutable strict policy SHA');
    const git = (...args) => execFileSync('git', ['-C', mirror, ...args], {encoding:'utf8'}).trim();
    git('merge-base', '--is-ancestor', revision, 'origin/ci-policy');
    for (const file of ['scripts/strict_clippy.sh', '.github/actions/python-strict/action.yml', 'policy-wasm/module.json']) {
      git('cat-file', '-e', revision + ':' + file);
    }
    for (const pin of pins()) {
      writeFileSync(pin.path, pin.content.replace(pin.pattern, (_match, prefix, _old, suffix) => prefix + revision + suffix));
    }
    console.log(verifyPins());
  }
}
