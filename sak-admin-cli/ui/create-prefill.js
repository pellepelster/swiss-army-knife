// what fills the form (create.js) when it opens: the environment, or the deployment it is for
import { setDnsMode } from './create-domain.js';
import { fillMailServer, prefillMailServer } from './create-mail.js';
import { openedDeployment } from './password.js';
import { invoke, setFailure, text } from './shared/views.js';

const form = document.getElementById('create-form');
const nameInput = document.getElementById('create-name');
const passwordInput = document.getElementById('create-password');
const repeatInput = document.getElementById('create-password-repeat');
const locationInput = document.getElementById('create-location');
const rootDomainInput = document.getElementById('create-root-domain');
const adminEmailInput = document.getElementById('create-admin-email');
const smtpHostInput = document.getElementById('create-smtp-host');
const sourceHint = document.getElementById('create-source');
const status = document.getElementById('create-status');

// the empty fields of the users take the values of the environment (SAK_USER_MODE, SAK_ADMIN_EMAIL,
// SAK_SMTP_*)
function prefillUsers(defaults) {
  if (defaults.userMode && !adminEmailInput.value && !smtpHostInput.value) {
    form.elements['user-mode'].value = defaults.userMode;
  }
  if (!adminEmailInput.value) {
    adminEmailInput.value = defaults.adminEmail ?? '';
  }
  prefillMailServer(defaults);
}

// a deploy: the configuration the page of the deployment read fills the form, and a line says where
// it comes from and why the deployment did not answer
async function prefillNewConfig(settings, loadRootDomains) {
  if (settings.dnsMode) {
    setDnsMode(settings.dnsMode);
  }
  if (settings.rootDomain) {
    await loadRootDomains(settings.rootDomain);
  }
  if (settings.userMode) {
    form.elements['user-mode'].value = settings.userMode;
  }
  adminEmailInput.value = settings.adminEmail ?? '';
  if (settings.smtp) {
    fillMailServer(settings.smtp);
  }
  const values = { when: settings.deployedAt ?? '', error: settings.unread ?? '' };
  sourceHint.textContent = text(`ui.create.source_${settings.source ?? 'none'}`, values);
  sourceHint.hidden = false;
}

export function resetSource() {
  sourceHint.hidden = true;
  sourceHint.textContent = '';
}

// `chosen` when it is one of them, else the first one
async function loadLocations(chosen) {
  if (locationInput.options.length === 0) {
    const locations = await invoke('locations');
    locationInput.replaceChildren(
      ...locations.map(({ id, name }) => {
        const option = document.createElement('option');
        option.value = id;
        option.textContent = `${name} (${id})`;
        return option;
      }),
    );
  }
  if (chosen && [...locationInput.options].some((option) => option.value === chosen)) {
    locationInput.value = chosen;
  }
}

// the empty fields take the values of the environment (SAK_NAME, SAK_PASSWORD, SAK_LOCATION and
// those of the users). An opened deployment gives its name, location, dns mode, root domain and the
// password it was opened with; a deploy the other settings from the configuration its page read.
// `loadRootDomains` also shows what the chosen one changes
export async function prefill({ existing, intent, settings, loadRootDomains }) {
  const defaults = await invoke('deployment_defaults');
  if (existing) {
    nameInput.value = existing.name;
    passwordInput.value = openedDeployment()?.password ?? '';
    await loadLocations(existing.location);
    // a deployment without dns records is in dns mode `subdomain`
    setDnsMode(existing.dnsMode ?? 'subdomain');
    await loadRootDomains(existing.rootDomain);
    if (intent === 'deploy') {
      await prefillNewConfig(settings ?? {}, loadRootDomains);
    } else {
      prefillUsers(defaults);
    }
  } else {
    prefillUsers(defaults);
    await loadLocations(defaults.location);
    await loadRootDomains(rootDomainInput.value);
    if (!nameInput.value && defaults.name) {
      nameInput.value = defaults.name;
    }
  }
  if (!existing && !passwordInput.value && !repeatInput.value && defaults.password) {
    passwordInput.value = defaults.password;
    repeatInput.value = defaults.password;
  }
  // the form has the first location then, which is not the one asked for
  if (!existing && defaults.locationError) {
    setFailure(status, defaults.locationError);
  }
}
