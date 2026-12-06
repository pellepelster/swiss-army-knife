// what restic does on the page of a run, as in a terminal: the files it reads and what it skipped.
// Apart from the live region: it changes too often to be read out
import { $, element, text } from './shared/views.js';

const log = $('run-log');

// how many skipped paths the list shows, then "and n more"; rust sends no more of them than this
// (core/restic/commands.rs: Skipped::SHOWN), then their number. The command line of a backup says
// them all
const MAX_SKIPPED = 1000;
// how many files the log keeps, the oldest go: one comes each second, the skipped ones all stay
const MAX_FILES = 500;
// how many were skipped, the lines the log does not have yet, the files in it, the line of the rest
// and the file of the last line
let skippedCount = 0;
let pending = [];
let files = [];
let skippedMore = null;
let lastFile = null;
// the log gets its lines together, not with a layout for each. No animation frame: there is none
// while the window is in the tray
let timer = null;
// while a run goes on the log shows, also before its first line; else only with lines
let live = false;

// an empty log, hidden
export function clearLog() {
  clearTimeout(timer);
  timer = null;
  skippedCount = 0;
  pending = [];
  files = [];
  skippedMore = null;
  lastFile = null;
  log.replaceChildren();
  log.hidden = true;
}

// a run starts: an empty log that shows
export function startLog() {
  clearLog();
  live = true;
  log.hidden = false;
}

// the run is over: the lines that wait now, an empty log goes with the run
export function endLog() {
  live = false;
  clearTimeout(timer);
  flush();
}

function line(kind, message) {
  return element('li', { class: `run-log-${kind}` }, [message]);
}

// the log follows its end unless the user scrolled up to read
function flush() {
  timer = null;
  const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 4;
  const lines = document.createDocumentFragment();
  for (const { kind, message } of pending) {
    const added = line(kind, message);
    if (kind === 'file') files.push(added);
    lines.append(added);
  }
  pending = [];
  log.append(lines);
  while (files.length > MAX_FILES) files.shift().remove();
  if (skippedCount > MAX_SKIPPED) {
    skippedMore ??= line('skipped', '');
    skippedMore.textContent = text('ui.plans.run_skipped_more', { count: skippedCount - MAX_SKIPPED });
    // the last line, below the files that came after it
    log.append(skippedMore);
  }
  log.hidden = !live && log.childElementCount === 0;
  if (atEnd) log.scrollTop = log.scrollHeight;
}

function later() {
  timer ??= setTimeout(flush, 100);
}

function toLog(kind, message) {
  pending.push({ kind, message });
  later();
}

// the file restic reads now, a line when it is another one
export function addFile(path) {
  if (!path || path === lastFile) return;
  lastFile = path;
  toLog('file', path);
}

// another path that was skipped
export function addSkipped(message) {
  skippedCount += 1;
  if (skippedCount <= MAX_SKIPPED) toLog('skipped', message);
  // past the log: its line of the rest changes
  else later();
}

// the paths past the log, `count` of them so far
export function moreSkipped(count) {
  skippedCount = MAX_SKIPPED + count;
  later();
}

// the paths a restore skipped, the first ones and how many more, at once
export function showSkipped(messages, more = 0) {
  clearLog();
  for (const message of messages) addSkipped(message);
  if (more > 0) skippedCount = MAX_SKIPPED + more;
  clearTimeout(timer);
  flush();
}

// its name for a screen reader, in the language of the texts
export function labelLog() {
  log.setAttribute('aria-label', text('ui.plans.run_log_label'));
}
