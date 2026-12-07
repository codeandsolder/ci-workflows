#!/usr/bin/env node
// Discover caller Git-tracked sources, never generated CI checkout files.
import { execFileSync } from 'node:child_process';
import { lstatSync, openSync, readSync, closeSync, writeFileSync } from 'node:fs';
import { basename, resolve, sep } from 'node:path';

const [rootArgument, manifestArgument, outputArgument] = process.argv.slice(2);
if (!rootArgument || !manifestArgument) {
  console.error('Usage: node languages/detect.mjs <caller-root> <manifest-json> [github-output]');
  process.exit(2);
}
const root = resolve(rootArgument);
const tracked = execFileSync('git', ['-C', root, 'ls-files', '--cached', '--full-name', '-z'], {
  maxBuffer: 64 * 1024 * 1024,
}).toString('utf8').split('\0').filter(Boolean);

const sources = { java: [], rust: [], javascript: [], typescript: [], python: [], wgsl: [], shell: [] };
const extensions = new Map([
  ['js', 'javascript'], ['mjs', 'javascript'], ['cjs', 'javascript'], ['jsx', 'javascript'],
  ['ts', 'typescript'], ['mts', 'typescript'], ['cts', 'typescript'], ['tsx', 'typescript'],
  ['py', 'python'], ['pyi', 'python'], ['pyw', 'python'],
  ['sh', 'shell'], ['bash', 'shell'], ['zsh', 'shell'],
]);
const shebang = Buffer.alloc(256);
function shebangShell(actual) {
  const fd = openSync(actual, 'r');
  try {
    const count = readSync(fd, shebang, 0, shebang.length, 0);
    return /^#![^\n]*(?:\/|\s)(?:ba|da|k|z)?sh(?:\s|$)/.test(shebang.toString('utf8', 0, count).split('\n', 1)[0]);
  } finally {
    closeSync(fd);
  }
}
for (const path of tracked) {
  const name = basename(path);
  const dot = name.lastIndexOf('.');
  const extension = dot === -1 ? '' : name.slice(dot + 1);
  let language;
  if (extension === 'java' || extension === 'wgsl') language = extension;
  else if (extension === 'rs') language = 'rust';
  else language = extensions.get(extension.toLowerCase());
  // Only names without a dotted suffix can be extensionless shell scripts.
  if (!language && /\.[^/]+$/.test(name)) continue;
  const actual = resolve(root, path);
  if (!actual.startsWith(root + sep)) {
    throw new Error('Git listed a path outside the caller checkout: ' + path);
  }
  if (!lstatSync(actual, { throwIfNoEntry: false })?.isFile()) continue;
  if (language) sources[language].push(path);
  else if (shebangShell(actual)) sources.shell.push(path);
}
const { java, rust, javascript, typescript, python, wgsl, shell } = sources;
const report = {
  format: 1, java, rust, javascript, typescript, python, wgsl, shell,
  has_java: java.length > 0, has_rust: rust.length > 0,
  has_javascript: javascript.length + typescript.length > 0,
  has_python: python.length > 0, has_wgsl: wgsl.length > 0, has_shell: shell.length > 0,
};
writeFileSync(resolve(manifestArgument), JSON.stringify(report) + '\n');
const lines = Object.entries(sources).flatMap(([lang, paths]) => [
  'has_' + lang + '=' + (report['has_' + lang] ?? paths.length > 0),
  lang + '_count=' + paths.length,
]);
if (outputArgument) {
  writeFileSync(resolve(outputArgument), lines.join('\n') + '\n', { flag: 'a' });
}
console.log('Tracked sources: ' + ['java', 'rust', 'javascript', 'typescript', 'python', 'wgsl', 'shell']
  .map(lang => lang + ' ' + report[lang].length).join(', '));
