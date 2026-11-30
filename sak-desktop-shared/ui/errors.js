// the errors of the commands of a window: each is { errors: [{ code, message, data? }] }
// (sak-desktop-shared/src/response.rs), its messages are ready to show. A page names a code only when
// it does something else for it. tauri itself rejects with a text, e.g. for a wrong argument, and a
// script can throw: these have a text too
import { text } from './views.js';

// the errors with a message, none for anything that is no answer of a command
export function errorsOf(failure) {
  if (!Array.isArray(failure?.errors)) return [];
  return failure.errors.filter((each) => typeof each?.message === 'string');
}

// the error with the code, undefined without one
export function errorOf(failure, code) {
  return errorsOf(failure).find((each) => each.code === code);
}

// the text of whatever a call failed with, never `[object Object]`
export function errorText(failure) {
  const said = errorsOf(failure).map((each) => each.message).join(' ');
  if (said) return said;
  if (typeof failure === 'string' && failure) return failure;
  if (typeof failure?.message === 'string' && failure.message) return failure.message;
  return text('ui.unexpected_error');
}

// the text of a failed call where the page has one of its own, `key` with the error in it. A code of
// the app says all of it by itself, e.g. what to do now; one without a code of its own (app.failed),
// an error of the instance or of a script does not
export function failedText(key, failure) {
  const errors = errorsOf(failure);
  const complete = errors.length > 0 && errors.every(({ code }) => code?.startsWith('app.') && code !== 'app.failed');
  return complete ? errorText(failure) : text(key, { error: errorText(failure) });
}
