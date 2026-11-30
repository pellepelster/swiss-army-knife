// whose a run is (run.js): it goes on when the session of its user ends, also while another user is
// signed in. `run` has its `owner`, null for no run; `user` is who is signed in, null for nobody

export function isOwn(run, user) {
  return run !== null && run.owner === user;
}

// whether someone else is signed in than the one of the run, not only nobody
export function isOthers(run, user) {
  return run !== null && user !== null && !isOwn(run, user);
}

// a run whose user is not signed in any more: the password is not asked for. `started` is whether
// its call was made, `failure` what it failed with then, which can be anything
export class NotAsked extends Error {
  constructor(started, failure) {
    super();
    this.started = started;
    this.failure = failure;
  }
}

// `call` only for the user of `run`, else it throws `NotAsked`; `user` tells who is signed in. The
// id of the plan would be one of another user, and nobody else is asked for the password
export function asOwner(run, user, call) {
  return async (...given) => {
    if (!isOwn(run, user())) throw new NotAsked(false);
    try {
      return await call(...given);
    } catch (failure) {
      throw isOwn(run, user()) ? failure : new NotAsked(true, failure);
    }
  };
}
