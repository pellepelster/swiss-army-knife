// the session kept from the start before or the sign-in (shared/login.js), then the pages behind the navigation on the left and the menu of
// the user at the top right; rust keeps the session (sak-desktop-shared)
import { displayName, showLogin, signOut, startSession } from './shared/login.js';
import { closeMenu, menu } from './shared/menu.js';
import { runChecks } from './shared/checks.js';
import { showVersion } from './shared/update.js';
import { invoke, loadTexts, show, text } from './shared/views.js';
import { initPlans, showPlans } from './plans.js';
import { initRepositories, showRepositories } from './repositories.js';
import { forgetRun, initRun } from './run.js';
import { initSnapshots, showSnapshots } from './snapshots.js';

const menuToggle = document.getElementById('user-menu-toggle');

const LOGIN = { title: 'ui.title', intro: 'ui.intro', onSignedIn: showShell };

function login() {
  showLogin(LOGIN);
}

// who is signed in where, admin is a user of every instance; null when that is not known
let signedIn = null;
// what shows after the sign-in, once and for the same user only: { user, then }
let after = null;

async function showShell(user) {
  const address = await invoke('session_address').catch(() => null);
  const before = after;
  after = null;
  signedIn = address ? JSON.stringify([address, user.username]) : null;
  const name = displayName(user, text('ui.menu.admin'));
  document.getElementById('user-name').textContent = name;
  menuToggle.setAttribute('aria-label', text('ui.menu.label', { user: name }));
  closeMenu();
  if (before && before.user === signedIn) {
    openPage('plans');
    before.then();
  } else {
    forgetRun();
    openPage('repositories');
  }
  show('view-shell');
}

// what a page of the shell uses: the title and the actions of the header (UX-10), the section it
// shows, and the sign-in when the session is gone
const shell = {
  title(title) {
    document.getElementById('page-title').textContent = title;
  },
  toolbar(...buttons) {
    document.getElementById('page-toolbar').replaceChildren(...buttons);
  },
  page(id) {
    for (const section of document.querySelectorAll('.shell-main .page')) {
      section.hidden = section.id !== id;
    }
  },
  // `then` shows a page again after the sign-in
  signedOut({ then = null } = {}) {
    after = then && signedIn ? { user: signedIn, then } : after;
    showLogin(LOGIN, text('ui.login.restore.expired'));
  },
  open(page) {
    openPage(page);
  },
};
initRepositories(shell);
initPlans(shell);
initSnapshots(shell);
initRun(shell);

// the pages behind the navigation; one without a page shows that there is nothing yet
const PAGES = { repositories: showRepositories, plans: showPlans, snapshots: showSnapshots };

function openPage(page) {
  for (const link of document.querySelectorAll('#nav [data-page]')) {
    const active = link.dataset.page === page;
    link.classList.toggle('active', active);
    if (active) {
      link.setAttribute('aria-current', 'page');
      shell.title(link.textContent);
    } else {
      link.removeAttribute('aria-current');
    }
  }
  // every entry of the navigation has its page
  (PAGES[page] ?? showRepositories)();
}

document.getElementById('nav').addEventListener('click', (event) => {
  const link = event.target.closest('[data-page]');
  if (link) openPage(link.dataset.page);
});

// the menu of the user (shared/menu.js), which closes itself after a click on an entry
menu(menuToggle, document.getElementById('user-menu'));

document.getElementById('sign-out').addEventListener('click', async () => {
  await signOut();
  login();
});

await loadTexts();
for (const element of document.querySelectorAll('[data-text-label]')) {
  element.setAttribute('aria-label', text(element.dataset.textLabel));
}
await showVersion();
// restic first (shared/checks.js): without it nothing can be backed up; after a failure the splash
// screen stays
await runChecks();
await startSession(LOGIN);
