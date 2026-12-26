// The identities of the user: the keys each of them has and what has come of it, and with
// an open vault what can be done with them.
//
// What an identity is called is in the vault, so while it is closed there are only numbers
// for names. The keys are public and always there.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { UserCircle2 } from 'lucide-react';
import { useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { BarActions, ContextActions } from './actions';
import { DetailBody, DetailHeader, DetailSection, Fact, Facts, NothingSelected } from './detail';
import { Fingerprint } from './fingerprint';
import { IdentityActions, NewIdentityMenu, useIdentityActions } from './identity-actions';
import { ListDetailFrame } from './list-detail-frame';
import { ListRow } from './list-row';
import { RowList } from './row-list';
import { CopyButton } from './ui/copy-field';
import { EmptyState } from './ui/empty-state';
import { UntilLock } from './until-lock';
import { commands } from '../bindings';
import type { IdentityCountsDto, IdentityProjection } from '../bindings';
import { readIdentitiesAgain } from '../hooks/read-identities-again';
import { useIdentitiesQuery } from '../hooks/use-identities';
import { useIdentityLabels } from '../hooks/use-identity-labels';
import { isOk } from '../lib/ipc';
import { FAILED, READ_AGAIN } from '../lib/paged-list';
import { useChangesStore } from '../stores/changes-store';
import { selectSensitiveDisabled, useLockStore } from '../stores/lock-store';

const idOf = (identity: IdentityProjection): string => identity.identity_id;

// A key or an address, with its picture, to give to others. A post-quantum address is some
// two thousand characters long, so the text scrolls in its place: it is the picture that
// can be compared by eye. That is always drawn from the hex of the key, so a key looks the
// same everywhere.
function PublicKey({
  heading,
  note,
  value,
  keyHex,
  pictureLabel,
  testId,
}: {
  readonly heading: string;
  readonly note: string;
  readonly value: string;
  readonly keyHex: string;
  readonly pictureLabel: string;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('identities');
  return (
    <DetailSection heading={heading} testId={`${testId}-section`}>
      <p className="text-sm text-muted-foreground">{note}</p>
      <div className="flex items-start gap-3 rounded-lg border border-border bg-card p-3">
        <Fingerprint value={keyHex} size={40} className="shrink-0" ariaLabel={pictureLabel} />
        <code
          className="max-h-16 min-w-0 flex-1 overflow-y-auto break-all font-mono text-xs leading-5 text-foreground"
          data-testid={testId}
        >
          {value}
        </code>
        <CopyButton value={value} label={t('copyKey')} testId={testId} />
      </div>
    </DetailSection>
  );
}

// How many records an identity has published and how many were sealed to it, counted again
// whenever there may be others.
function useCounts(identityId: string): IdentityCountsDto | null {
  const { records, inbox, sent } = useChangesStore();
  const { data } = useQuery({
    queryKey: ['identity-record-counts', identityId, records, inbox, sent],
    // The last numbers stay until the new ones are there, but not for another identity.
    placeholderData: (before, query) => (query?.queryKey[1] === identityId ? before : undefined),
    // Kept only as long as they are shown: the next change makes them old.
    gcTime: 0,
    queryFn: async () => {
      const result = await commands.identityRecordCounts(identityId);
      return isOk(result) ? result.data : null;
    },
  });
  return data ?? null;
}

function IdentityDetail({
  identity,
  name,
}: {
  readonly identity: IdentityProjection;
  readonly name: string;
}): ReactElement {
  const t = useTranslations('identities');
  const locale = useLocale();
  const counts = useCounts(identity.identity_id);
  return (
    <DetailBody testId="identity-detail" data={{ 'data-identity-id': identity.identity_id }}>
      <DetailHeader
        picture={
          <Fingerprint
            value={identity.fingerprint}
            size={40}
            ariaLabel={t('identityFingerprintAria')}
          />
        }
        title={name}
        subtitle={
          identity.archived ? (
            <span data-testid="identity-detail-archived">{t('archivedBadge')}</span>
          ) : undefined
        }
      />
      {counts === null ? null : (
        <Facts>
          <Fact label={t('authoredLabel')} testId="identity-count-authored">
            {Number(counts.authored).toLocaleString(locale)}
          </Fact>
          <Fact label={t('receivedLabel')} testId="identity-count-received">
            {Number(counts.received).toLocaleString(locale)}
          </Fact>
        </Facts>
      )}
      <PublicKey
        testId="identity-key-xwing-recipient"
        heading={t('pqcKeyHeading')}
        note={t('pqcKeyNote')}
        value={identity.age1pqc_recipient}
        keyHex={identity.xwing_pub}
        pictureLabel={t('pqReceiveFingerprintAria')}
      />
      <PublicKey
        testId="identity-key-x25519-recipient"
        heading={t('classicalKeyHeading')}
        note={t('classicalKeyNote')}
        value={identity.age_recipient}
        keyHex={identity.x25519_pub}
        pictureLabel={t('classicalReceiveFingerprintAria')}
      />
      <PublicKey
        testId="identity-key-ed25519-hex"
        heading={t('signingKeyHeading')}
        note={t('signingKeyNote')}
        value={identity.ed25519_pub}
        keyHex={identity.ed25519_pub}
        pictureLabel={t('signingKeyFingerprintAria')}
      />
    </DetailBody>
  );
}

const PHASES = { pending: 'loading', success: 'ready', error: 'failed' } as const;

function Identities({
  selectedId,
  onSelect,
}: {
  readonly selectedId: string | null;
  readonly onSelect: (id: string | null) => void;
}): ReactElement {
  const t = useTranslations('identities');
  const tChrome = useTranslations('chrome');
  const isLocked = useLockStore(selectSensitiveDisabled);
  const { data: identities = [], status, refetch } = useIdentitiesQuery();
  const { nameFor } = useIdentityLabels();
  const nameOf = (identity: IdentityProjection): string =>
    nameFor(identity.identity_id, identities.indexOf(identity));

  const queryClient = useQueryClient();
  const onChanged = (): void => void readIdentitiesAgain(queryClient);
  const { actionsOf, dialogs } = useIdentityActions(onChanged);
  const selected = identities.find((one) => one.identity_id === selectedId) ?? null;

  return (
    <>
      <ListDetailFrame
        listAriaLabel={tChrome('paneList', { name: t('title') })}
        detailAriaLabel={tChrome('paneDetail', { name: t('title') })}
        onClose={selected === null ? null : () => onSelect(null)}
        listTools={isLocked ? null : <NewIdentityMenu onChanged={onChanged} />}
        list={
          <div className="flex min-h-0 flex-1 flex-col border-t border-border/60">
            <RowList
              rows={identities}
              idOf={idOf}
              renderRow={(identity, props, isSelected) => (
                <ListRow
                  key={identity.identity_id}
                  row={props}
                  testId={`identity-row-${identity.identity_id}`}
                  selected={isSelected}
                  picture={<Fingerprint value={identity.fingerprint} size={28} decorative />}
                  title={nameOf(identity)}
                  isMuted={identity.archived}
                  time={null}
                  detail={
                    <span className="font-mono">{`${identity.fingerprint.slice(0, 16)}…`}</span>
                  }
                  state={identity.archived ? t('archivedBadge') : undefined}
                  menu={
                    isLocked ? undefined : (
                      <ContextActions actions={actionsOf(identity, nameOf(identity))} />
                    )
                  }
                  data={{ 'data-archived': identity.archived ? 'true' : 'false' }}
                />
              )}
              selectedId={selectedId}
              onSelect={onSelect}
              onClose={() => onSelect(null)}
              label={t('listHeading')}
              empty={
                <EmptyState
                  icon={
                    <UserCircle2 size={28} aria-hidden="true" className="text-muted-foreground" />
                  }
                  title={t('emptyTitle')}
                  body={t('emptyBody')}
                  action={isLocked ? null : <IdentityActions onChanged={onChanged} />}
                />
              }
              phase={PHASES[status]}
              onRetry={async () => ((await refetch()).isError ? FAILED : READ_AGAIN)}
              testId="identities-list"
            />
          </div>
        }
        detailTools={
          selected === null || isLocked ? null : (
            <BarActions actions={actionsOf(selected, nameOf(selected))} />
          )
        }
        detail={
          selected !== null ? (
            <IdentityDetail
              key={selected.identity_id}
              identity={selected}
              name={nameOf(selected)}
            />
          ) : identities.length > 0 ? (
            <NothingSelected testId="identities-detail-empty">{t('detailEmpty')}</NothingSelected>
          ) : null
        }
      />
      {isLocked ? null : dialogs}
    </>
  );
}

export function IdentitiesView(): ReactElement {
  const [selectedId, setSelectedId] = useState<string | null>(null);
  return (
    <UntilLock>
      <Identities selectedId={selectedId} onSelect={setSelectedId} />
    </UntilLock>
  );
}
