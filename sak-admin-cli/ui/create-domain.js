// the root domain in the form (create.js): the zones of the project, the dns modes each one allows
// and its note
import { invoke, text } from './shared/views.js';

const form = document.getElementById('create-form');
const nameInput = document.getElementById('create-name');
const rootDomainInput = document.getElementById('create-root-domain');
const rootDomainNote = document.getElementById('create-root-domain-note');
const dnsModeGroup = document.getElementById('create-dns-mode');
const domainModeInput = document.getElementById('create-dns-mode-domain');
const dnsModeHint = document.getElementById('create-dns-mode-hint');

export function dnsMode() {
  return form.elements['dns-mode'].value || 'subdomain';
}

export function setDnsMode(mode) {
  form.elements['dns-mode'].value = mode;
  showDnsModeHint();
}

function showDnsModeHint() {
  const name = nameInput.value.trim() || '<name>';
  const hint = text(`ui.create.dns_mode_hint_${dnsMode()}`, { name });
  dnsModeHint.textContent = rootDomainInput.value ? hint.replaceAll('<root domain>', rootDomainInput.value) : hint;
}

nameInput.addEventListener('input', showDnsModeHint);
dnsModeGroup.addEventListener('change', showDnsModeHint);

// the zones of the project, each with its possible dns modes
let rootDomains = [];

// the root domains for the deployment `name`, `chosen` when it is one of them, else the first one
export async function listRootDomains(name, chosen) {
  rootDomains = await invoke('root_domains', { name });
  rootDomainInput.replaceChildren(
    ...rootDomains.map(({ name }) => {
      const option = document.createElement('option');
      option.value = name;
      option.textContent = name;
      return option;
    }),
  );
  if (chosen && rootDomains.some(({ name }) => name === chosen)) {
    rootDomainInput.value = chosen;
  }
}

// the note and the dns modes of the chosen root domain, a destroy ignores them; whether it has a
// possible dns mode
export function showRootDomain(destroying) {
  const domain = rootDomains.find(({ name }) => name === rootDomainInput.value);
  const note = rootDomains.length === 0 ? text('ui.create.no_zones') : domain?.note;
  rootDomainNote.textContent = note ?? '';
  rootDomainNote.hidden = destroying || !note;
  const modes = domain?.dnsModes ?? [];
  domainModeInput.disabled = !destroying && !modes.includes('domain');
  if (domainModeInput.disabled && dnsMode() === 'domain') {
    setDnsMode('subdomain');
  }
  showDnsModeHint();
  return modes.length > 0;
}
