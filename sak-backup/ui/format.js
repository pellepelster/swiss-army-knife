// sizes, times and the progress of a backup as the pages show them
import { text } from './shared/views.js';

// bytes in the unit that fits, in the locale of the user
export function size(bytes) {
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${new Intl.NumberFormat(undefined, { maximumFractionDigits: unit === 0 ? 0 : 1 }).format(value)} ${units[unit]}`;
}

// a time left, in its largest units
export function duration(seconds) {
  if (seconds < 60) return text('common.duration.seconds', { seconds });
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return text('common.duration.minutes', { minutes });
  return text('common.duration.hours', { hours: Math.floor(minutes / 60), minutes: minutes % 60 });
}

// how far a backup is: the files and bytes, how fast restic reads them, and the time left
export function progressText(event) {
  const parts = [text('ui.plans.run_progress', {
    files: event.files_done,
    total: event.total_files,
    done: size(event.bytes_done),
    size: size(event.total_bytes),
  })];
  if (event.bytes_per_second != null) parts.push(text('common.progress.rate', { rate: size(event.bytes_per_second) }));
  if (event.seconds_remaining != null && event.percent < 100) parts.push(text('common.progress.left', { left: duration(event.seconds_remaining) }));
  return parts.join(' · ');
}
