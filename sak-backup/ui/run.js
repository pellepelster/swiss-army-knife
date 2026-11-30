// a run of restic for a backup plan of this computer (BACKUP-3, BACKUP-5), a backup or a restore, on
// a page of its own: the password comes from SAK_BACKUP_REPO_PASSWORD, which rust reads, the
// keychain, or the dialog (twice on the first backup into a repository, again when it was wrong); the
// page shows the progress and ends with what restic did, what it skipped, or why it failed (UX-15).
// One run at a time; it goes on while another page is open, and its row opens its page again
import { withPassword } from './password-dialog.js';
import { signedOut } from './rows.js';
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
// the file restic reads now, apart from the live region: it changes too often to be read out
const file = $('run-file');
const skipped = $('run-skipped');
const close = $('run-close');

// a failure that does not fit is a box that scrolls, also with the keyboard (style.css: .run-long);
// its size changes with its text and when the page shows
new ResizeObserver(() => {
  const long = status.scrollHeight > status.clientHeight + 1;
  status.classList.toggle('run-long', long);
  if (long) status.tabIndex = 0;
  else status.removeAttribute('tabindex');
}).observe(status);

// another path that was skipped; the list follows it unless the user scrolled up to read
function addSkipped(message) {
  const atEnd = skipped.scrollHeight - skipped.scrollTop - skipped.clientHeight < 4;
  const line = document.createElement('li');
  line.textContent = message;
  skipped.append(line);
  if (atEnd) skipped.scrollTop = skipped.scrollHeight;
}

let shell = null;
// the backup plan whose run the page shows, the name of its repository and what the run does,
// 'backup' or 'restore', and whose it is (shell.user); and whether restic runs for it. It goes on
// when the session ends, also while another user is signed in: the run is then nobody's on the pages
let shown = null;
let running = false;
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

// whether restic runs, for whoever: one run at a time
export function isRunning() {
  return running;
}

// the id of the backup plan restic runs for, null while none of this user runs: another user, also
// of another instance, may have a plan of the same id
export function runningPlan() {
  return running && isOwn() ? shown.plan.id : null;
}

function isOwn() {
  return shown !== null && shown.owner === shell.user();
}

// whether someone else is signed in than the one of the run, not only nobody
function isOthers() {
  return shown !== null && shell.user() !== null && !isOwn();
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
  if (isOthers()) clearRun();
  changed();
}

function clearRun() {
  if (!running) shown = null;
  setStatus(status, '');
  progress.hidden = true;
  numbers.hidden = true;
  numbers.textContent = '';
  file.hidden = true;
  file.textContent = '';
  file.title = '';
  skipped.replaceChildren();
}

// the run is over: nothing of it for another user; while nobody is signed in it stays for its user
function runEnded() {
  if (isOthers()) clearRun();
  else if (shell.user() === null) shell.afterSignIn(shown.owner, showRun);
}

// the page of the run, as it is
export function showRun() {
  const title = shown.kind === 'restore' ? 'ui.plans.restore_title' : 'ui.plans.run_title';
  shell.title(text(title, { name: shown.plan.name, repository: shown.repository }));
  shell.toolbar();
  skipped.setAttribute('aria-label', text('ui.plans.run_skipped_label'));
  shell.page('page-run');
}

// a backup is cancelled, a restore goes on when the page is left
close.addEventListener('click', () => {
  if (running && shown.kind === 'backup') invoke('cancel_backup');
  else shell.open('plans');
});

