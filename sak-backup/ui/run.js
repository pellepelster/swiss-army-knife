// a run of restic for a backup plan of this computer (BACKUP-3, BACKUP-5), a backup or a restore, on
// a page of its own: the password comes from SAK_BACKUP_REPO_PASSWORD, which rust reads, the
// keychain, or the dialog (twice on the first backup into a repository, again when it was wrong); the
// page shows the progress and ends with what restic did, what it skipped, or why it failed (UX-15).
// One run at a time; it goes on while another page is open, and its row opens its page again
import { withPassword } from './password-dialog.js';
import { signedOut } from './rows.js';
import { NotAsked, asOwner, isOthers, isOwn } from './run-owner.js';
import { confirmAction } from './shared/confirm-dialog.js';
import { errorOf, errorText, failedText } from './shared/errors.js';
import { $, Channel, invoke, setFailure, setStatus, text } from './shared/views.js';

// the text of a failure of restic or of the instance (UX-15), in the text of `key` when there is one
// and the failure does not say all by itself (`failedText`); null when the session is gone and the
// sign-in shows. `repository` is the name of the repository the call was for
export function runFailure(failure, shell, repository, key = null) {
  if (signedOut(failure, shell)) return null;
  // rust does not know the name
  if (errorOf(failure, 'app.repository_missing')) return text('ui.plans.run_repository_missing', { repository });
  return key ? failedText(key, failure) : errorText(failure);
}

const progress = $('run-progress');
const bar = $('run-bar');
const status = $('run-status');
const numbers = $('run-numbers');
// what restic does, as in a terminal: the files it reads and what it skipped. Apart from the live
// region: it changes too often to be read out
const log = $('run-log');
const close = $('run-close');

// a failure that does not fit is a box that scrolls, also with the keyboard (style.css: .run-long);
// its size changes with its text and when the page shows
new ResizeObserver(() => {
  const long = status.scrollHeight > status.clientHeight + 1;
  status.classList.toggle('run-long', long);
  if (long) status.tabIndex = 0;
  else status.removeAttribute('tabindex');
}).observe(status);

// how many skipped paths the list shows, then "and n more"; rust sends no more of them than this
// (core/restic.rs: Skipped::SHOWN), then their number. The command line of a backup says them all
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
let logTimer = null;

function clearLog() {
  clearTimeout(logTimer);
  logTimer = null;
  skippedCount = 0;
  pending = [];
  files = [];
  skippedMore = null;
  lastFile = null;
  log.replaceChildren();
}

function logLine(kind, message) {
  const line = document.createElement('li');
  line.className = `run-log-${kind}`;
  line.textContent = message;
  return line;
}

// the log follows its end unless the user scrolled up to read
function flushLog() {
  logTimer = null;
  const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 4;
  const lines = document.createDocumentFragment();
  for (const { kind, message } of pending) {
    const line = logLine(kind, message);
    if (kind === 'file') files.push(line);
    lines.append(line);
  }
  pending = [];
  log.append(lines);
  while (files.length > MAX_FILES) files.shift().remove();
  if (skippedCount > MAX_SKIPPED) {
    skippedMore ??= logLine('skipped', '');
    skippedMore.textContent = text('ui.plans.run_skipped_more', { count: skippedCount - MAX_SKIPPED });
    // the last line, below the files that came after it
    log.append(skippedMore);
  }
  log.hidden = !running && log.childElementCount === 0;
  if (atEnd) log.scrollTop = log.scrollHeight;
}

function toLog(kind, message) {
  pending.push({ kind, message });
  logTimer ??= setTimeout(flushLog, 100);
}

// the file restic reads now, a line when it is another one
function addFile(path) {
  if (!path || path === lastFile) return;
  lastFile = path;
  toLog('file', path);
}

// another path that was skipped
function addSkipped(message) {
  skippedCount += 1;
  if (skippedCount <= MAX_SKIPPED) toLog('skipped', message);
  // past the log: its line of the rest changes
  else logTimer ??= setTimeout(flushLog, 100);
}

// the paths past the log, `count` of them so far
function moreSkipped(count) {
  skippedCount = MAX_SKIPPED + count;
  logTimer ??= setTimeout(flushLog, 100);
}

function showSkipped(messages, more = 0) {
  clearLog();
  for (const message of messages) addSkipped(message);
  if (more > 0) skippedCount = MAX_SKIPPED + more;
  clearTimeout(logTimer);
  flushLog();
}

let shell = null;
// the backup plan whose run the page shows, the name of its repository and what the run does,
// 'backup' or 'restore', and whose it is (shell.user); and whether restic runs for it. It goes on
// when the session ends, also while another user is signed in: the run is then nobody's on the pages
let shown = null;
let running = false;
// whether a snapshot or a repository is deleted
let changing = false;
// the whole percent of the backup that runs, null before restic tells it and for a restore
let percent = null;
const listeners = new Set();

export function initRun(pageShell) {
  shell = pageShell;
}

// told when a run starts or ends and when its percent changes, so the rows change their button and
// their look
export function onRunsChanged(listener) {
  listeners.add(listener);
}

