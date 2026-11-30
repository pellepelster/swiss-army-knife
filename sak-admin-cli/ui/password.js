// the password of a deployment before its page opens. Rust checks it against the resources of the
// deployment a moment after the last key. The password stays with the opened deployment until the
// list shows again. With SAK_PASSWORD set, rust checks it at once
import { errorText } from './shared/errors.js';
import { invoke, navigate, setFailure, setStatus, show, text } from './shared/views.js';

const form = document.getElementById('password-form');
const input = document.getElementById('password-input');
const status = document.getElementById('password-status');
const next = document.getElementById('password-next');
const toggle = document.getElementById('password-toggle');

function showTyped(typed) {
  input.type = typed ? 'text' : 'password';
  toggle.setAttribute('aria-pressed', String(typed));
  toggle.setAttribute('aria-label', text(typed ? 'ui.password.hide' : 'ui.password.show'));
}

toggle.addEventListener('click', () => {
  showTyped(input.type === 'password');
  input.focus();
});

// each check derives the master key, so it waits for the last key
const CHECK_AFTER_MS = 500;

let deployment = null;
let timer = null;
// an answer to an older password counts no more
let asked = '';
let opened = null;

export function openedDeployment() {
  return opened;
}

// after the password screen or an apply
export function openDeployment(data, password) {
  opened = { deployment: data, password };
}

export function closeDeployment() {
  opened = null;
}

export async function showPassword(data) {
  deployment = data;
  input.value = '';
  showTyped(false);
  next.disabled = true;
  setStatus(status, '');
  document.getElementById('password-name').textContent = data.name;
  show('view-password');
  input.focus();
  const { password } = await invoke('deployment_defaults');
  if (password && deployment === data && !input.value) {
    input.value = password;
    await check();
  }
}

async function check() {
  const password = input.value;
  asked = password;
  if (!password) {
    setStatus(status, '');
    return;
  }
  setStatus(status, text('ui.password.checking'));
  try {
    await invoke('check_deployment_password', { name: deployment.name, password });
    if (asked === password) {
      next.disabled = false;
      setStatus(status, text('ui.password.right'));
    }
  } catch (error) {
    if (asked === password) {
      setFailure(status, errorText(error));
    }
  }
}

input.addEventListener('input', () => {
  next.disabled = true;
  // the answer of a check that still runs is for another password
  asked = null;
  clearTimeout(timer);
  timer = setTimeout(check, CHECK_AFTER_MS);
});

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  if (next.disabled) {
    return;
  }
  openDeployment(deployment, input.value);
  input.value = '';
  navigate('deployment', deployment);
});

document.getElementById('password-cancel').addEventListener('click', async () => {
  clearTimeout(timer);
  input.value = '';
  await navigate('deployments');
});