// one run of restic; it throws the error it ended with
async function run(password, init, remember) {
  running = true;
  percent = null;
  changed();
  progress.hidden = true;
  file.hidden = true;
  numbers.hidden = true;
  skipped.replaceChildren();
  close.textContent = text('ui.plans.run_cancel');
  setStatus(status, text('ui.plans.run_starting'));
  const onEvent = new Channel();
  onEvent.onmessage = (event) => {
    if (isOthers()) return;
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
      // the start of a long path goes, its end tells the file (style.css)
      file.hidden = !event.current_file;
      file.textContent = event.current_file ? `\u200e${event.current_file}` : '';
      file.title = event.current_file ?? '';
    } else if (event.kind === 'expiring') {
      progress.hidden = true;
      file.hidden = true;
      numbers.hidden = true;
      setStatus(status, text('ui.plans.run_expiring'));
    } else if (event.kind === 'skipped') {
      addSkipped(text('common.run.skipped', { message: event.message }));
    }
  };
  try {
    const summary = await invoke('run_backup', { id: shown.plan.id, password, init, remember, onEvent });
    progress.hidden = true;
    file.hidden = true;
    numbers.hidden = true;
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
      const failed = summary.expireFailed;
      const signIn = errorOf(failed, 'app.signed_out');
      const why = signIn ? signIn.message : runFailure(failed, shell, shown.repository);
      setFailure(status, `${done} ${text('common.run.expire_failed', { error: why })}`);
      // the backup is done: its page shows again after the sign-in of the same user
      if (signIn && isOwn()) shell.signedOut({ then: showRun });
    } else if (summary.removed > 0) {
      setStatus(status, `${done} ${text('ui.plans.run_removed', { count: summary.removed })}`);
    } else {
      setStatus(status, done);
    }
  } catch (failure) {
    progress.hidden = true;
    file.hidden = true;
    numbers.hidden = true;
    setStatus(status, '');
    throw failure;
  } finally {
    running = false;
    percent = null;
    close.textContent = text('ui.plans.run_back');
    runEnded();
    changed();
  }
}

// a run whose user is not signed in any more: the password is not asked for. `started` is whether
// its call was made, `failure` what it failed with then, which can be anything
class NotAsked extends Error {
  constructor(started, failure) {
    super();
    this.started = started;
    this.failure = failure;
  }
}

// a run on its page with the password it needs (`withPassword`): back to the backup plans when the
// user cancelled, else its failure on the page (UX-15), `failed` is the key of its text. Each call is
// one of the user who started the run: the id of the plan would be one of another user, and nobody
// else is asked for the password
async function withRunPassword(options, call, failed) {
  const mine = shown;
  const isMine = () => mine.owner === shell.user();
  const asMine = async (...given) => {
    if (!isMine()) throw new NotAsked(false);
    try {
      return await call(...given);
    } catch (failure) {
      throw isMine() ? failure : new NotAsked(true, failure);
    }
  };
  try {
    const done = await withPassword(options, asMine);
    if (done === null && isMine()) shell.open('plans');
  } catch (caught) {
    const notAsked = caught instanceof NotAsked;
    // of another user, or cleared for one; nothing to say when it did not start
    if (shown !== mine || isOthers() || (notAsked && !caught.started)) return;
    const failure = notAsked ? caught.failure : caught;
    const said = runFailure(failure, shell, mine.repository, failed);
    if (said !== null) setFailure(status, said);
  }
}

// runs the backup plan on its page, asking for the password as long as it is needed; twice for a
// new repository. `repository` is the name of its repository
export async function startRun(plan, repository) {
  if (running) return;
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
    (password, remember, init) => run(password, init, remember),
    'ui.plans.run_failed',
  );
}

// restores the newest snapshot of the backup plan on its page, below target or where the files were
// for null; asking for the password as long as it is needed
export async function startRestore(plan, repository, target) {
  if (running) return;
  shown = { plan, repository, kind: 'restore', owner: shell.user() };
  showRun();
  await withRunPassword(
    { title: text('ui.plans.restore'), hint: plan.name },
    (password, remember) => restore(target, password, remember),
    'ui.plans.restore_failed',
  );
}

// one restore of restic, maybe skipping files; it throws the error it ended with
async function restore(target, password, remember) {
  running = true;
  percent = null;
  changed();
  progress.hidden = true;
  file.hidden = true;
  numbers.hidden = true;
  skipped.replaceChildren();
  close.textContent = text('ui.plans.run_back');
  setStatus(status, text('ui.plans.restoring', { name: shown.plan.name }));
  try {
    const summary = await invoke('restore_backup', { id: shown.plan.id, target, password, remember });
    if (summary.skipped.length > 0) {
      setFailure(status, text('ui.plans.restore_skipped', { count: summary.skipped.length }));
      skipped.replaceChildren(
        ...summary.skipped.map((file) => {
          const line = document.createElement('li');
          line.textContent = file;
          return line;
        }),
      );
    } else {
      const name = shown.plan.name;
      setStatus(status, target ? text('ui.plans.restored_to', { name, target }) : text('ui.plans.restored', { name }));
    }
  } catch (failure) {
    setStatus(status, '');
    throw failure;
  } finally {
    running = false;
    runEnded();
    changed();
  }
}
