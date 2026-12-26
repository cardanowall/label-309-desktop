// Compile-time message-key checking for use-intl.
//
// use-intl reads the app's message shape off the `AppConfig` interface it exports
// (empty by default). Augmenting `AppConfig.Messages` with the English catalog's
// type makes `useTranslations('inbox')` and `t('title')` reject an unknown
// namespace or key at `tsc` time instead of failing silently at runtime — the
// same compile-time guarantee a typed constants object would give. English is
// the canonical key inventory; the parity suites hold every other locale to it.

import type en from './messages/en.json';

declare module 'use-intl' {
  interface AppConfig {
    Messages: typeof en;
  }
}
