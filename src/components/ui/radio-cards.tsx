// One choice among a few that need a word of explanation, in one framed list. What belongs
// to the chosen option is shown under it, inside the list, by the caller: options and
// details are children in their order.
//
// These are native radio buttons, not those of Radix: browsers group them by their name,
// so anything may stand between them, and only they are moved through with the arrow keys.
// A roving focus would take the arrows from the text fields of the details.
//
// The caller names the group: it goes into something with a `role="group"` and a name.

import { createContext, use, type ReactElement, type ReactNode } from 'react';

import { cn } from '../../lib/cn';

interface Choice {
  readonly name: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
}

const ChoiceContext = createContext<Choice | null>(null);

export function RadioCards<T extends string>({
  name,
  value,
  onChange,
  children,
}: {
  // Shared by the radio buttons of the group and by no others on the screen.
  readonly name: string;
  readonly value: T;
  readonly onChange: (value: T) => void;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <ChoiceContext value={{ name, value, onChange: (chosen) => onChange(chosen as T) }}>
      <div className="rounded-lg border border-border bg-card">{children}</div>
    </ChoiceContext>
  );
}

export function RadioCard({
  value,
  title,
  hint,
  testId,
  children,
}: {
  readonly value: string;
  readonly title: string;
  readonly hint: string;
  readonly testId: string;
  // What belongs to this option, shown while it is chosen.
  readonly children?: ReactNode;
}): ReactElement {
  const choice = use(ChoiceContext);
  if (choice === null) throw new Error('a RadioCard stands in RadioCards');
  const isChosen = choice.value === value;
  return (
    <div className="border-b border-border/60 last:border-b-0">
      <label className="flex cursor-pointer items-start gap-3 px-3 py-2">
        <input
          type="radio"
          name={choice.name}
          value={value}
          checked={isChosen}
          onChange={() => choice.onChange(value)}
          data-state={isChosen ? 'checked' : 'unchecked'}
          data-testid={testId}
          className="peer sr-only"
        />
        <span
          aria-hidden="true"
          className={cn(
            'mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border bg-background motion-safe:transition-colors',
            'peer-focus-visible:ring-2 peer-focus-visible:ring-ring peer-focus-visible:ring-offset-2 peer-focus-visible:ring-offset-card',
            isChosen ? 'border-primary bg-primary' : 'border-input',
          )}
        >
          {isChosen ? <span className="size-1.5 rounded-full bg-primary-foreground" /> : null}
        </span>
        <span className="flex min-w-0 flex-col">
          <span className="text-sm font-medium text-foreground">{title}</span>
          <span className="text-xs text-muted-foreground">{hint}</span>
        </span>
      </label>
      {isChosen && children != null ? <div className="pt-1 pr-3 pb-3 pl-10">{children}</div> : null}
    </div>
  );
}