// whether something changes a repository, for whoever: a run, or a delete of a snapshot or of a
// repository (`whileChanging`). One at a time
export function isRunning() {
  return running || changing;
}

// `work` deletes a snapshot or a repository: the rows know of it as of a run
export async function whileChanging(work) {
  changing = true;
  changed();
  try {
    return await work();
  } finally {
    changing = false;
    changed();
  }
}

// the id of the backup plan restic runs for, null while none of this user runs: another user, also
// of another instance, may have a plan of the same id
export function runningPlan() {
  return running && isOwn(shown, shell.user()) ? shown.plan.id : null;
}

// whether the run of the page is one of another user (run-owner.js)
function isShownOthers() {
  return isOthers(shown, shell.user());
}

// how far the run is, 0 to 100, null when it does not say (style.css: .row-running)
export function runProgress() {
  return running ? percent : null;
}

// the entry of the backup plans in the navigation shows that a run goes on, on every page
function changed() {
  document.querySelector('#nav [data-page="plans"]')?.toggleAttribute('data-running', running);
  for (const listener of listeners) listener();
}

// bytes in the unit that fits, in the locale of the user
export function size(bytes) {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: unit === 0 ? 0 : 1 }).format(value)} ${units[unit]}`;
}

// a time left, in its largest units
export function duration(seconds) {
  if (seconds < 60) return text('common.duration.seconds', { seconds });
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return text('common.duration.minutes', { minutes });
  return text('common.duration.hours', { hours: Math.floor(minutes / 60), minutes: minutes % 60 });
}

// how far a backup is: the files and bytes, how fast restic reads them, and the time left
function progressText(event) {
  const parts = [text('ui.plans.run_progress', {
    files: event.files_done,
    total: event.total_files,
    done: size(event.bytes_done),
    size: size(event.total_bytes),
  })];
  if (event.bytes_per_second != null) parts.push(text('common.progress.rate', { rate: size(event.bytes_per_second) }));
  if (event.seconds_remaining != null && event.percent < 100) parts.push(text('common.progress.left', { left: duration(event.seconds_remaining) }));
  return parts.join(' · ');
}

// nothing of the run of another user stays on its page, and no row is its one; for the one who
// signs in. A run that goes on does so without its page
export function forgetOthersRun() {
  if (isShownOthers()) clearRun();
  changed();
}

function clearRun() {
  if (!running) shown = null;
  setStatus(status, '');
  progress.hidden = true;
  numbers.hidden = true;
  numbers.textContent = '';
  clearLog();
  log.hidden = true;
}

// the run is over: nothing of it for another user; while nobody is signed in it stays for its user
function runEnded() {
  if (isShownOthers()) clearRun();
  else if (shell.user() === null) shell.afterSignIn(shown.owner, showRun);
}

// the page of the run, as it is
export function showRun() {
  const title = shown.kind === 'restore' ? 'ui.plans.restore_title' : 'ui.plans.run_title';
  shell.title(text(title, { name: shown.plan.name, repository: shown.repository }));
  shell.toolbar();
  log.setAttribute('aria-label', text('ui.plans.run_log_label'));
  shell.page('page-run');
}

// a backup is cancelled, a restore goes on when the page is left
close.addEventListener('click', () => {
  if (running && shown.kind === 'backup') invoke('cancel_backup');
  else shell.open('plans');
});

function hideProgress() {
  progress.hidden = true;
  numbers.hidden = true;
}

// `work` as the run of the page, with what its button and its status say meanwhile; it throws the
// error the work ended with
async function asRun(button, said, work) {
  running = true;
  percent = null;
  changed();
  hideProgress();
  clearLog();
  // the log fills the page while the run goes on, also before its first line
  log.hidden = false;
  close.textContent = button;
  setStatus(status, said);
  try {
    await work();
  } catch (failure) {
    hideProgress();
    setStatus(status, '');
    throw failure;
  } finally {
    running = false;
    percent = null;
    // an empty log goes with the run
    clearTimeout(logTimer);
    flushLog();
    close.textContent = text('ui.plans.run_back');
    runEnded();
    changed();
  }
}

// one backup of restic
async function backUp(password, init, remember) {
  const onEvent = new Channel();
  onEvent.onmessage = (event) => {
    if (isShownOthers()) return;
    if (event.kind === 'initializing') {
      setStatus(status, text('ui.plans.run_initializing'));
    } else if (event.kind === 'progress') {
      progress.hidden = false;
      progress.setAttribute('aria-label', text('ui.plans.run_progress_label'));
      const now = event.percent;
      bar.style.width = `${now}%`;
      progress.setAttribute('aria-valuenow', String(now));
      // the row of the plan follows each whole percent
      if (now !== percent) {
        percent = now;
        changed();
      }
      // the numbers change each second: in a line that is not read out (DA-24); the start is over
      if (status.textContent === text('ui.plans.run_starting')) setStatus(status, '');
      numbers.hidden = false;
      numbers.textContent = progressText(event);
      addFile(event.current_file);
    } else if (event.kind === 'expiring') {
      hideProgress();
      setStatus(status, text('ui.plans.run_expiring'));
    } else if (event.kind === 'skipped') {
      addSkipped(text('common.run.skipped', { message: event.message }));
    } else if (event.kind === 'skipped_more') {
      moreSkipped(event.count);
    }
  };
  const summary = await invoke('run_backup', { id: shown.plan.id, password, init, remember, onEvent });
  hideProgress();
  const done = text('ui.plans.run_done', {
    new: summary.filesNew,
    changed: summary.filesChanged,
    added: size(summary.dataAdded),
  });
  // the backup is done either way; then what went of the older snapshots (BACKUP-8), none after an
  // empty snapshot (BK-13)
  if (summary.empty) {
    setFailure(status, `${done} ${text('ui.plans.run_empty')}`);
  } else if (summary.expireFailed) {
    // the text of a cancel says that the backup was cancelled, but it is done
    const why = errorOf(summary.expireFailed, 'app.cancelled')
      ? text('common.run.expire_cancelled')
      : text('common.run.expire_failed', { error: errorText(summary.expireFailed) });
    setFailure(status, `${done} ${why}`);
  } else if (summary.removed > 0) {
    setStatus(status, `${done} ${text('ui.plans.run_removed', { count: summary.removed })}`);
  } else {
    setStatus(status, done);
  }
}

// a run on its page with the password it needs (`withPassword`): back to the backup plans when the
// user cancelled, else its failure on the page (UX-15), `failed` is the key of its text. Each call is
// one of the user who started the run (`asOwner`)
async function withRunPassword(options, call, failed) {
  const mine = shown;
  try {
    const done = await withPassword(options, asOwner(mine, shell.user, call));
    if (done === null && isOwn(mine, shell.user())) shell.open('plans');
  } catch (caught) {
    const notAsked = caught instanceof NotAsked;
    // of another user, or cleared for one; nothing to say when it did not start
    if (shown !== mine || isShownOthers() || (notAsked && !caught.started)) return;
    const failure = notAsked ? caught.failure : caught;
    const said = runFailure(failure, shell, mine.repository, failed);
    if (said !== null) setFailure(status, said);
  }
}

// runs the backup plan on its page, asking for the password as long as it is needed; twice for a
// new repository. `repository` is the name of its repository
export async function startRun(plan, repository) {
  if (isRunning()) return;
  shown = { plan, repository, kind: 'backup', owner: shell.user() };
  showRun();
  const create = {
    hint: text('ui.plans.run_init_hint', { repository }),
    // a new repository with the password of SAK_BACKUP_REPO_PASSWORD: only when the user says so (BK-6)
    confirm: () =>
      confirmAction({
        title: text('ui.plans.run_init_environment_title', { repository }),
        message: text('ui.plans.run_init_environment', { repository }),
        action: text('ui.plans.run_init_environment_action'),
      }),
    // the keychain can not be read: it may have the password of a repository that had backups (BK-6)
    confirmUnreadable: () =>
      confirmAction({
        title: text('ui.plans.run_init_environment_title', { repository }),
        message: text('ui.plans.run_init_unreadable', { repository }),
        action: text('ui.plans.run_init_environment_action'),
        danger: true,
      }),
  };
  await withRunPassword(
    { title: text('ui.plans.run'), action: text('ui.plans.run_start'), create },
    (password, remember, init) =>
      asRun(text('ui.plans.run_cancel'), text('ui.plans.run_starting'), () => backUp(password, init, remember)),
    'ui.plans.run_failed',
  );
}

// restores the newest snapshot of the backup plan on its page, below target or where the files were
// for null; asking for the password as long as it is needed
export async function startRestore(plan, repository, target) {
  if (isRunning()) return;
  shown = { plan, repository, kind: 'restore', owner: shell.user() };
  showRun();
  await withRunPassword(
    { title: text('ui.plans.restore'), hint: plan.name },
    (password, remember) =>
      asRun(text('ui.plans.run_back'), text('ui.plans.restoring', { name: plan.name }), () => restore(target, password, remember)),
    'ui.plans.restore_failed',
  );
}

// one restore of restic, maybe skipping files
async function restore(target, password, remember) {
  try {
    const summary = await invoke('restore_backup', { id: shown.plan.id, target, password, remember });
    // the first ones, and how many more (BK-14); a stand-in of rust in a test may leave out the number
    const more = summary.skippedMore ?? 0;
    const count = summary.skipped.length + more;
    if (count > 0) {
      setFailure(status, text('ui.plans.restore_skipped', { count }));
      showSkipped(summary.skipped, more);
    } else {
      const name = shown.plan.name;
      setStatus(status, target ? text('ui.plans.restored_to', { name, target }) : text('ui.plans.restored', { name }));
    }
  } catch (failure) {
    // a later part failed: what the ones before skipped
    showSkipped(errorOf(failure, 'app.restored_partly')?.data.skipped ?? []);
    throw failure;
  }
}
