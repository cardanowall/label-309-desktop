// @vitest-environment jsdom

import { beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { deferred, playCore } from '../test-support/core';
import { useLocaleStore } from './locale-store';

const chosen = (locale: string) => ({ preference: locale, resolved: locale });

beforeEach(() => useLocaleStore.setState(useLocaleStore.getInitialState()));

it('speaks the language that is kept when the last choice could not be', async () => {
  let kept = 'en';
  const first = deferred<void>();
  playCore({
    get_locale: () => chosen(kept),
    set_locale: async ({ preference }: { preference: string }) => {
      if (preference === 'fr') throw { code: 'internal', message: '' };
      await first.promise;
      kept = preference;
      return chosen(kept);
    },
  });
  const { setLocale } = useLocaleStore.getState();
  const german = setLocale('de');
  const french = setLocale('fr');
  first.resolve();
  expect(await Promise.all([german, french])).toEqual([true, false]);
  expect(useLocaleStore.getState()).toMatchObject(chosen('de'));
});

it('speaks the language that was chosen last, whichever texts are there first', async () => {
  const slow = deferred<unknown>();
  playCore({
    get_locale: () => slow.promise,
    set_locale: ({ preference }: { preference: string }) => chosen(preference),
  });
  const { initialize, setLocale } = useLocaleStore.getState();
  const reading = initialize();
  await Promise.all([setLocale('de'), setLocale('it')]);
  slow.resolve(chosen('fr'));
  await reading;
  expect(useLocaleStore.getState()).toMatchObject(chosen('it'));
});
