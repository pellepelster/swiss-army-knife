// what the pages of sakbackup share next to the rows of shared/rows.js: the buttons of rows that
// follow the runs, the field of a name, the choice of a repository, this computer and its backup
// plans, and a session that is gone
import { errorOf, failedText } from './shared/errors.js';
import { element, invoke, setFailure, text } from './shared/views.js';

// a name of a repository or a backup plan
const NAME = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;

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

// why the name of a backup plan is refused, empty when it is not
export function invalidName(name) {
  return NAME.test(name.trim()) ? '' : text('ui.invalid_name');
}

// the repositories as the options of a select, the chosen one kept when it is still there
export function repositoryOptions(select, repositories, chosen = select.value) {
  select.replaceChildren(
    ...repositories.map((each) => element('option', { value: String(each.id) }, [each.description])),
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
