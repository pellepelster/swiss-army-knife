// the backup plans (BACKUP-5, BACKUP-6): their list, a card each with a ⋮ menu, and the form that creates
// one or changes one of this computer: a repository of the user and the paths to back up. A backup plan
// of another computer opens read only
import { createRepositoryButton } from './repositories.js';
import {
  invalidName,
  isOwnPlan,
  loadFailed,
  otherComputer,
  repositoryOptions,
  runRows,
  signedOut,
  thisComputer,
} from './rows.js';
import {
  badge,
  button,
  checkedFields,
  createButton,
  disable,
  disableFor,
  entry,
  row,
  rowDetail,
  rowError,
  rowName,
  saveFailed,
} from './shared/rows.js';
import { isRunning, onRunsChanged, runningPlan, runProgress, showRun, startRestore, startRun } from './run.js';
import { editExcludes, patternLines } from './excludes-dialog.js';
import { confirmAction } from './shared/confirm-dialog.js';
import { errorText, failedText } from './shared/errors.js';
import { closeMenu } from './shared/menu.js';
import { $, currentVisit, invoke, isCurrent, setBusy, setFailure, setStatus, text } from './shared/views.js';

const list = $('plans-list');
const status = $('plans-status');
const form = $('plan-form');
const name = $('plan-name');
const repository = $('plan-repository');
const pathList = $('plan-paths');
const formStatus = $('plan-status');
const submit = $('plan-submit');

let shell = null;
// this computer (rows.js: thisComputer), a backup plan of another one is not changed here
let computer = null;
// the backup plan the form changes, null while it creates one; its paths as the form has them
let editing = null;
let paths = [];
const runs = runRows();
onRunsChanged(runs.update);

// how many snapshots a run keeps (BACKUP-8): the fields by the name of the api, what a new plan keeps
const KEEP = {
  keepLast: $('plan-keep-last'),
  keepDaily: $('plan-keep-daily'),
  keepWeekly: $('plan-keep-weekly'),
  keepMonthly: $('plan-keep-monthly'),
  keepYearly: $('plan-keep-yearly'),
};
let newPlanKeeps = {};

export function initPlans(pageShell) {
  shell = pageShell;
}

export async function showPlans() {
  shell.title(text('ui.nav.plans'));
  const create = createButton(text('ui.plans.create'), () => showForm(null, repositories));
  shell.toolbar(create);
  // a backup plan names a repository: none to choose before they are loaded
  disable(create, text('ui.plans.loading'));
  shell.page('page-plans');
  // an answer that comes after another page was shown, or after another sign-in, changes nothing
  const visit = currentVisit();
  list.replaceChildren();
  setStatus(status, text('ui.plans.loading'));
  let repositories = [];
  try {
    computer = await thisComputer();
    const [plans, loaded, keeps] = await Promise.all([invoke('plans'), invoke('repositories'), invoke('new_plan_keeps')]);
    if (!isCurrent(visit)) return;
    newPlanKeeps = keeps;
    repositories = loaded;
    create.disabled = false;
    create.removeAttribute('title');
    // without a repository there is nothing to back up into: disabled, never hidden (UX-8)
    if (repositories.length === 0) disable(create, text('ui.plans.no_repository'));
    // a repository by its description (BACKUP-1)
    const names = new Map(repositories.map((each) => [each.id, each.description]));
    runs.clear();
    list.replaceChildren(...plans.map((plan) => planRow(plan, names, repositories)));
    if (plans.length > 0) {
      setStatus(status, '');
    } else if (repositories.length === 0) {
      setStatus(status, `${text('ui.plans.empty')} ${text('ui.plans.no_repository')}`);
      status.append(' ', createRepositoryButton(shell));
    } else {
      setStatus(status, text('ui.plans.empty'));
    }
  } catch (error) {
    if (isCurrent(visit)) loadFailed(error, status, shell);
  }
}

