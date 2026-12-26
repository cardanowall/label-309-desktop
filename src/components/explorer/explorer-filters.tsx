// Which of the records are browsed: by how they are sealed, by whom, and when.

import { useState, type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import type { FileKind } from '../../bindings';
import {
  EMPTY_BROWSE_FILTER,
  useExplorerStore,
  type BrowseFilter,
} from '../../stores/explorer-store';
import { FilterLine } from '../filter-line';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '../ui/select';

// The value of the choice that leaves the sealing open.
const ANY = 'any';

// A day as its field has it, in the seconds the core counts in: the first of the day in
// the time zone of the user, or its last.
function dayToSeconds(day: string, end: boolean): string | null {
  const time = Date.parse(`${day}T${end ? '23:59:59' : '00:00:00'}`);
  return Number.isFinite(time) ? String(Math.floor(time / 1000)) : null;
}

function secondsToDay(seconds: string | null): string {
  if (seconds === null) return '';
  const time = new Date(Number(seconds) * 1000);
  const part = (value: number, length: number): string => String(value).padStart(length, '0');
  return [part(time.getFullYear(), 4), part(time.getMonth() + 1, 2), part(time.getDate(), 2)].join(
    '-',
  );
}

function digitsOf(typed: string): string | null {
  const digits = typed.replace(/\D/g, '');
  return digits === '' ? null : digits;
}

export function countOf(filter: BrowseFilter): number {
  return Object.values(filter).filter((value) => value !== null).length;
}

function Field({
  label,
  children,
}: {
  readonly label: string;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <label className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground">
      <span className="truncate">{label}</span>
      {children}
    </label>
  );
}

// The form, over the list. What is typed counts once it is applied.
export function ExplorerFilters({ onDone }: { readonly onDone: () => void }): ReactElement {
  const t = useTranslations('explorer');
  const { filter, setFilter } = useExplorerStore();
  const [draft, setDraft] = useState(filter);
  const change = (part: Partial<BrowseFilter>): void => setDraft((now) => ({ ...now, ...part }));
  const apply = (chosen: BrowseFilter): void => {
    void setFilter(chosen);
    onDone();
  };

  return (
    <form
      aria-label={t('filtersLabel')}
      data-testid="explorer-filters"
      className="mx-3 mb-2 flex max-h-[60%] shrink-0 flex-col gap-3 scroll-area rounded-lg border border-border bg-card p-3"
      onSubmit={(event) => {
        event.preventDefault();
        apply(draft);
      }}
    >
      <Field label={t('filterScheme')}>
        <Select
          value={draft.files ?? ANY}
          onValueChange={(chosen) =>
            change({ files: chosen === ANY ? null : (chosen as FileKind) })
          }
        >
          <SelectTrigger aria-label={t('filterScheme')} data-testid="explorer-filter-files">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={ANY}>{t('filterSchemeAny')}</SelectItem>
            <SelectItem value="public">{t('filterSchemeOpen')}</SelectItem>
            <SelectItem value="sealed" data-testid="explorer-filter-files-sealed">
              {t('filterSchemeSealed')}
            </SelectItem>
            <SelectItem value="passphrase">{t('filterSchemePassphrase')}</SelectItem>
          </SelectContent>
        </Select>
      </Field>
      <Field label={t('filterSigner')}>
        <Input
          autoComplete="off"
          spellCheck={false}
          value={draft.signer ?? ''}
          onChange={({ target }) => {
            const key = target.value.trim().toLowerCase();
            change({ signer: key === '' ? null : key });
          }}
          placeholder={t('filterSignerPlaceholder')}
          data-testid="explorer-filter-signer"
          className="font-mono text-xs"
        />
      </Field>
      <div className="grid grid-cols-2 gap-x-2 gap-y-3">
        <Field label={t('filterTimeMin')}>
          <Input
            type="date"
            value={secondsToDay(draft.time_min)}
            onChange={({ target }) => change({ time_min: dayToSeconds(target.value, false) })}
            data-testid="explorer-filter-time-min"
          />
        </Field>
        <Field label={t('filterTimeMax')}>
          <Input
            type="date"
            value={secondsToDay(draft.time_max)}
            onChange={({ target }) => change({ time_max: dayToSeconds(target.value, true) })}
            data-testid="explorer-filter-time-max"
          />
        </Field>
        <Field label={t('filterBlockMin')}>
          <Input
            inputMode="numeric"
            value={draft.block_min ?? ''}
            onChange={({ target }) => change({ block_min: digitsOf(target.value) })}
            data-testid="explorer-filter-block-min"
          />
        </Field>
        <Field label={t('filterBlockMax')}>
          <Input
            inputMode="numeric"
            value={draft.block_max ?? ''}
            onChange={({ target }) => change({ block_max: digitsOf(target.value) })}
            data-testid="explorer-filter-block-max"
          />
        </Field>
      </div>
      <div className="flex items-center gap-2">
        <Button type="submit" size="sm" data-testid="explorer-filter-apply">
          {t('filterApply')}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => apply(EMPTY_BROWSE_FILTER)}
          data-testid="explorer-filter-clear"
        >
          {t('filterClear')}
        </Button>
      </div>
    </form>
  );
}

// That the list is filtered, while the form is not there to say so.
export function ExplorerFilterLine(): ReactElement | null {
  const t = useTranslations('explorer');
  const { filter, setFilter } = useExplorerStore();
  const count = countOf(filter);
  if (count === 0) return null;
  return (
    <FilterLine
      text={t('filtered', { n: count })}
      resetLabel={t('filterClear')}
      onReset={() => void setFilter(EMPTY_BROWSE_FILTER)}
      testId="explorer-filtered"
    />
  );
}
