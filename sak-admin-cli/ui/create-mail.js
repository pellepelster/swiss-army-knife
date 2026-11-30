// the mail server in the form (create.js): its sender, which follows the root domain until one is
// given, and its test e-mail
import { errorText } from './shared/errors.js';
import { invoke, setFailure, setStatus, text } from './shared/views.js';

const nameInput = document.getElementById('create-name');
const rootDomainInput = document.getElementById('create-root-domain');
const adminEmailInput = document.getElementById('create-admin-email');
const smtpInputs = Object.fromEntries(
  ['host', 'port', 'username', 'password', 'starttls', 'from'].map((field) => [field, document.getElementById(`create-smtp-${field}`)]),
);
// until the user gives a sender, it is noreply@<root domain> and follows the root domain
let senderGiven = false;

// the sender without a given one, as rust has it (default_sender); none without a root domain
export function defaultSender(rootDomain = rootDomainInput.value) {
  return rootDomain ? `noreply@${rootDomain}` : '';
}

function sender() {
  return smtpInputs.from.value.trim() || defaultSender();
}

export function showDefaultSender() {
  if (!senderGiven) {
    smtpInputs.from.value = defaultSender();
  }
}

smtpInputs.from.addEventListener('input', () => {
  senderGiven = smtpInputs.from.value.trim() !== '';
});

// the mail server of the form, as rust takes it
export function mailServer() {
  return {
    host: smtpInputs.host.value.trim(),
    port: Number(smtpInputs.port.value) || 0,
    username: smtpInputs.username.value,
    password: smtpInputs.password.value,
    starttls: smtpInputs.starttls.checked,
    from: smtpInputs.from.value.trim(),
  };
}

export function hasMailServer() {
  return Boolean(smtpInputs.host.value.trim() && smtpInputs.port.value);
}

export function requireMailServer(required) {
  smtpInputs.host.required = required;
  smtpInputs.port.required = required;
}

// the mail server of a deployment
export function fillMailServer(smtp) {
  smtpInputs.host.value = smtp.host;
  smtpInputs.port.value = String(smtp.port);
  smtpInputs.username.value = smtp.username;
  smtpInputs.password.value = smtp.password ?? '';
  smtpInputs.starttls.checked = smtp.starttls;
  // a default sender follows the root domain as for a new deployment
  senderGiven = Boolean(smtp.from) && smtp.from !== defaultSender();
  smtpInputs.from.value = smtp.from || defaultSender();
}

// the mail server of the environment (SAK_SMTP_*), unless the form has one
export function prefillMailServer(defaults) {
  if (smtpInputs.host.value) {
    return;
  }
  smtpInputs.host.value = defaults.smtpHost ?? '';
  smtpInputs.port.value = defaults.smtpPort ?? '587';
  smtpInputs.username.value = defaults.smtpUsername ?? '';
  smtpInputs.password.value = defaults.smtpPassword ?? '';
  smtpInputs.starttls.checked = defaults.smtpStarttls ?? true;
  if (defaults.smtpFrom) {
    smtpInputs.from.value = defaults.smtpFrom;
    senderGiven = true;
  }
}

// what a reset of the form leaves of the mail server
export function resetMailServer() {
  setStatus(smtpStatus, '');
  smtpTestTo.value = '';
  senderGiven = false;
}

// rust sends the test e-mail from this machine, as the deployment will. Its answer stays until a
// field of the mail server changes
const smtpTest = document.getElementById('create-smtp-test');
const smtpStatus = document.getElementById('create-smtp-status');
const smtpTestDialog = document.getElementById('smtp-test');
const smtpTestTo = document.getElementById('smtp-test-to');

export function showSmtpTest() {
  smtpTest.disabled = !hasMailServer() || !sender();
}

for (const input of Object.values(smtpInputs)) {
  input.addEventListener('input', () => {
    setStatus(smtpStatus, '');
    showSmtpTest();
  });
  input.addEventListener('change', () => setStatus(smtpStatus, ''));
}

// null on cancel or escape
function askRecipient() {
  document.getElementById('smtp-test-text').textContent = text('ui.create.smtp_test_text', { from: sender() });
  smtpTestTo.value = smtpTestTo.value || adminEmailInput.value.trim();
  smtpTestDialog.returnValue = '';
  smtpTestDialog.showModal();
  smtpTestTo.focus();
  return new Promise((resolve) => {
    smtpTestDialog.addEventListener(
      'close',
      () => resolve(smtpTestDialog.returnValue === 'send' ? smtpTestTo.value.trim() : null),
      { once: true },
    );
  });
}

smtpTest.addEventListener('click', async () => {
  const to = await askRecipient();
  if (!to) {
    smtpTest.focus();
    return;
  }
  smtpTest.disabled = true;
  setStatus(smtpStatus, text('ui.create.smtp_sending'));
  try {
    const answer = await invoke('send_test_mail', {
      smtp: mailServer(),
      name: nameInput.value.trim(),
      rootDomain: rootDomainInput.value,
      to,
    });
    setStatus(smtpStatus, answer);
  } catch (error) {
    setFailure(smtpStatus, errorText(error));
  } finally {
    showSmtpTest();
  }
});
