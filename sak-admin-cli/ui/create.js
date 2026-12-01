// the form of a create, a deploy of a new config and a destroy. Rust derives every key from the
// name and the password and plans; the plan shows in run.js. A destroy asks only whether to delete
// the data volume. A root domain that another deployment has in dns mode `domain` stops the plan;
// one with deployments in dns mode `subdomain` allows only that mode
import { dnsMode, listRootDomains, showRootDomain } from './create-domain.js';
import { hasMailServer, mailServer, requireMailServer, resetMailServer, showDefaultSender, showSmtpTest } from './create-mail.js';
import { prefill, resetSource } from './create-prefill.js';
import { openedDeployment } from './password.js';
import { intentText, runDestroy, showPlan } from './run.js';
import { errorText } from './shared/errors.js';
import { invoke, navigate, setBusy, setFailure, setStatus, show, text } from './shared/views.js';

const form = document.getElementById('create-form');
const nameInput = document.getElementById('create-name');
const nameInvalid = document.getElementById('create-name-invalid');
// why rust refused the name when its field was left, null for a valid name
let nameRefusal = null;
const passwordInput = document.getElementById('create-password');
const repeatInput = document.getElementById('create-password-repeat');
const locationInput = document.getElementById('create-location');
const rootDomainInput = document.getElementById('create-root-domain');
const dnsModeGroup = document.getElementById('create-dns-mode');
const deleteDataGroup = document.getElementById('create-delete-data-group');
const deleteDataInput = document.getElementById('create-delete-data');
const createView = document.getElementById('view-create');
const adminEmailInput = document.getElementById('create-admin-email');
// a destroy uses the password the deployment was opened with
const destroyHidden = ['create-password-group', 'create-location-group', 'create-root-domain-group', 'create-dns-mode', 'create-user-mode'].map((id) => document.getElementById(id));
const multiUserGroups = ['create-admin-email-group', 'create-smtp'].map((id) => document.getElementById(id));
const userModeHint = document.getElementById('create-user-mode-hint');

// the data volume cannot be restored after a delete, so the form shows red
function showDeleteData() {
  createView.classList.toggle('danger-zone', intent === 'destroy' && deleteDataInput.checked);
}

deleteDataInput.addEventListener('change', showDeleteData);

const repeatGroup = document.getElementById('create-repeat-group');
// the opened deployment, null for a new one; the intent is create, deploy (a new config) or destroy
let existing = null;
let intent = 'create';
// a deploy: the configuration the page of the deployment read, null when it read none
let loadedSettings = null;

// `<key>` for a create, `<key>_<intent>` else

function newDeployment() {
  return {
    name: nameInput.value,
    password: passwordInput.value,
    passwordRepeat: existing ? passwordInput.value : repeatInput.value,
    location: locationInput.value,
    dnsMode: dnsMode(),
    rootDomain: rootDomainInput.value || null,
    intent,
    deleteData: intent === 'destroy' && deleteDataInput.checked,
    userMode: intent === 'destroy' ? null : userMode(),
    smtp: multiUser() ? mailServer() : null,
    adminEmail: multiUser() ? adminEmailInput.value.trim() : null,
  };
}

function userMode() {
  return form.elements['user-mode'].value || 'single';
}

// a destroy needs no users
function multiUser() {
  return intent !== 'destroy' && userMode() === 'multi';
}

function showUserMode() {
  const multi = multiUser();
  for (const element of multiUserGroups) {
    element.hidden = !multi;
  }
  requireMailServer(multi);
  userModeHint.textContent = text(`ui.create.user_mode_hint_${userMode()}`);
  applyRootDomain();
}

for (const input of form.elements['user-mode']) {
  input.addEventListener('change', showUserMode);
}

// the admin's address is optional: the admin always signs in with the password
function multiUserIncomplete() {
  return multiUser() && !hasMailServer();
}

for (const id of ['create-admin-email', 'create-smtp-host', 'create-smtp-port']) {
  document.getElementById(id).addEventListener('input', applyRootDomain);
}

// an opened deployment keeps its name, unchecked
async function checkName() {
  nameRefusal = null;
  if (!existing) {
    try {
      await invoke('check_name', { name: nameInput.value });
    } catch (error) {
      nameRefusal = errorText(error);
    }
  }
  showName();
}

function showName() {
  nameInput.classList.toggle('is-invalid', Boolean(nameRefusal));
  nameInvalid.textContent = nameRefusal ?? '';
  applyRootDomain();
}

nameInput.addEventListener('blur', checkName);
// typing clears the refusal until the field is left again
nameInput.addEventListener('input', () => {
  if (nameRefusal) {
    nameRefusal = null;
    showName();
  }
});

async function loadRootDomains(chosen) {
  await listRootDomains(existing?.name ?? nameInput.value, chosen);
  applyRootDomain();
}

// a destroy ignores the root domain; else no possible dns mode, a refused name or a missing mail
// server disable the plan
function applyRootDomain() {
  const destroying = intent === 'destroy';
  const possible = showRootDomain(destroying);
  planButton.disabled = (!destroying && !possible) || Boolean(nameRefusal) || multiUserIncomplete();
  showDefaultSender();
  showSmtpTest();
}

