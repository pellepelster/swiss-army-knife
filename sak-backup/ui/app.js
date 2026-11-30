// the session kept from the start before or the sign-in (shared/login.js), then the pages behind the navigation on the left and the menu of
// the user at the top right; rust keeps the session (sak-desktop-shared)
import { displayName, showLogin, signOut, startSession } from './shared/login.js';
import { closeMenu, menu } from './shared/menu.js';
import { runChecks } from './shared/checks.js';
import { showVersion } from './shared/update.js';
import { invoke, loadTexts, show, text } from './shared/views.js';
import { initPlans, showPlans } from './plans.js';
import { initRepositories, showRepositories } from './repositories.js';
import { forgetOthersRun, initRun, onRunsChanged, runningPlan } from './run.js';
import { initSnapshots, showSnapshots } from './snapshots.js';

const menuToggle = document.getElementById('user-menu-toggle');

const LOGIN = { title: 'ui.title', intro: 'ui.intro', onSignedIn: showShell };

function login() {
  showLogin(LOGIN);
}

// who is signed in where, admin is a user of every instance; null while nobody is. When the instance
// is not known it is someone else each time
let signedIn = null;
let unknown = 0;
// what shows after the sign-in, once and for the same user only: { user, then }
let after = null;

async function showShell(user) {
  const address = await invoke('session_address').catch(() => null);
  const before = after;
  after = null;
  signedIn = address ? JSON.stringify([address, user.username]) : `unknown ${(unknown += 1)}`;
  forgetOthersRun();
  const name = displayName(user, text('ui.menu.admin'));
  document.getElementById('user-name').textContent = name;
  menuToggle.setAttribute('aria-label', text('ui.menu.label', { user: name }));
  closeMenu();
  if (before && before.user === signedIn) {
    openPage('plans');
    before.then();
  } else {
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
    if (then && signedIn) this.afterSignIn(signedIn, then);
    signedIn = null;
    showLogin(LOGIN, text('ui.login.restore.expired'));
  },
  // shows a page after the next sign-in, when it is the one of `user`
  afterSignIn(user, then) {
    after = { user, then };
  },
  user() {
    return signedIn;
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

const signOutEntry = document.getElementById('sign-out');
signOutEntry.addEventListener('click', async () => {
  await signOut();
  signedIn = null;
  login();
});

// a run goes on with the access of its user: no sign-out before it is over (UX-8)
onRunsChanged(() => {
  const runs = runningPlan() !== null;
  signOutEntry.disabled = runs;
  signOutEntry.title = runs ? text('ui.menu.sign_out_running') : '';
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
