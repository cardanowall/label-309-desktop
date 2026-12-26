// What is still missing before the record can be published: the first thing, in words, with
// a way to put it in order where there is one.

import type { ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { isPutInOrderInSettings, publicationProblem } from '../../lib/publication-problems';
import type { BlockReason as Reason, BlockReasonCode } from '../../stores/compose-store';
import { useRouteStore } from '../../stores/route-store';
import { askToUnlock } from '../../stores/unlock-store';
import { Button } from '../ui/button';

// `needs-quote` has no text here: the place of the price says that it is on its way.
const TEXTS = {
  'needs-unlock': 'needsUnlock',
  'needs-identity': 'needsIdentity',
  'needs-provider': 'needsProvider',
  'needs-key': 'needsKey',
  'needs-content': 'needsContent',
  'needs-file-ok': 'needsFileOk',
  'needs-hashing': 'needsHashing',
  'invalid-leaves': 'merkleInvalid',
  'too-many-leaves': 'merkleTooMany',
  'needs-file-to-seal': 'needsFileToSeal',
  'needs-recipients-or-self': 'needsRecipientsOrSelf',
  'needs-contacts': 'needsContacts',
  'needs-passphrase': 'needsPassphrase',
  'needs-public-ack': 'needsPublicAck',
  'invalid-supersedes': 'needsSupersedesValid',
  'needs-funds': 'needsFunds',
  'too-large': 'needsTooLarge',
} as const satisfies Record<Exclude<BlockReasonCode, 'no-price' | 'needs-quote'>, string>;

type Way = 'unlock' | 'settings' | 'identities' | 'again';

const WAY_LABELS = {
  unlock: 'ctaUnlock',
  settings: 'ctaOpenSettings',
  identities: 'ctaGoIdentities',
} as const;

function waysOut({ code, quoteError }: Reason): readonly Way[] {
  switch (code) {
    case 'needs-unlock':
      return ['unlock'];
    case 'needs-identity':
      return ['identities'];
    case 'needs-provider':
    case 'needs-key':
      return ['settings'];
    // What stood in the way may be in order by now, and only asking again tells.
    case 'needs-contacts':
    case 'needs-funds':
      return ['again'];
    case 'no-price':
      return quoteError !== undefined && isPutInOrderInSettings(quoteError)
        ? ['settings', 'again']
        : ['again'];
    default:
      return [];
  }
}

export function BlockReason({
  reason,
  onAskAgain,
}: {
  readonly reason: Reason | null;
  // Ask once more for what is missing: the price, the balance or the contacts.
  readonly onAskAgain: () => void;
}): ReactElement | null {
  const t = useTranslations('compose');
  const tChrome = useTranslations('chrome');
  const tPublication = useTranslations('publication');
  const navigate = useRouteStore((s) => s.navigate);
  const openSettings = useRouteStore((s) => s.openSettings);
  if (reason === null || reason.code === 'needs-quote') return null;

  const { code, quoteError } = reason;
  const run = (way: Way): void => {
    if (way === 'unlock') askToUnlock();
    else if (way === 'again') onAskAgain();
    else if (way === 'settings') openSettings('gateways');
    else navigate(way);
  };
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
      <p
        role="status"
        data-testid="compose-block-reason"
        data-code={code}
        className="text-sm text-muted-foreground"
      >
        {code === 'no-price'
          ? tPublication('problem', {
              reason: quoteError === undefined ? 'other' : publicationProblem(quoteError),
            })
          : t(TEXTS[code])}
      </p>
      {waysOut(reason).map((way) => (
        <Button
          key={way}
          variant="outline"
          size="sm"
          onClick={() => run(way)}
          data-testid={`compose-block-${way}`}
        >
          {way === 'again' ? tChrome('retry') : t(WAY_LABELS[way])}
        </Button>
      ))}
    </div>
  );
}
