import { Search, X } from 'lucide-react';
import { useEffect, useRef, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './button';
import { Input } from './input';
import { useRouteStore } from '../../stores/route-store';

// The field that searches the list of a screen. A screen has one, which is what Find in
// the menu goes to.
export function SearchField({
  value,
  onChange,
  label,
  testId,
}: {
  readonly value: string;
  readonly onChange: (value: string) => void;
  // What can be typed in it, in a few words.
  readonly label: string;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('chrome');
  const field = useRef<HTMLInputElement>(null);
  const isWanted = useRouteStore((s) => s.wantsSearch);
  const found = useRouteStore((s) => s.searchFound);
  useEffect(() => {
    if (!isWanted) return;
    field.current?.focus();
    field.current?.select();
    found();
  }, [isWanted, found]);
  const clear = (): void => {
    onChange('');
    field.current?.focus();
  };
  return (
    <div className="relative">
      <Search
        size={14}
        aria-hidden="true"
        className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted-foreground"
      />
      <Input
        ref={field}
        role="searchbox"
        autoComplete="off"
        spellCheck={false}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== 'Escape' || value === '') return;
          event.preventDefault();
          clear();
        }}
        placeholder={label}
        aria-label={label}
        data-testid={testId}
        className="px-8"
      />
      {value !== '' ? (
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={clear}
          aria-label={t('clearSearch')}
          data-testid={`${testId}-clear`}
          className="absolute right-0.5 top-0.5 text-muted-foreground"
        >
          <X aria-hidden="true" />
        </Button>
      ) : null}
    </div>
  );
}
