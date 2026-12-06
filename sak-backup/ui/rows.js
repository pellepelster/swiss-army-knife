// what the pages share: a card for each row (UX-11) with a ⋮ menu at its right end (UX-12) and its
// common entries, a button, the field of a name, the choice of a repository, the host name of this
// computer, and the errors of a call of the api
import { errorOf, errorsOf, errorText, failedText } from './shared/errors.js';
import { menu } from './shared/menu.js';
import { invoke, setFailure, setStatus, text } from './shared/views.js';

// a name of a repository or a backup plan
const NAME = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;

export function button(className, label, onClick) {
  const created = document.createElement('button');
  created.type = 'button';
  created.className = className;
  created.textContent = label;
  created.addEventListener('click', onClick);
  return created;
}

// the plus of the main create action of a page (UX-2)
export function createButton(label, onClick) {
  const created = button('btn btn-primary', label, onClick);
  const plus = document.createElement('i');
  plus.className = 'sak-icon-plus';
  plus.setAttribute('aria-hidden', 'true');
  created.prepend(plus, ' ');
  return created;
}

export function disable(element, reason) {
  element.disabled = true;
  element.title = reason;
}

export function badge(label) {
  const created = document.createElement('span');
  // outlined and muted, as the badges of the web app
  created.className = 'badge border text-body-secondary fw-normal';
  created.textContent = label;
  return created;
}

// the name of a row, and a detail below it, e.g. paths or an address
export function rowName(name) {
  const created = document.createElement('span');
  created.className = 'row-name';
  created.textContent = name;
  return created;
}

export function rowDetail(detail, title = detail) {
  const created = document.createElement('span');
  created.className = 'row-detail sak-mono';
  created.textContent = detail;
  created.title = title;
  return created;
}

// a row: its content, opened by onOpen when it has one, the buttons of its actions and its menu of
// entries
export function row(name, content, onOpen, entries, actions = []) {
  const item = document.createElement('li');
  item.className = 'card row-card';
  const body = document.createElement(onOpen ? 'button' : 'div');
  body.className = 'row-body';
  if (onOpen) {
    body.type = 'button';
    body.addEventListener('click', onOpen);
  }
  body.append(...content);
  const buttons = document.createElement('div');
  buttons.className = 'row-actions';
  buttons.append(...actions);
  // the error of an action of the row (UX-15)
  const error = document.createElement('p');
  error.className = 'row-error field-error';
  error.setAttribute('aria-live', 'polite');
  item.append(body, buttons, rowMenu(name, entries), error);
  return item;
}

// the error of an action of the row `item`; empty when the next action begins
export function rowError(item, said) {
  item.querySelector('.row-error').textContent = said;
}

// the rows of a list whose buttons follow the runs: `add` a function that sets the buttons of a row,
// `clear` when the list is built again, `update` when a run starts or ends
export function runRows() {
  let rows = [];
  return {
    add(enable) {
      enable();
      rows.push(enable);
    },
    clear() {
      rows = [];
    },
    update() {
      for (const enable of rows) enable();
    },
  };
}

// disables the element with the reason, or enables it without one
export function disableFor(element, reason) {
  element.disabled = Boolean(reason);
  element.title = reason ?? '';
}

// an entry of a row menu: its label, what it does, the reason it is disabled and whether it deletes
export function entry(label, onClick, { disabled = null, danger = false } = {}) {
  const created = button(`dropdown-item${danger ? ' text-danger' : ''}`, label, onClick);
  created.setAttribute('role', 'menuitem');
  if (disabled) disable(created, disabled);
  return created;
}

// the entry that copies a value, e.g. an address, and says so in status, a failure in its row
export function copyEntry(label, value, status, copied) {
  const created = entry(label, async () => {
    const item = created.closest('.row-card');
    rowError(item, '');
    try {
      await navigator.clipboard.writeText(value);
      setStatus(status, copied);
    } catch (error) {
      rowError(item, errorText(error));
    }
  });
  return created;
}

// the ⋮ menu of a row (shared/menu.js), below its button at the right end of the row
function rowMenu(name, entries) {
  const wrapper = document.createElement('div');
  wrapper.className = 'row-menu';
  const list = document.createElement('ul');
  list.className = 'dropdown-menu menu-end';
  list.setAttribute('role', 'menu');
  const toggle = button('btn btn-outline-secondary btn-sm', '⋮', () => {});
  toggle.setAttribute('aria-label', text('ui.actions', { name }));
  toggle.setAttribute('aria-haspopup', 'menu');
  list.append(...entries.map((each) => {
    const line = document.createElement('li');
    line.append(each);
    return line;
  }));
  wrapper.append(toggle, list);
  menu(toggle, list);
  return wrapper;
}

// the session is gone: the shell shows the sign-in
export function signedOut(error, shell) {
  if (!errorOf(error, 'app.signed_out')) return false;
  shell.signedOut();
  return true;
}

// a page could not load: the sign-in when the session is gone, else the error in status
export function loadFailed(error, status, shell) {
  if (!signedOut(error, shell)) setFailure(status, failedText('ui.load_failed', error));
}

// the errors of a save by the field they belong to (UX-15): `fieldOf` maps the code of an error of
// the api to a field, `fieldError` gives the element of its error; the others go to status
export function saveFailed(error, fieldOf, fieldError, status) {
  const errors = errorsOf(error);
  const rest = errors.filter(({ code, message }) => {
    const field = fieldOf[code];
    if (field) fieldError(field).textContent = message;
    return !field;
  });
  if (rest.length > 0) setFailure(status, failedText('ui.save_failed', { errors: rest }));
  else if (errors.length === 0) setFailure(status, failedText('ui.save_failed', error));
}

// fields with one error: checked when one is left (UX-6), typing clears the error until then.
// `invalid` is the text of the error, empty without one; `changed` is told each time. The check, for
// the submit
export function checkedFields(inputs, error, invalid, changed) {
  const check = () => {
    error.textContent = invalid();
    changed();
    return error.textContent === '';
  };
  for (const input of inputs) {
    input.addEventListener('blur', check);
    input.addEventListener('input', () => {
      error.textContent = '';
      changed();
    });
  }
  return check;
}

// why the name of a backup plan is refused, empty when it is not
export function invalidName(name) {
  return NAME.test(name.trim()) ? '' : text('ui.invalid_name');
}

// the repositories as the options of a select, the chosen one kept when it is still there
export function repositoryOptions(select, repositories, chosen = select.value) {
  select.replaceChildren(
    ...repositories.map((each) => {
      const option = document.createElement('option');
      option.value = String(each.id);
      option.textContent = each.description;
      return option;
    }),
  );
  if (chosen && repositories.some((each) => String(each.id) === String(chosen))) select.value = String(chosen);
}

// this computer, asked once (BACKUP-5): its host name, its machine ID, by which a backup plan is one
// of it, and the host restic gives its snapshots; a backup plan of another one is shown, not changed
let computer = null;
export async function thisComputer() {
  computer ??= await invoke('this_computer');
  return computer;
}

// whether a backup plan is one of this computer: by its machine ID, never by its host name (BK-12)
export function isOwnPlan(plan, computer) {
  return computer.machine !== null && plan.machine === computer.machine;
}

// the badge of a backup plan of another computer; one of the host name of this one says so (BK-12)
export function otherComputer(plan, computer) {
  return plan.host === computer.host
    ? text('common.other_computer_same_name', { host: plan.host })
    : text('ui.plans.other_computer', { host: plan.host });
}
