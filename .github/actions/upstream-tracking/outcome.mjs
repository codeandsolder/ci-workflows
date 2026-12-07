import { pathToFileURL } from 'node:url';

const sha = /^[a-f0-9]{40}$/;
const result = (state, reason = '') => ({ state, reason });

// A skipped job is not necessarily a failure: both source and crate
// quarantine are intentionally pending states. But after eligible validation,
// publication must actually succeed; missing outputs cannot masquerade as a
// green tracker or close its incident.
export function assessOutcome(run) {
  const stages = ['OBSERVE', 'PREPARE', 'GENERATE', 'VALIDATE', 'PUBLISH', 'RELEASE'];
  const failed = stages.filter(stage => ['failure', 'cancelled'].includes(run[stage]));
  if (failed.length) return result('failed', failed.map(stage => `${stage.toLowerCase()}: ${run[stage]}`).join('; '));
  if (run.OBSERVE !== 'success') return result('failed', 'Observation did not succeed');
  if (run.STATUS === 'quarantined') return result('pending', 'Upstream snapshot quarantine');
  if (run.STATUS === 'already-run') return result('idle');
  if (!['ready', 'current'].includes(run.STATUS)) return result('failed', 'Unknown observation status');

  let expected = run.BASE;
  if (run.STATUS === 'ready') {
    if (run.PREPARE !== 'success' || run.PREPARE_CHANGED !== 'true' || !sha.test(run.PREPARED_HEAD ?? '')) {
      return result('failed', 'Ready upstream snapshot has no prepared candidate');
    }
    expected = run.PREPARED_HEAD;
    if (run.GENERATION_REQUIRED === 'true') {
      if (run.GENERATE !== 'success') return result('failed', 'Required artifact generation did not succeed');
      if (run.GENERATE_ELIGIBLE === 'false') return result('pending', 'Generation dependency quarantine');
      if (!sha.test(run.GENERATED_HEAD ?? '')) return result('failed', 'Generation produced no candidate');
      expected = run.GENERATED_HEAD;
    }
  }
  if (run.VALIDATE !== 'success') return result('failed', 'Required validation did not succeed');
  if (run.STATUS === 'current' && run.CHECKED === 'false' && run.RELEASE_NEEDED === 'false') return result('idle');
  if (run.CHECKED !== 'true') return result('failed', 'Required validation was not performed');
  if (run.ELIGIBLE === 'false') return result('pending', 'Validation dependency quarantine');
  if (!['true','false'].includes(run.RUST) ||
      ((run.RUST === 'true' || run.RUST_TOOLCHAIN) && run.ELIGIBLE !== 'true')) {
    return result('failed', 'Required dependency eligibility was not confirmed');
  }
  if (!sha.test(expected ?? '') || run.VALIDATED_HEAD !== expected) return result('failed', 'Validation did not confirm the expected candidate revision');
  if (run.STATUS === 'ready' && run.PUBLISH !== 'success') return result('failed', 'Validated candidate was not published');
  if (!['true','false'].includes(run.RELEASE_NEEDED)) return result('failed', 'Release requirement was not determined');
  if (run.RELEASE_NEEDED === 'true' && run.RELEASE !== 'success') return result('failed', 'Required upstream release was not published');
  return result('recovered');
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  console.log(JSON.stringify(assessOutcome(process.env)));
}
