import { defineConfig, devices } from '@playwright/test';
import { mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

// the end-to-end tests run the apps as they are deployed: served by the controller (built with
// `./gradlew :sak-backend:installDist`), the login links go to a mailpit e-mail sink, the
// access log the tests write is shipped by vector to victorialogs, all three in containers
export const APPS_URL = 'http://localhost:18080';
export const MAILPIT_URL = 'http://localhost:18025';
export const VICTORIALOGS_URL = 'http://127.0.0.1:19428';

// created once by the main process, the workers inherit it with the environment
process.env['SAK_E2E_ACCESS_LOG_DIR'] ??= mkdtempSync(join(tmpdir(), 'sak-frontend-e2e-logs-'));
export const ACCESS_LOG_DIR = process.env['SAK_E2E_ACCESS_LOG_DIR'];

// the data dir of the controller
process.env['SAK_E2E_DATA_DIR'] ??= mkdtempSync(join(tmpdir(), 'sak-frontend-e2e-'));
const DATA_DIR = process.env['SAK_E2E_DATA_DIR'];
// the object the static hosting spec puts into its bucket through the s3 api
export const FIXTURE_OBJECT = 'hello world';

// the images the backend role deploys
const roleDefaults = readFileSync(
  resolve(__dirname, '../ansible/roles/backend/defaults/main.yml'),
  'utf8',
);
const image = (name: string) => roleDefaults.match(new RegExp(`^${name}: (\\S+)$`, 'm'))![1];
// podman, else docker
const container = resolve(__dirname, '../scripts/container');
const vectorConfig = resolve(__dirname, '../ansible/roles/backend/files/vector.yaml');

// the runtime passes the signal on to the container, killing its client would leave it running
const gracefulShutdown = { signal: 'SIGTERM', timeout: 10_000 } as const;

export default defineConfig({
  testDir: './e2e',
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env['CI'],
  reporter: 'list',
  use: {
    baseURL: APPS_URL,
    trace: 'retain-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
  webServer: [
    {
      command: `${container} run --rm --name sak-frontend-e2e-mailpit -p 127.0.0.1:18025:8025 -p 127.0.0.1:11025:1025 docker.io/axllent/mailpit:v1.34.0`,
      url: `${MAILPIT_URL}/api/v1/info`,
      timeout: 120_000,
      reuseExistingServer: !process.env['CI'],
      gracefulShutdown,
    },
    {
      command: `${container} run --rm --name sak-frontend-e2e-victorialogs --hostname sak-victorialogs -p 127.0.0.1:19428:9428 ${image('backend_victorialogs_image')} -httpListenAddr=:9428 -storageDataPath=/tmp/victoria-logs-data`,
      url: `${VICTORIALOGS_URL}/health`,
      timeout: 120_000,
      reuseExistingServer: !process.env['CI'],
      gracefulShutdown,
    },
    {
      // in the network of victorialogs, it reaches it by its host name, as vector.yaml does in production
      command:
        `${container} run --rm --name sak-frontend-e2e-vector --network container:sak-frontend-e2e-victorialogs ` +
        `--volume ${ACCESS_LOG_DIR}:/var/log/caddy:ro --volume ${vectorConfig}:/etc/vector/vector.yaml:ro ` +
        `--tmpfs /var/lib/vector ${image('backend_vector_image')} --config /etc/vector/vector.yaml`,
      wait: { stderr: /Vector has started/ },
      timeout: 120_000,
      reuseExistingServer: !process.env['CI'],
      gracefulShutdown,
    },
    {
      command:
        '../sak-backend/build/install/sak-backend/bin/sak-backend -config=e2e/backend-config.yaml',
      url: `${APPS_URL}/`,
      timeout: 60_000,
      reuseExistingServer: !process.env['CI'],
      env: { SAK_E2E_DATA_DIR: DATA_DIR },
      gracefulShutdown,
    },
  ],
});
