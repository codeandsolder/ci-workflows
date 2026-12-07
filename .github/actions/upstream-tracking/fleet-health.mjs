import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { pathToFileURL } from 'node:url';
import { validAttemptRun } from './observe.mjs';

const exec = promisify(execFile);
const owner = 'codeandsolder';
const maxAge = 48 * 60 * 60 * 1000;
const title = 'Upstream tracking fleet health';
// Retain the audited enrollment so a deleted or renamed workflow cannot vanish
// from the report. Archived repositories are explicitly retired by GitHub.
export const enrolled = new Set(['oxc', 'liberta', 'cargo-affected', 'wreq-exp', 'btls-fast', 'occt-wasm-truck', 'hayro', 'waffle', 'ngspice', 'ghidra-firmware-utils']);
const caller = /^\s*uses:\s*['"]?codeandsolder\/ci-workflows\/\.github\/workflows\/upstream-tracking\.yml@/m;
const candidate = /(?:upstream|sync|track)/i;
const timestamp = value => typeof value === 'string' ? Date.parse(value) : NaN;

export function assess({ workflow, scheduled, observation, attempt }, now) {
  const problems = [];
  if (workflow.state !== 'active') problems.push(`Workflow ${workflow.state}`);
  const created = timestamp(scheduled?.created_at);
  if (!Number.isFinite(created)) problems.push('No scheduled run');
  else if (now - created >= maxAge) problems.push('No scheduled run in 48 hours');
  if (scheduled?.status === 'completed' && scheduled.conclusion !== 'success') problems.push(`Scheduled run: ${scheduled.conclusion}`);
  if (!Number.isSafeInteger(observation?.lastAttempt) || observation.lastAttempt < 0 || !Array.isArray(observation.observations) || !observation.observations.length || typeof observation.source !== 'string') problems.push('Missing or invalid observation state');
  else if (now - observation.lastAttempt >= maxAge) problems.push('Observation state stale (48 hours)');
  else if (observation.lastAttempt > now) problems.push('Observation clock in future');
  const run = observation?.attemptRun;
  if (run !== undefined) {
    if (!validAttemptRun(run) || attempt?.id !== run.id || attempt.run_attempt !== run.attempt ||
        attempt.workflow_id !== workflow.id || !['schedule', 'workflow_dispatch'].includes(attempt.event)) {
      problems.push('Cannot verify recorded observation attempt');
    } else if (attempt.status === 'completed' && attempt.conclusion !== 'success' &&
        !(scheduled?.id === run.id && scheduled.run_attempt === run.attempt && scheduled.conclusion === attempt.conclusion)) {
      problems.push(`Observation attempt ${run.id}/${run.attempt}: ${attempt.conclusion}`);
    }
  }
  return problems;
}

async function gh(args, input) {
  const { stdout } = await exec('gh', args, { timeout: 60_000, maxBuffer: 8 * 1024 * 1024, ...(input === undefined ? {} : { input }) });
  return stdout;
}
async function api(path, paginate = false) {
  return JSON.parse(await gh(['api', ...(paginate ? ['--paginate', '--slurp'] : []), path]));
}
const contents = async (repo, path, branch) => {
  const result = await api(`repos/${repo}/contents/${path}?ref=${encodeURIComponent(branch)}`);
  if (result.encoding !== 'base64') throw new Error('Unsupported file encoding');
  return Buffer.from(result.content, 'base64').toString('utf8');
};

async function inspect(repo, now) {
  const name = repo.full_name;
  const known = enrolled.has(repo.name.toLowerCase());
  const found = [];
  const pages = await api(`repos/${name}/actions/workflows?per_page=100`, true);
  for (const workflow of pages.flatMap(page => page.workflows)) {
    if (!candidate.test(workflow.path) && !known) continue;
    if (!workflow.path.startsWith('.github/workflows/')) continue;
    let source;
    try { source = await contents(name, workflow.path, repo.default_branch); }
    catch (error) {
      // GitHub retains Actions records for workflows no longer on main.
      if (/HTTP 404/.test(String(error.stderr ?? error.message))) continue;
      throw error;
    }
    if (!caller.test(source)) continue;
    const errors = [];
    let scheduled, observation, attempt;
    try {
      const runs = await api(`repos/${name}/actions/workflows/${workflow.id}/runs?event=schedule&branch=${encodeURIComponent(repo.default_branch)}&per_page=1`);
      scheduled = runs.workflow_runs[0];
    } catch { errors.push('Scheduled run API unavailable'); }
    try { observation = JSON.parse(await contents(name, 'observations.json', 'automation/upstream-observations')); }
    catch { errors.push('Observation state API unavailable'); }
    if (validAttemptRun(observation?.attemptRun)) {
      const run = observation.attemptRun;
      try { attempt = await api(`repos/${name}/actions/runs/${run.id}/attempts/${run.attempt}`); }
      catch { /* assess flags an unverified recorded attempt */ }
    }
    const failedAttempt = attempt?.status === 'completed' && attempt.conclusion !== 'success';
    found.push({ repo: name, workflow: workflow.path, url: (failedAttempt ? attempt.html_url : scheduled?.html_url) ?? workflow.html_url, problems: [...errors, ...assess({workflow, scheduled, observation, attempt}, now)] });
  }
  if (known && !found.length) found.push({ repo: name, problems: ['Enrolled repository has no shared tracker caller'] });
  return found;
}

export function report(rows) {
  const bad = rows.filter(row => row.problems.length);
  return { bad, markdown: ['Independent daily check of public shared-tracker callers. A failed API lookup is not a healthy result.', '', `${rows.length} tracker/inventory records; ${bad.length} require attention.`, '', ...bad.map(row => `- ${row.url ? `[${row.repo}](${row.url})` : row.repo}: ${row.problems.join('; ')}`)].join('\n') };
}

async function main() {
  const now = Date.now();
  const repos = (await api(`users/${owner}/repos?type=owner&per_page=100`, true)).flat();
  const listed = new Set(repos.map(repo => repo.name.toLowerCase()));
  const rows = [...enrolled].filter(name => !listed.has(name)).map(name => ({repo: `${owner}/${name}`, problems: ['Enrolled repository missing from public inventory']}));
  const active = repos.filter(repo => !repo.archived && !repo.disabled && repo.name !== 'ci-workflows');
  // Bounded parallelism avoids exhausting the API secondary rate limit.
  for (let i = 0; i < active.length; i += 4) {
    const results = await Promise.all(active.slice(i, i + 4).map(async repo => {
      try { return await inspect(repo, now); }
      catch { return [{repo: repo.full_name, problems: ['Cannot verify tracker inventory via API']}]; }
    }));
    rows.push(...results.flat());
  }
  rows.sort((a,b) => a.repo.localeCompare(b.repo) || (a.workflow ?? '').localeCompare(b.workflow ?? ''));
  const { bad, markdown } = report(rows);
  console.log(markdown);
  if (process.argv.includes('--report')) {
    const repo = `${owner}/ci-workflows`;
    const issues = JSON.parse(await gh(['issue','list','-R',repo,'--state','open','--limit','100','--json','title,number']));
    const issue = issues.find(item => item.title === title);
    if (bad.length) {
      const args = issue ? ['issue','edit',String(issue.number)] : ['issue','create','--title',title];
      await gh([...args,'-R',repo,'--body',markdown]);
    } else if (issue) await gh(['issue','close',String(issue.number),'-R',repo,'--comment','All enrolled and discovered public trackers are healthy.']);
  }
  if (bad.length) process.exitCode = 1;
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();
