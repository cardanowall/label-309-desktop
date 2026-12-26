// Shared fixture for the ten-locale message corpus.
//
// The parity + ICU + value-divergence suites all iterate this single list
// instead of hard-coding individual locales, so a new locale is wired in one
// place. English is the canonical key inventory every other catalog is held
// against.

import de from './de.json' with { type: 'json' };
import en from './en.json' with { type: 'json' };
import es from './es.json' with { type: 'json' };
import fr from './fr.json' with { type: 'json' };
import it from './it.json' with { type: 'json' };
import ja from './ja.json' with { type: 'json' };
import ko from './ko.json' with { type: 'json' };
import pt from './pt.json' with { type: 'json' };
import ru from './ru.json' with { type: 'json' };
import zh from './zh.json' with { type: 'json' };

export type LocaleName = 'en' | 'de' | 'es' | 'fr' | 'it' | 'pt' | 'ru' | 'zh' | 'ja' | 'ko';

export const ALL_LOCALE_MESSAGES: ReadonlyArray<[LocaleName, Record<string, unknown>]> = [
  ['en', en as Record<string, unknown>],
  ['de', de as Record<string, unknown>],
  ['es', es as Record<string, unknown>],
  ['fr', fr as Record<string, unknown>],
  ['it', it as Record<string, unknown>],
  ['pt', pt as Record<string, unknown>],
  ['ru', ru as Record<string, unknown>],
  ['zh', zh as Record<string, unknown>],
  ['ja', ja as Record<string, unknown>],
  ['ko', ko as Record<string, unknown>],
];