function planRow(plan, names, repositories) {
  const repositoryName = names.get(plan.repositoryId) ?? String(plan.repositoryId);
  const badges = [badge(repositoryName)];
  if (!isOwnPlan(plan, computer)) badges.push(badge(otherComputer(plan, computer)));
  const detail = rowDetail(
    plan.paths.length === 1 ? plan.paths[0] : `${plan.paths[0]} … ${text('ui.plans.paths_count', { count: plan.paths.length })}`,
    plan.paths.join('\n'),
  );
  const open = () => showForm(plan, repositories);
  const edit = entry(text('ui.plans.open'), open, {
    disabled: isOwnPlan(plan, computer) ? null : text('ui.plans.other_computer_hint', { host: plan.host }),
  });
  const restoreHere = entry(text('ui.plans.restore'), () => restore(plan, repositoryName));
  const restoreTo = entry(text('ui.plans.restore_to'), () => restoreToFolder(plan, repositoryName, item));
  const remove = entry(text('ui.delete'), () => deletePlan(plan, item), { danger: true });
  // only a backup plan of this computer runs or is restored here, one at a time, on its own page;
  // disabled, never hidden (UX-8). The row of the plan that runs opens its page again
  const start = button('btn btn-outline-secondary btn-sm', text('ui.plans.run'), (event) => {
    event.stopPropagation();
    if (runningPlan() === plan.id) showRun();
    else startRun(plan, repositoryName);
  });
  // the row of the plan that runs: striped up to its percent, the whole row when there is none
  // (style.css: .row-running), the percent by its name
  const percent = document.createElement('span');
  percent.className = 'row-percent';
  percent.hidden = true;
  const item = row(plan.name, [rowName(plan.name), percent, ...badges, detail], open, [edit, restoreHere, restoreTo, remove], [start]);
  const other = (key) => (isOwnPlan(plan, computer) ? null : text(key, { host: plan.host }));
  runs.add(() => {
    const own = runningPlan() === plan.id;
    const progress = own ? runProgress() : null;
    const busy = isRunning() ? text('ui.plans.run_busy') : null;
    item.classList.toggle('row-running', own);
    item.style.setProperty('--run-progress', `${progress ?? 100}%`);
    percent.hidden = progress === null;
    percent.textContent = progress === null ? '' : `${progress}%`;
    start.classList.toggle('btn-running', own);
    start.textContent = text(own ? 'ui.plans.run_show' : 'ui.plans.run');
    disableFor(start, other('ui.plans.run_other_computer') ?? (own ? null : busy));
    for (const each of [restoreHere, restoreTo]) disableFor(each, other('ui.plans.restore_other_computer') ?? busy);
    // the app changes only the backup plans of this computer (BACKUP-5), never the one that runs
    disableFor(remove, other('ui.plans.delete_other_computer') ?? (own ? busy : null));
  });
  return item;
}

// a backup plan goes with its paths, its repository and its snapshots stay: asked first, then the
// list again without it
async function deletePlan(plan, item) {
  const confirmed = await confirmAction({
    title: text('ui.plans.delete_title', { name: plan.name }),
    message: text('ui.plans.delete_confirm', { name: plan.name }),
    action: text('ui.delete'),
    danger: true,
  });
  if (!confirmed) return;
  rowError(item, '');
  try {
    await invoke('delete_plan', { id: plan.id });
    await showPlans();
  } catch (error) {
    if (signedOut(error, shell)) return;
    rowError(item, failedText('ui.plans.delete_failed', error));
  }
}

// a restore where the files were changes files of this computer: asked first
async function restore(plan, repository) {
  const confirmed = await confirmAction({
    title: text('ui.plans.restore'),
    message: text('ui.plans.restore_confirm', { name: plan.name }),
    action: text('ui.plans.restore'),
  });
  if (confirmed) startRestore(plan, repository, null);
}

// a restore below a folder the user picks: each file under its whole path there
async function restoreToFolder(plan, repository, item) {
  rowError(item, '');
  try {
    const target = await invoke('pick_folder');
    if (target) startRestore(plan, repository, target);
  } catch (error) {
    rowError(item, errorText(error));
  }
}

// the form: empty to create a backup plan of this computer, filled to change one; read only for one of
// another computer (BACKUP-5)
// what a run of the plan in the form leaves out, edited in its dialog
let excludes = '';
let excludeCaches = false;

function showExcludes(readOnly) {
  const lines = patternLines(excludes).length;
  const parts = [lines ? text('ui.excludes.count', { count: lines }) : text('ui.plans.excludes_none')];
  if (excludeCaches) parts.push(text('ui.plans.excludes_caches_on'));
  $('plan-excludes-summary').textContent = parts.join(' · ');
  const edit = $('plan-excludes-edit');
  edit.textContent = text(readOnly ? 'ui.plans.excludes_show' : 'ui.plans.excludes_edit');
  // a plan of another computer shows its excludes without changing them
  edit.disabled = false;
}

