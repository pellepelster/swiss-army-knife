// the sign-in of a desktop app, the same in each (the commands of sak-desktop-shared/src/window.rs):
// the icon, the title and the intro of the app above the SAK address and the button that signs in
// through the browser. The view builds itself into the body on its first show
import { confirmAction } from './confirm-dialog.js';
import { errorOf, errorText } from './errors.js';
import { Channel, element, invoke, setFailure, setStatus, show, text } from './views.js';

let view = null;
let options = null;
// a sign-in waits for the browser
let signingIn = false;
// a sign-out waits for the keychain, or asks whether to try again
let signingOut = false;

function build() {
  const address = element('input', {
    class: 'form-control',
    id: 'login-address',
    type: 'text',
    autocomplete: 'url',
    spellcheck: 'false',
    autocapitalize: 'off',
    'aria-describedby': 'login-address-hint',
  });
  const status = element('p', { class: 'hint', id: 'login-status', 'aria-live': 'polite' });
  const cancel = element('button', { type: 'button', class: 'btn btn-outline-secondary', id: 'login-cancel' }, [text('ui.login.cancel')]);
  const remove = element('button', { type: 'button', class: 'btn btn-outline-secondary', id: 'login-remove' }, [text('ui.login.remove')]);
  const submit = element('button', { type: 'submit', class: 'btn btn-primary', id: 'login-submit' }, [text('ui.login.sign_in')]);
  const form = element('form', { class: 'login-form', novalidate: '' }, [
    element('div', {}, [
      element('label', { class: 'form-label', for: 'login-address' }, [text('ui.login.address')]),
      address,
      element('div', { class: 'form-text', id: 'login-address-hint' }, [text('ui.login.address_hint')]),
    ]),
    status,
    // the buttons of a form, bottom right (UX-9)
    element('div', { class: 'form-buttons' }, [remove, cancel, submit]),
  ]);
  const title = element('h1', { class: 'login-title' });
  const intro = element('p', { class: 'hint' });
  const main = element('main', { class: 'view login', id: 'view-login', hidden: '' }, [
    element('div', { class: 'login-brand' }, [
      element('img', { class: 'login-icon', src: 'theme/images/icon.svg', alt: '' }),
      title,
      intro,
      form,
    ]),
  ]);
  document.body.append(main);

  let busy = false;
  // whether a sign-in is still in the keychain
  let kept = false;
  const showRemove = () => {
    remove.disabled = busy || !kept;
    remove.title = kept ? '' : text('ui.login.remove_none');
  };
  const waiting = (yes, cancellable = yes) => {
    busy = yes;
    submit.disabled = yes;
    address.disabled = yes;
    cancel.hidden = !cancellable;
    showRemove();
  };
  // asks rust again: after each start, sign-in that failed and sign-out
  const updateKept = async () => {
    kept = await invoke('sign_in_kept').catch(() => false);
    showRemove();
  };
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    signingIn = true;
    waiting(true);
    setStatus(status, text('ui.login.waiting'));
    // the code the page in the browser shows too, so the user sees it asks for this app
    const onCode = new Channel();
    onCode.onmessage = (code) => {
      setStatus(status, `${text('ui.login.waiting')} ${text('ui.login.code', { code })}`);
    };
    try {
      const user = await invoke('login', { address: address.value, onCode });
      signingIn = false;
      options.onSignedIn(user);
    } catch (error) {
      signingIn = false;
      waiting(false);
      setFailure(status, errorText(error));
      address.focus();
      if (errorOf(error, 'app.sign_out_failed')) await leave({ failure: error });
      else await updateKept();
    }
  });
  cancel.addEventListener('click', () => invoke('cancel_login'));
  remove.addEventListener('click', () => leave({ said: 'ui.login.removing', done: 'ui.login.removed' }));
  return { main, title, intro, address, status, waiting, updateKept };
}

// shows the sign-in: `title` and `intro` are the keys of texts of the app, `onSignedIn` gets the
// user (who-am-i) once the browser came back. The address is the one signed in at last, `failure`
// a text that says why the sign-in shows. One that waits for the browser stays as it is, with its
// cancel: an answer to an older call can come then (DA-44). So does a sign-out
export async function showLogin({ title, intro, onSignedIn }, failure = '') {
  options = { onSignedIn };
  if (signingIn || signingOut) return;
  view ??= build();
  view.title.textContent = text(title);
  view.intro.textContent = text(intro);
  view.waiting(false);
  if (failure) {
    setFailure(view.status, failure);
  } else {
    setStatus(view.status, '');
  }
  const [last] = await invoke('known_instances');
  if (last && !view.address.value) view.address.value = last;
  await view.updateKept();
  show('view-login');
  view.address.focus();
}

// the start of the app: the session of the instance used last when the keychain has one the
// instance still takes, else the sign-in (`showLogin`), with the reason when there is one
export async function startSession(login) {
  try {
    const user = await invoke('restore_session');
    if (user) {
      login.onSignedIn(user);
      return;
    }
    await showLogin(login);
  } catch (failure) {
    await showLogin(login, errorText(failure));
  }
}

// forgets the session and shows the sign-in at once: the keychain can take a while. When the sign-in
// may still be in the keychain, it says so and offers to try again
export async function signOut(login) {
  try {
    await showLogin(login);
  } finally {
    await leave();
  }
}

// removes what the keychain has. `failure` is the one of a cancelled sign-in before, none to begin
// with it; `said` and `done` are the keys of what it says meanwhile and, when there is one, after it
async function leave({ failure = null, said = 'ui.login.signing_out', done = null } = {}) {
  if (signingOut) return;
  signingOut = true;
  let failed = failure;
  let again = true;
  while (again) {
    if (failed) {
      setFailure(view.status, errorText(failed));
      again = await confirmAction({
        title: text('ui.login.sign_out_title'),
        message: errorText(failed),
        action: text('ui.login.try_again'),
        cancel: text('ui.login.not_now'),
      });
      if (!again) break;
    }
    view.waiting(true, false);
    setStatus(view.status, text(said));
    try {
      await invoke('logout');
      failed = null;
      again = false;
      setStatus(view.status, done ? text(done) : '');
    } catch (error) {
      failed = error;
    }
    view.waiting(false);
  }
  signingOut = false;
  await view.updateKept();
  view.address.focus();
}

// the name the apps show for the user: the name an admin gave, else the address; the admin of the
// password is `adminText`
export function displayName(user, adminText) {
  if (user.name) return user.name;
  return user.username === 'admin' ? adminText : user.username;
}
