// Something that is so or not, as the user says, with what it means.

import { useId, type ReactElement } from 'react';

import { Checkbox } from './ui/checkbox';

export function CheckRow({
  label,
  hint,
  checked,
  isDisabled = false,
  onChange,
  testId,
}: {
  readonly label: string;
  readonly hint?: string;
  readonly checked: boolean;
  readonly isDisabled?: boolean;
  readonly onChange: (on: boolean) => void;
  readonly testId: string;
}): ReactElement {
  const id = useId();
  return (
    <div className="flex items-start gap-2.5">
      <Checkbox
        id={id}
        checked={checked}
        disabled={isDisabled}
        onCheckedChange={(on) => onChange(on === true)}
        aria-describedby={hint === undefined ? undefined : `${id}-hint`}
        data-testid={testId}
        className="mt-0.5 size-4"
      />
      <div className="flex min-w-0 flex-col">
        <label htmlFor={id} className="cursor-pointer text-sm text-foreground">
          {label}
        </label>
        {hint === undefined ? null : (
          <span id={`${id}-hint`} className="text-xs text-muted-foreground">
            {hint}
          </span>
        )}
      </div>
    </div>
  );
}