rootDomainInput.addEventListener('change', applyRootDomain);
const status = document.getElementById('create-status');
const planButton = document.getElementById('create-plan');

// after the plan, the fields that the intent or the root domain disable stay disabled
function setFormBusy(busy) {
  setBusy(form, busy);
  if (!busy) {
    locationInput.disabled = Boolean(existing);
    dnsModeGroup.disabled = intent === 'destroy';
    rootDomainInput.disabled = intent === 'destroy';
    applyRootDomain();
    showSmtpTest();
  }
}

// rust checks the repeat again; an opened deployment has no repeat, its password was checked on open
// the repeated password checked as it is typed, once it has as many characters as the password (UX-6)
for (const input of [passwordInput, repeatInput]) {
  input.addEventListener('input', () => {
    if (repeatInput.value.length >= passwordInput.value.length || repeatInput.classList.contains('is-invalid')) {
      passwordsMatch();
    }
  });
}

function passwordsMatch() {
  const match = existing ? true : passwordInput.value === repeatInput.value;
  repeatInput.classList.toggle('is-invalid', !match);
  return match;
}

for (const input of [passwordInput, repeatInput]) {
  input.addEventListener('input', () => repeatInput.classList.remove('is-invalid'));
}

// the form always opens empty: nothing of an earlier create or destroy stays, not the ticked box of
// the data volume, not a password of the users
export async function showCreate(options = {}) {
  resetForm();
  existing = options.existing ?? null;
  intent = existing ? options.intent : 'create';
  loadedSettings = options.settings ?? null;
  nameRefusal = null;
  nameInput.classList.remove('is-invalid');
  document.getElementById('create-title').textContent = intentText('ui.create.title', intent);
  document.getElementById('create-password-hint').textContent = intentText('ui.create.password_hint', intent);
  repeatGroup.hidden = Boolean(existing);
  repeatInput.required = !existing;
  nameInput.readOnly = Boolean(existing);
  locationInput.disabled = Boolean(existing);
  // a deploy may change them
  dnsModeGroup.disabled = intent === 'destroy';
  rootDomainInput.disabled = intent === 'destroy';
  planButton.textContent = text(intent === 'destroy' ? 'ui.plan.destroy' : 'ui.create.plan');
  planButton.classList.toggle('btn-danger', intent === 'destroy');
  planButton.classList.toggle('btn-primary', intent !== 'destroy');
  deleteDataGroup.hidden = intent !== 'destroy';
  for (const element of destroyHidden) {
    element.hidden = intent === 'destroy';
  }
  showDeleteData();
  try {
    await prefill({ existing, intent, settings: loadedSettings, loadRootDomains });
  } catch (error) {
    setFailure(status, errorText(error));
  }
  // hidden fields of the users must not stop the form of a destroy
  showUserMode();
  showSmtpTest();
  show('view-create');
  // a filled destroy focuses cancel, so enter never leads straight to its confirmation
  const filled = intent === 'destroy' ? document.getElementById('create-cancel') : planButton;
  (nameInput.value ? passwordInput.value ? filled : passwordInput : nameInput).focus();
}

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  if (!passwordsMatch()) {
    setStatus(status, '');
    repeatInput.focus();
    return;
  }
  if (intent === 'destroy') {
    // planned first, then confirmed with what it deletes (run.js); cancel is busy too, so a cancel
    // cannot slip in between the plan and the run
    setFormBusy(true);
    setStatus(status, text('ui.create.planning'));
    let plan;
    const deployment = newDeployment();
    try {
      plan = await invoke('plan_deployment', { deployment });
    } catch (error) {
      setFailure(status, errorText(error));
      return;
    } finally {
      setFormBusy(false);
    }
    setStatus(status, '');
    runDestroy(plan, deployment);
    return;
  }
  setFormBusy(true);
  setStatus(status, text('ui.create.planning'));
  try {
    const deployment = newDeployment();
    const plan = await invoke('plan_deployment', { deployment });
    setStatus(status, '');
    showPlan(plan, deployment, back);
  } catch (error) {
    setFailure(status, errorText(error));
  } finally {
    setFormBusy(false);
  }
});

// cancel of the form or of its plan: back to where it was opened, the page of the opened deployment,
// with its password, or the list
async function back() {
  const deployment = existing;
  resetForm();
  if (deployment && openedDeployment()) await navigate('deployment', deployment);
  else await navigate('deployments');
}

function resetForm() {
  form.reset();
  repeatInput.classList.remove('is-invalid');
  nameInput.readOnly = false;
  locationInput.disabled = false;
  dnsModeGroup.disabled = false;
  rootDomainInput.disabled = false;
  for (const element of destroyHidden) {
    element.hidden = false;
  }
  createView.classList.remove('danger-zone');
  resetSource();
  repeatGroup.hidden = false;
  repeatInput.required = true;
  existing = null;
  intent = 'create';
  loadedSettings = null;
  setStatus(status, '');
  resetMailServer();
}

document.getElementById('create-cancel').addEventListener('click', back);
