// Message-catalog loader for the ten shipped locales.
//
// English is imported statically so it is always available synchronously: it is
// the locale store's initial state (before the core answers at boot) and the
// fixed catalog every test renders against, so `IntlProvider` never sees
// `undefined` messages. The other nine catalogs load on demand through a single
// dynamic import keyed by the resolved locale, which the bundler splits into one
// code-split chunk per file — a locale's catalog is fetched only when that
// locale is actually selected or resolved at boot.
//
// The dynamic specifier is a template literal rather than ten literal
// `import('../messages/de.json')` calls on purpose: the translation step adds the
// nine non-English catalogs later, and a literal import of a not-yet-created file
// would fail the typecheck today. A template-literal specifier is resolved by the
// bundler at build time (still one chunk per matching `../messages/*.json`) but is
// left as `Promise<unknown>` by the type checker, so the map compiles against the
// single catalog that exists now and every catalog that lands later.

import type { AppLocale } from '../bindings';
import en from '../messages/en.json';

// The canonical catalog shape. English is the key inventory; every other locale
// is structurally identical to it (enforced by the parity suites), so the whole
// app is typed against this one shape.
export type Catalog = typeof en;

// The statically-bundled English catalog. Exported for the store's default state
// and the test IntlProvider wrapper, both of which need the messages synchronously
// with no dynamic import.
export const enCatalog: Catalog = en;

// Load a locale's catalog. `en` short-circuits to the statically-bundled copy so
// the default locale never pays for a network/chunk round-trip; the rest resolve
// their code-split chunk on first use.
export function loadCatalog(locale: AppLocale): Promise<Catalog> {
  if (locale === 'en') {
    return Promise.resolve(enCatalog);
  }
  return import(`../messages/${locale}.json`).then((module) => module.default as Catalog);
}

// The per-locale loader map. Every entry returns a promise for that locale's
// catalog; callers do not need to know which are static and which are split.
export const LOCALE_CATALOGS: Record<AppLocale, () => Promise<Catalog>> = {
  en: () => loadCatalog('en'),
  de: () => loadCatalog('de'),
  es: () => loadCatalog('es'),
  fr: () => loadCatalog('fr'),
  it: () => loadCatalog('it'),
  pt: () => loadCatalog('pt'),
  ru: () => loadCatalog('ru'),
  zh: () => loadCatalog('zh'),
  ja: () => loadCatalog('ja'),
  ko: () => loadCatalog('ko'),
};
