// the plan of a create or of a new config, and the run of an apply or a destroy, with the same
// resource rows. A destroy runs without this plan, a check of deployment.js is its own plan. Done
// only when every resource was done; cancel stops the run. Every apply names its plan, rust
// applies only what the page showed (apply_checked), and a plan that deletes or replaces something
// is confirmed first
import { openDeployment } from './password.js';
import { confirmAction } from './shared/confirm-dialog.js';
import { errorOf, errorText } from './shared/errors.js';
import { Channel, currentVisit, invoke, isCurrent, navigate, setFailure, setStatus, show, text } from './shared/views.js';

const planList = document.getElementById('plan-resources');
const planStatus = document.getElementById('plan-status');
const deployButton = document.getElementById('plan-deploy');
const forceButton = document.getElementById('plan-force');
const runList = document.getElementById('run-resources');
const runStatus = document.getElementById('run-status');
const doneButton = document.getElementById('run-done');
// enabled only when the plan is no longer what the page showed (UX-8); it never applies by itself
const againButton = document.getElementById('run-again');

const LEDS = { up_to_date: 'ok', missing: 'info', parent_missing: 'info', has_changes: 'warn', duplicate: 'danger' };

let shownPlan = null;
let planned = null;
let cancelPlan = null;
// rows by their resource
let running = null;
const rows = new Map();

// `<key>` for a create, `<key>_<intent>` else
export function intentText(key, intent) {
  return text(intent === 'create' ? key : `${key}_${intent}`);
}

// rust decides the action and the working text (`common.working.<working>`) the row shows when the
// run starts
export function row({ kind, name: resourceName, resourceStatus, action, working, status: state, changes }) {
  const item = document.createElement('li');
  item.className = 'resource';
  item.dataset.status = state;
  item.dataset.working = working;
  const mark = document.createElement('span');
  mark.className = 'resource-state sak-led';
  mark.dataset.sakState = LEDS[state] ?? 'neutral';
  mark.setAttribute('aria-hidden', 'true');
  const kindLabel = document.createElement('span');
  kindLabel.className = 'resource-kind';
  kindLabel.textContent = text(`common.deployments.resource.${kind}`);
  const name = document.createElement('span');
  name.className = 'resource-name';
  name.textContent = resourceName;
  const detail = document.createElement('span');
  detail.className = 'resource-detail';
  const status = text(`common.resource_status.${resourceStatus}`);
  detail.textContent = action ? `${status}, ${text(`common.plan.${action}`)}` : status;
  item.append(mark, kindLabel, name, detail);
  // the provisioning tells no more than that it runs
  for (const change of kind === 'provisioning' ? [] : changes) {
    const line = document.createElement('span');
    line.className = 'resource-change';
    line.textContent = change;
    item.append(line);
  }
  return item;
}

// `onCancel` opens what was before
export function showPlan(plan, deployment, onCancel) {
  shownPlan = plan;
  planned = deployment;
  cancelPlan = onCancel;
  document.getElementById('plan-name').textContent = plan.name;
  document.getElementById('plan-intro').textContent = intentText('common.plan.intro', deployment.intent);
  planList.replaceChildren(...plan.resources.map(row));
  // a create ends with the label it started with (UX-2.2)
  deployButton.textContent = text(deployment.intent === 'create' ? 'ui.deployments.create' : 'ui.plan.deploy_changes');
  deployButton.disabled = plan.changes === 0;
  setStatus(planStatus, '');
  show('view-plan');
}

// the start of the provisioning and the wait for the deployment show in the status line, the tasks of
// the playbook on the row of the provisioning
function onEvent(message) {
  if (message.event === 'provisioning') {
    setStatus(runStatus, message.message);
    return;
  }
  const item = rows.get(message.resource);
  if (!item) {
    return;
  }
  const led = item.querySelector('.resource-state');
  const detail = item.querySelector('.resource-detail');
  // from now on the state of the run, no more the one of the plan
  item.dataset.status = { started: 'working', taskStarted: 'working', provisionFailed: 'failed' }[message.event] ?? 'done';
  switch (message.event) {
    case 'started':
      led.dataset.sakState = 'busy';
      detail.textContent = text(`common.working.${item.dataset.working}`);
      break;
    // the same text as the command line
    case 'applied':
      led.dataset.sakState = 'ok';
      detail.textContent = text(message.text);
      break;
    case 'destroyed':
      led.dataset.sakState = 'neutral';
      detail.textContent = text(message.text);
      break;
    case 'taskStarted':
      led.dataset.sakState = 'busy';
      detail.textContent = message.task;
      break;
    case 'provisionFailed':
      led.dataset.sakState = 'danger';
      detail.textContent = message.task
        ? text('ui.plan.provisioning.failed', { task: message.task, message: message.message })
        : message.message;
      break;
  }
}

// what a plan deletes or replaces, named as its rows name it
function goes(plan) {
  return plan.resources
    .filter((resource) => resource.action === 'will_destroy' || resource.working === 'working_recreate')
    .map((resource) => `${text(`common.deployments.resource.${resource.kind}`)} ${resource.name}`)
    .join(', ');
}