function showForm(plan, repositories) {
  closeMenu();
  editing = plan;
  paths = [...(plan?.paths ?? [])];
  excludes = plan?.excludes ?? '';
  excludeCaches = plan?.excludeCaches ?? false;
  const readOnly = plan !== null && !isOwnPlan(plan, computer);
  name.value = plan?.name ?? '';
  repositoryOptions(repository, repositories, plan?.repositoryId);
  for (const [name, field] of Object.entries(KEEP)) field.value = String((plan ?? newPlanKeeps)[name] ?? '');
  for (const error of form.querySelectorAll('.field-error')) error.textContent = '';
  setStatus(formStatus, '');
  $('plan-host').textContent = readOnly
    ? text('ui.plans.other_computer_hint', { host: plan.host })
    : text('ui.plans.this_computer', { host: computer.host });
  for (const element of form.querySelectorAll('input, select, fieldset button')) element.disabled = readOnly;
  submit.textContent = text(plan ? 'ui.save' : 'ui.plans.create');
  submit.disabled = readOnly;
  shell.title(text(plan ? 'ui.plans.edit' : 'ui.plans.create'));
  shell.toolbar();
  shell.page('page-plan');
  showPaths(readOnly);
  showExcludes(readOnly);
  if (!readOnly) name.focus();
}

function showPaths(readOnly = false) {
  pathList.replaceChildren(
    ...paths.map((path) => {
      const item = document.createElement('li');
      item.className = 'path';
      const label = document.createElement('span');
      label.className = 'sak-mono';
      label.textContent = path;
      const remove = document.createElement('button');
      remove.type = 'button';
      remove.className = 'btn btn-outline-secondary btn-sm';
      remove.textContent = '×';
      remove.setAttribute('aria-label', text('ui.plans.remove_path', { path }));
      remove.disabled = readOnly;
      remove.addEventListener('click', () => {
        paths = paths.filter((each) => each !== path);
        showPaths();
      });
      item.append(label, remove);
      return item;
    }),
  );
}

// adds paths once each, in the order they come
function add(added) {
  for (const path of added) {
    if (!paths.includes(path)) paths.push(path);
  }
  $('plan-path-error').textContent = '';
  showPaths();
}

$('plan-excludes-edit').addEventListener('click', async () => {
  const readOnly = editing !== null && !isOwnPlan(editing, computer);
  const edited = await editExcludes({ name: name.value.trim(), excludes, excludeCaches, readOnly });
  if (!edited) return;
  ({ excludes, excludeCaches } = edited);
  showExcludes(readOnly);
});

async function pick(folders) {
  try {
    add(await invoke('pick_paths', { folders }));
  } catch (error) {
    setFailure(formStatus, errorText(error));
  }
}

$('plan-add-folder').addEventListener('click', () => pick(true));
$('plan-add-file').addEventListener('click', () => pick(false));

// the keep setting of the form, each number from 1 to 1000 or none; null when one is not
function keepOf() {
  const keep = {};
  for (const [name, field] of Object.entries(KEEP)) {
    const value = field.value.trim();
    if (value === '') {
      keep[name] = null;
    } else if (/^\d+$/.test(value) && Number(value) >= 1 && Number(value) <= 1000) {
      keep[name] = Number(value);
    } else {
      return null;
    }
  }
  return keep;
}

// the plan is not saved while a field is invalid (UX-6)
const updateSubmit = () => {
  submit.disabled = ['plan-name-error', 'plan-keep-error'].some((id) => $(id).textContent !== '');
};
const checkName = checkedFields([name], $('plan-name-error'), () => invalidName(name.value), updateSubmit);
const checkKeep = checkedFields(
  Object.values(KEEP),
  $('plan-keep-error'),
  () => (keepOf() === null ? text('ui.plans.invalid_keep') : ''),
  updateSubmit,
);

// the errors of the api by the field they belong to (UX-15), the others above the buttons
const FIELD_OF = {
  'restic.invalid_name': 'name',
  'restic.plan_exists': 'name',
  'restic.unknown_repository': 'repository',
  'restic.no_paths': 'path',
  'restic.too_many_paths': 'path',
  'restic.double_path': 'path',
  'restic.invalid_path': 'path',
  'restic.invalid_keep': 'keep',
};

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  const named = checkName();
  if (paths.length === 0) $('plan-path-error').textContent = text('ui.plans.no_paths');
  const kept = checkKeep();
  if (!named || paths.length === 0 || !kept) return;
  const keep = keepOf();
  setBusy(form, true);
  setStatus(formStatus, text('ui.saving'));
  const plan = {
    name: name.value.trim(),
    repositoryId: Number(repository.value),
    // rust puts in the host name and the machine ID of this computer
    host: computer.host,
    paths,
    ...keep,
    excludes,
    excludeCaches,
  };
  try {
    if (editing) {
      await invoke('update_plan', { id: editing.id, plan });
    } else {
      await invoke('create_plan', { plan });
    }
    await showPlans();
  } catch (error) {
    if (signedOut(error, shell)) return;
    setStatus(formStatus, '');
    saveFailed(error, FIELD_OF, (field) => $(`plan-${field}-error`), formStatus);
  } finally {
    setBusy(form, false);
  }
});

$('plan-cancel').addEventListener('click', () => showPlans());
