// the snapshots of a repository (BACKUP-3): restic of this computer lists them with the password of
// SAK_BACKUP_REPO_PASSWORD, the kept one or the one the dialog asks for, the newest first, and
// deletes one with the data no other snapshot needs; a snapshot of a backup of the user shows the
// name of the backup plan
import { passwordFromEnvironment, withPassword } from './password-dialog.js';
import { size } from './format.js';
import { loadFailed, repositoryOptions, runRows, thisComputer } from './rows.js';
import { isRunning, onRunsChanged, runFailure, whileChanging } from './run.js';
import { badge, copyEntry, disableFor, entry, row, rowDetail, rowError, rowName } from './shared/rows.js';
import { confirmAction } from './shared/confirm-dialog.js';
import { $, currentVisit, invoke, isCurrent, setFailure, setStatus, text } from './shared/views.js';

const form = $('snapshots-form');
const repository = $('snapshots-repository');
const submit = $('snapshots-submit');
const status = $('snapshots-status');
const list = $('snapshots-list');

let shell = null;
// this computer (rows.js: thisComputer)
let computer = null;
// the repository whose snapshots the list shows, its id and its name
let listed = null;
// the backup plans of the user, to name a snapshot by the plan it is of
let plans = [];
const runs = runRows();
onRunsChanged(runs.update);

export function initSnapshots(pageShell) {
  shell = pageShell;
}

export async function showSnapshots() {
  shell.title(text('ui.nav.snapshots'));
  shell.toolbar();
  shell.page('page-snapshots');
  // an answer that comes after another page was shown, or after another sign-in, changes nothing
  const visit = currentVisit();
  list.replaceChildren();
  runs.clear();
  setStatus(status, '');
  // not before the backup plans are loaded: the list names the snapshots by them
  submit.disabled = true;
  try {
    computer = await thisComputer();
    const [repositories, loaded] = await Promise.all([invoke('repositories'), invoke('plans')]);
    if (!isCurrent(visit)) return;
    plans = loaded;
    repositoryOptions(repository, repositories);
    // nothing to list without a repository: disabled, never hidden (UX-8)
    submit.disabled = repositories.length === 0;
    if (repositories.length === 0) setStatus(status, text('ui.snapshots.no_repository'));
    const fromEnvironment = await passwordFromEnvironment();
    if (!isCurrent(visit)) return;
    $('snapshots-intro').textContent = text(fromEnvironment ? 'ui.snapshots.intro_environment' : 'ui.snapshots.intro');
  } catch (error) {
    if (isCurrent(visit)) loadFailed(error, status, shell);
  }
}

function snapshotRow(snapshot) {
  // the time in the locale of the user (UX-5)
  const time = new Date(snapshot.time).toLocaleString();
  const id = badge(snapshot.shortId);
  id.classList.add('sak-mono');
  // the host restic gave the snapshots of this computer (core/machine.rs), not its host name alone (BK-12)
  const own = computer.resticHost !== null && snapshot.hostname === computer.resticHost;
  const badges = [id, badge(own ? text('ui.snapshots.this_computer') : snapshot.hostname)];
  // the backup plan it is of, as rust tells it; none when that is not known or the plan is gone
  const plan = plans.find((each) => each.id === snapshot.planId);
  if (plan) badges.push(badge(plan.name));
  const detail = rowDetail(snapshot.paths.join(', '), snapshot.paths.join('\n'));
  const copy = copyEntry(text('ui.snapshots.copy_id'), snapshot.id, status, text('ui.snapshots.copied', { id: snapshot.shortId }));
  // not while something else runs: one run of restic at a time (DA-33)
  const remove = entry(text('ui.delete'), () => deleteSnapshot(snapshot, time, item), { danger: true });
  runs.add(() => disableFor(remove, isRunning() ? text('ui.plans.run_busy') : null));
  // the size of its files, big at the right as in the list of the repositories; none of an older restic
  const sizes = [];
  if (snapshot.summary) {
    const stored = document.createElement('span');
    stored.className = 'row-size sak-mono';
    stored.textContent = size(snapshot.summary.totalBytesProcessed);
    stored.title = text('ui.snapshots.size', { size: stored.textContent });
    stored.dataset.testid = 'size';
    sizes.push(stored);
  }
  const item = row(snapshot.shortId, [rowName(time), ...badges, detail], null, [copy, remove], sizes);
  return item;
}

// the failure of a call of restic, told to `show` (UX-15)
function failed(failure, template, show) {
  const said = runFailure(failure, shell, listed?.name, template);
  if (said !== null) show(said);
}

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  listed = { id: Number(repository.value), name: repository.selectedOptions[0]?.textContent ?? '' };
  const name = listed.name;
  // the list of a visit before, e.g. of another user after a sign-in, does not show
  const visit = currentVisit();
  submit.disabled = true;
  list.replaceChildren();
  runs.clear();
  setStatus(status, text('ui.snapshots.loading'));
  try {
    const done = await withPassword({ title: text('ui.snapshots.show'), hint: name }, (password, remember) =>
      invoke('snapshots', { repositoryId: listed.id, password, remember }),
    );
    if (!isCurrent(visit)) return;
    if (done === null) {
      setStatus(status, '');
    } else if (!done.value.initialized) {
      setStatus(status, text('ui.snapshots.not_initialized', { repository: name }));
    } else if (done.value.snapshots.length === 0) {
      setStatus(status, text('ui.snapshots.empty', { repository: name }));
    } else {
      // the list says it all, newest first
      setStatus(status, '');
      list.replaceChildren(...done.value.snapshots.map(snapshotRow));
    }
  } catch (failure) {
    if (!isCurrent(visit)) return;
    setStatus(status, '');
    failed(failure, 'ui.load_failed', (said) => setFailure(status, said));
  } finally {
    // the page shown since decides about its button
    if (isCurrent(visit)) submit.disabled = false;
  }
});

// a snapshot can not be restored once it is deleted: asked first
async function deleteSnapshot(snapshot, time, item) {
  const confirmed = await confirmAction({
    title: text('ui.snapshots.delete_title', { id: snapshot.shortId }),
    message: text('ui.snapshots.delete_confirm', { time, repository: listed.name }),
    action: text('ui.delete'),
    danger: true,
  });
  if (!confirmed) return;
  rowError(item, '');
  setStatus(status, text('ui.snapshots.deleting', { id: snapshot.shortId }));
  try {
    const done = await withPassword({ title: text('ui.delete'), hint: listed.name }, (password, remember) =>
      whileChanging(() => invoke('delete_snapshot', { repositoryId: listed.id, snapshotId: snapshot.id, password, remember })),
    );
    if (done === null) {
      setStatus(status, '');
      return;
    }
    item.remove();
    setStatus(status, text('ui.snapshots.deleted', { id: snapshot.shortId }));
  } catch (failure) {
    setStatus(status, '');
    failed(failure, 'ui.snapshots.delete_failed', (said) => rowError(item, said));
  }
}
