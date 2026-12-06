import { DestroyRef, inject, Injectable, signal } from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { Subscription } from 'rxjs';
import { apiErrorMessage, I18n } from '@sak/core';
import { Redirect, RedirectsService } from './redirects.service';

// the redirect of a redirect's page and its tabs; provided by the page
@Injectable()
export class RedirectStore {
  private readonly destroyRef = inject(DestroyRef);
  private readonly service = inject(RedirectsService);
  private readonly i18n = inject(I18n);

  readonly redirect = signal<Redirect | null>(null);
  readonly error = signal<string | null>(null);

  // the redirect loaded last and its load going on; a new load ends it
  private sourceDomain = '';
  private loading?: Subscription;

  // clears another redirect
  load(sourceDomain: string): void {
    if (sourceDomain !== this.sourceDomain) {
      this.redirect.set(null);
      this.error.set(null);
    }
    this.sourceDomain = sourceDomain;
    this.loading?.unsubscribe();
    this.loading = this.service
      .redirect(sourceDomain)
      .pipe(takeUntilDestroyed(this.destroyRef))
      .subscribe({
        next: (redirect) => this.redirect.set(redirect),
        error: (error: unknown) =>
          this.error.set(
            redirectErrorMessage(this.i18n, error, this.i18n.t('redirects.load_failed')),
          ),
      });
  }
}

export function redirectDeleteErrorMessage(i18n: I18n, error: unknown, domain: string): string {
  return apiErrorMessage(error, i18n.t('redirects.view.delete_failed', { domain }), {
    403: i18n.t('redirects.view.delete_forbidden'),
  });
}

export function redirectErrorMessage(i18n: I18n, error: unknown, fallback: string): string {
  return apiErrorMessage(error, fallback, {
    403: i18n.t('redirects.forbidden'),
    404: i18n.t('redirects.not_found'),
  });
}
