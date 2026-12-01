import { existsSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { isAbsolute, relative, resolve, sep } from 'node:path';
import { nextestOutcomes } from './compare.mjs';

// Timings are an advisory placement input. Test admission and coverage
// completeness are established independently by the verified collector.
export function parseTimings(text) {
  const records = JSON.parse(text);
  if (!Array.isArray(records)) throw new Error('test timings must be an array');
  const seen = new Set();
  return records.map(record => {
    const { binary_id, test_name, seconds } = record ?? {};
    if (typeof binary_id !== 'string' || !binary_id || binary_id.includes('\0') ||
        typeof test_name !== 'string' || !test_name || test_name.includes('\0') ||
        typeof seconds !== 'number' || !Number.isFinite(seconds) || seconds < 0 ||
        seconds > Number.MAX_SAFE_INTEGER / 1000) {
      throw new Error('invalid test timing record');
    }
    const key = binary_id + '\0' + test_name;
    if (seen.has(key)) throw new Error('duplicate test timing identity');
    seen.add(key);
    return { binary_id, test_name, seconds };
  });
}

export function extractTimings(nextestLines) {
  const outcomes = [...nextestOutcomes(nextestLines).values()];
  const measured = outcomes.filter(outcome => outcome.event === 'ok' && outcome.seconds !== null)
    .map(({ binaryId, testName, seconds }) => ({ binary_id: binaryId, test_name: testName, seconds }));
  return parseTimings(JSON.stringify(measured));
}

export function timingScopeKey(suites, environment) {
  // Unlike the coverage database, a new collector revision, compiler
  // revision or source commit does not invalidate a duration estimate.
  // Seed paths are deliberately absent from the persistent cache identity.
  return [environment, suites.map(({ suite, workspace }) => [
    workspace, suite.name, suite.cargo, suite.nextest, suite.continuous,
  ]).sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)))];
}

export function prepareTimings(entry, output, warn = console.warn) {
  let records = null;
  if (existsSync(entry.timing)) {
    try {
      records = parseTimings(readFileSync(entry.timing, 'utf8'));
      if (!records.length) records = null;
    } catch (error) {
      warn(entry.suite.name + ': ignoring unusable timing cache: ' + error.message);
    }
  }
  if (records === null && entry.suite['timing-seed']) {
    const root = realpathSync(entry.cwd);
    const path = realpathSync(resolve(root, entry.suite['timing-seed']));
    const rel = relative(root, path);
    if (!rel || isAbsolute(rel) || rel === '..' || rel.startsWith('..' + sep)) {
      throw new Error('timing-seed escapes its test workspace');
    }
    records = parseTimings(readFileSync(path, 'utf8'));
  }
  records ??= [];
  writeFileSync(output, JSON.stringify(records) + '\n');
  return records.length;
}