// true to apply: asked when the plan deletes or replaces something (rust's `destroys`), after the
// plan, as the command line asks (SAKADMIN-10, SAKADMIN-15). A destroy says what it deletes, red with its data.
// `ask` asks for every plan
function confirmPlan(plan, deployment, ask) {
  if (!plan.destroys && !ask) return Promise.resolve(true);
  if (deployment.intent === 'destroy') {
    const withData = Boolean(deployment.deleteData);
    return confirmAction({
      title: text('ui.confirm.title', { name: plan.name }),
      message: text(withData ? 'ui.confirm.text_with_data' : 'ui.confirm.text'),
      action: text('ui.plan.destroy'),
      danger: true,
      className: withData ? 'danger-zone' : '',
    });
  }
  return confirmAction({
    title: text('ui.confirm.deploy_title', { name: plan.name }),
    message: text('ui.confirm.deploy_text', { resources: goes(plan) }),
    action: text('ui.plan.deploy_changes'),
    danger: true,
  });
}

// `afterDone` is what done opens, `again` what makes a new plan when this one is no longer what the
// page showed; the apply in rust is the one of `plan.check`, forced or not. False when the user did
// not confirm the plan, true when the run is over
async function run(plan, deployment, afterDone, again, ask = false) {
  if (!(await confirmPlan(plan, deployment, ask))) return false;
  running = { deployment, afterDone, again };
  againButton.disabled = true;
  const { intent } = deployment;
  document.getElementById('run-title').textContent = text(`ui.plan.title_${intent}`, { name: plan.name });
  rows.clear();
  runList.replaceChildren(
    ...plan.resources.map((resource) => {
      const item = row(resource);
      rows.set(resource.resource, item);
      return item;
    }),
  );
  doneButton.disabled = true;
  const withData = intent === 'destroy' && deployment.deleteData ? '_with_data' : '';
  setStatus(runStatus, text({ create: 'ui.plan.creating', deploy: 'ui.plan.deploying', destroy: `ui.plan.destroying${withData}` }[intent]));
  show('view-run');
  const visit = currentVisit();
  const channel = new Channel();
  channel.onmessage = onEvent;
  try {
    await invoke('apply_checked', { deploy: { check: plan.check, force: Boolean(deployment.force) }, onEvent: channel });
    if (isCurrent(visit)) {
      setStatus(runStatus, text(intent === 'destroy' ? `ui.plan.destroyed${withData}` : 'ui.plan.provisioned'));
      doneButton.disabled = false;
      doneButton.focus();
    }
  } catch (error) {
    // only cancel leads on after a failure; a failure a row shows already is not said again
    if (isCurrent(visit)) {
      const shown = [...rows.values()].some((item) => item.dataset.status === 'failed');
      if (shown) {
        setStatus(runStatus, '');
      } else {
        setFailure(runStatus, errorText(error));
      }
      if (errorOf(error, 'app.changed_since_check')) {
        againButton.disabled = false;
        againButton.focus();
      }
    }
  }
  return true;
}

againButton.addEventListener('click', async () => {
  const { again } = running;
  const visit = currentVisit();
  const said = runStatus.textContent;
  againButton.disabled = true;
  setStatus(runStatus, text('ui.create.planning'));
  const failed = (message) => {
    if (!isCurrent(visit)) return;
    setFailure(runStatus, message);
    againButton.disabled = false;
  };
  try {
    if ((await again(visit)) === false) failed(said);
  } catch (error) {
    failed(errorText(error));
  }
});

// the plan of the same values again, on its page: the user looks at it and deploys, or not
function apply(force) {
  const values = planned;
  const onCancel = cancelPlan;
  const deployment = { ...values, force };
  run(shownPlan, deployment, () => showApplied(deployment), async (visit) => {
    const plan = await invoke('plan_deployment', { deployment: values });
    if (isCurrent(visit)) showPlan(plan, values, onCancel);
  });
}

deployButton.addEventListener('click', () => apply(false));
forceButton.addEventListener('click', () => apply(true));
document.getElementById('plan-cancel').addEventListener('click', () => cancelPlan?.());

// rust keeps what it checked, `plan.check` names it; `again` opens the page that checks
export function runChecked(plan, name, password, force, again) {
  const deployment = { name, password, intent: 'deploy', deleteData: false, force };
  run(plan, deployment, () => showApplied(deployment), again);
}

// false when the user did not confirm it. The plan made again is always confirmed, also one that
// deletes nothing any more: the click asked for a plan, not for a destroy
export function runDestroy(plan, deployment, ask = false) {
  const again = async (visit) => {
    const next = await invoke('plan_deployment', { deployment });
    if (!isCurrent(visit)) return true;
    setStatus(runStatus, '');
    return runDestroy(next, deployment, true);
  };
  return run(plan, deployment, showList, again, ask);
}

async function showList() {
  await navigate('deployments');
}

// the list when the deployment is not in it
async function showApplied(deployment) {
  try {
    const deployments = await invoke('list_deployments');
    const applied = deployments.find((found) => found.name === deployment.name.trim());
    if (applied) {
      openDeployment(applied, deployment.password);
      navigate('deployment', applied);
      return;
    }
  } catch {
    // the list says what failed
  }
  await showList();
}

doneButton.addEventListener('click', () => running?.afterDone());
document.getElementById('run-cancel').addEventListener('click', async () => {
  running = null;
  invoke('cancel_apply').catch(() => {});
  await showList();
});
