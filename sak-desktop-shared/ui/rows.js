// the rows of a list as the UX rules want them, shared by the desktop apps (copied into ui/shared/ of
// each, their look in rows.css): a card for each row (UX-11) with a ⋮ menu at its right end (UX-12)
// and its common entries, the buttons, the check of fields (UX-6) and the errors of a save (UX-15).
// The texts ui.actions and ui.save_failed are the app's
import { errorsOf, errorText, failedText } from './errors.js';
import { menu } from './menu.js';
import { element, setFailure, setStatus, text } from './views.js';

export function button(className, label, onClick) {
  const created = element('button', { type: 'button', class: className }, [label]);
  created.addEventListener('click', onClick);
  return created;
}

// the plus of the main create action of a page (UX-2)
export function createButton(label, onClick) {
  const created = button('btn btn-primary', label, onClick);
  created.prepend(element('i', { class: 'sak-icon-plus', 'aria-hidden': 'true' }), ' ');
  return created;
}

export function disable(target, reason) {
  target.disabled = true;
  target.title = reason;
}

// disables the element with the reason, or enables it without one
export function disableFor(target, reason) {
  target.disabled = Boolean(reason);
  target.title = reason ?? '';
}

// outlined and muted, as the badges of the web app
export function badge(label) {
  return element('span', { class: 'badge border text-body-secondary fw-normal' }, [label]);
}

// the name of a row, and a detail below it, e.g. paths or an address
export function rowName(name) {
  return element('span', { class: 'row-name' }, [name]);
}

export function rowDetail(detail, title = detail) {
  return element('span', { class: 'row-detail sak-mono', title }, [detail]);
}

// a row: its content, opened by onOpen when it has one, the buttons of its actions and its menu of
// entries
export function row(name, content, onOpen, entries, actions = []) {
  const body = element(onOpen ? 'button' : 'div', { class: 'row-body' }, content);
  if (onOpen) {
    body.type = 'button';
    body.addEventListener('click', onOpen);
  }
  // the error of an action of the row (UX-15)
  const error = element('p', { class: 'row-error field-error', 'aria-live': 'polite' });
  return element('li', { class: 'card row-card' }, [
    body,
    element('div', { class: 'row-actions' }, actions),
    rowMenu(name, entries),
    error,
  ]);
}

// the error of an action of the row `item`; empty when the next action begins
export function rowError(item, said) {
  item.querySelector('.row-error').textContent = said;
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

// the ⋮ menu of a row (menu.js), below its button at the right end of the row
function rowMenu(name, entries) {
  const list = element(
    'ul',
    { class: 'dropdown-menu menu-end', role: 'menu' },
    entries.map((each) => element('li', {}, [each])),
  );
  const toggle = button('btn btn-outline-secondary btn-sm', '⋮', () => {});
  toggle.setAttribute('aria-label', text('ui.actions', { name }));
  toggle.setAttribute('aria-haspopup', 'menu');
  const wrapper = element('div', { class: 'row-menu' }, [toggle, list]);
  menu(toggle, list);
  return wrapper;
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
