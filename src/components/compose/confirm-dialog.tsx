// The last question before a record is published: what goes out, who can open it, and what
// it costs. Nothing is published, uploaded or paid until the user agrees here.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { HowPublished, OfferDto_Serialize } from '../../bindings';
import { formatBlockTime } from '../../lib/block-time';
import { formatUsdBreakdownMicros } from '../../lib/money';
import { leafCount, useComposeStore } from '../../stores/compose-store';
import { Button } from '../ui/button';
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../ui/dialog';
import { Notice } from '../ui/notice';
import { PriceTable } from './price-table';
import { ReaddressedNotices } from './readdressed';

// What to say when the same was published before, or may have been.
const BEFORE_KEY = {
  published: 'confirmPublishedBefore',
  'given-up': 'confirmMayBePublished',
  failed: 'confirmMayHaveFailed',
} as const satisfies Record<HowPublished, string>;

// What is published, in words: the files with who can open them, and the Merkle batch.
function Contents(): ReactElement {
  const t = useTranslations('compose');
  const tPublication = useTranslations('publication');
  const count = useComposeStore((s) => s.files.length);
  const mode = useComposeStore((s) => s.sealMode);
  const people = useComposeStore((s) => s.recipients.length);
  const isForSelf = useComposeStore((s) => s.sealToSelf);
  const leaves = useComposeStore(leafCount);
  const isListStored = useComposeStore((s) => s.merkleUploadManifest);
  return (
    <ul
      className="flex flex-col gap-1 text-sm text-foreground"
      data-testid="compose-confirm-contents"
      data-files={count}
      data-mode={count > 0 ? mode : undefined}
      data-leaves={leaves}
    >
      {count > 0 ? (
        <li>
          {t('confirmFiles', {
            count,
            mode: mode === 'hashes-only' ? 'hashes' : mode,
            people,
            self: isForSelf ? 'yes' : 'no',
          })}
        </li>
      ) : null}
      {leaves > 0 ? (
        <li data-list={isListStored ? 'public' : 'kept'}>
          {t('confirmList', {
            list: tPublication('titleMerkle', { leaves }),
            stored: isListStored ? 'yes' : 'no',
          })}
        </li>
      ) : null}
    </ul>
  );
}

// Whose the record is, as far as it says that, and whose copy of the files is among it.
function Author({ name }: { readonly name: string }): ReactElement {
  const t = useTranslations('compose');
  const isSigned = useComposeStore((s) => s.sign);
  const hasOwnCopy = useComposeStore(
    (s) => s.files.length > 0 && s.sealMode === 'people' && s.sealToSelf,
  );
  return (
    <p
      className="text-sm text-foreground"
      data-testid="compose-confirm-author"
      data-signed={isSigned}
      data-copy={hasOwnCopy}
    >
      {t('confirmAuthor', {
        name,
        signed: isSigned ? 'yes' : 'no',
        copy: hasOwnCopy ? 'yes' : 'no',
      })}
    </p>
  );
}

export function ConfirmDialog({
  offer,
  author,
  onClose,
  onConfirm,
}: {
  // What the user is asked about, or null when they are not asked.
  readonly offer: OfferDto_Serialize | null;
  // What the identity is called that publishes it.
  readonly author: string;
  readonly onClose: () => void;
  readonly onConfirm: () => void;
}): ReactElement {
  const t = useTranslations('compose');
  const locale = useLocale();
  const count = offer?.records.length ?? 0;
  const before = offer?.published_before ?? null;
  return (
    <Dialog open={offer !== null} onOpenChange={(isOpen) => (isOpen ? undefined : onClose())}>
      {offer === null ? null : (
        <DialogContent
          closeLabel={t('confirmClose')}
          data-testid="compose-confirm-dialog"
          data-records={count}
        >
          <DialogHeader>
            <DialogTitle>{t('confirmTitle')}</DialogTitle>
            <DialogDescription>{t('confirmBody', { count })}</DialogDescription>
          </DialogHeader>
          <Contents />
          <Author name={author} />
          {offer.network === 'mainnet' ? (
            <p className="text-sm text-foreground" data-testid="compose-confirm-where">
              {t('confirmWhere', { gateway: offer.gateway })}
            </p>
          ) : (
            <Notice testId="compose-confirm-test-network">
              {t('confirmTestNetwork', { gateway: offer.gateway, network: offer.network })}
            </Notice>
          )}
          <ReaddressedNotices />
          {before === null ? null : (
            <Notice testId="compose-confirm-published-before">
              {t(BEFORE_KEY[before.how], {
                when: formatBlockTime(before.created_at, locale),
              })}
            </Notice>
          )}
          <div className="border-t border-border pt-3">
            <PriceTable offer={offer} />
          </div>
          {offer.at_most_usd_micros === offer.price_usd_micros ? null : (
            <p className="text-xs text-muted-foreground" data-testid="compose-confirm-at-most">
              {t('confirmAtMost', {
                limit: formatUsdBreakdownMicros(offer.at_most_usd_micros, locale),
              })}
            </p>
          )}
          <DialogFooter>
            <DialogClose asChild>
              <Button variant="outline" size="md" data-testid="compose-confirm-cancel">
                {t('confirmCancel')}
              </Button>
            </DialogClose>
            <Button
              variant="default"
              size="md"
              onClick={onConfirm}
              data-testid="compose-confirm-publish"
            >
              {t('confirmPublish')}
            </Button>
          </DialogFooter>
        </DialogContent>
      )}
    </Dialog>
  );
}
