// The screen that composes a record and publishes it.
//
// A form in one column, with a bar under it that always says what publishing costs or what
// is still missing. The passphrase to seal with is nowhere but here: no store ever has it.
// What the form has become once it is published takes its place.

import { RotateCcw, Save, UserRoundPlus } from 'lucide-react';
import { useEffect, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { AuthorSection } from './compose/author-section';
import { ContentSection } from './compose/content-section';
import { MoreOptions } from './compose/more-options';
import { PrivacySection } from './compose/privacy-section';
import { PublishBar } from './compose/publish-bar';
import { PublishSuccess } from './compose/publish-success';
import { TechnicalData } from './compose/technical-data';
import { DetailPending } from './detail-pending';
import { SinglePaneFrame } from './list-detail-frame';
import { Button } from './ui/button';
import { EmptyState } from './ui/empty-state';
import { UnfinishedPublication } from './unfinished-publication';
import { NOTHING_TYPED } from './vault-fields';
import type { IdentityProjection } from '../bindings';
import { useComposedPublication } from '../hooks/use-composed-publication';
import { useComposerPrice } from '../hooks/use-composer-price';
import { useIdentitiesQuery } from '../hooks/use-identities';
import { useIdentityLabels } from '../hooks/use-identity-labels';
import { useOutcome } from '../hooks/use-outcome';
import { cn } from '../lib/cn';
import { useDropZone } from '../lib/use-drop-zone';
import { activeIdentityOf, useActiveIdentityStore } from '../stores/active-identity-store';
import { useContactsStore } from '../stores/contacts-store';
import { isNotRead } from '../stores/attached-files';
import { deriveBlockReason, isFilledIn, useComposeStore } from '../stores/compose-store';
import { selectSensitiveDisabled, useLockStore } from '../stores/lock-store';
import { useKeychainStore } from '../stores/keychain-store';
import { selectBalance, useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';

const NONE: readonly IdentityProjection[] = [];

// What was in the form and saved nowhere when something else took its place: say so, with
// the way to have it back.
function useSetAside(): void {
  const t = useTranslations('compose');
  const say = useOutcome();
  const form = useComposeStore((s) => s.setAside);
  useEffect(() => {
    if (form === null) return;
    useComposeStore.setState({ setAside: null });
    const takeBack = (): Promise<boolean> =>
      Promise.resolve(useComposeStore.getState().takeBack(form));
    void say(Promise.resolve(true), { text: t('setAside'), undo: takeBack });
  }, [form, say, t]);
}

function FormTools(): ReactElement {
  const t = useTranslations('compose');
  const say = useOutcome();
  const isEmpty = useComposeStore((s) => !isFilledIn(s));
  const isPublishing = useComposeStore((s) => s.publishInFlight);
  const isSaving = useComposeStore((s) => s.draftSaveInFlight);
  const saveDraft = useComposeStore((s) => s.saveDraft);
  const reset = useComposeStore((s) => s.reset);
  return (
    <>
      <Button
        variant="ghost"
        size="sm"
        onClick={reset}
        disabled={isEmpty || isPublishing}
        data-testid="compose-reset"
      >
        <RotateCcw aria-hidden="true" />
        {t('resetForm')}
      </Button>
      <Button
        variant="ghost"
        size="sm"
        onClick={() => void say(saveDraft(), { text: t('draftSaved') })}
        disabled={isEmpty || isPublishing || isSaving}
        data-testid="compose-save-draft"
      >
        <Save aria-hidden="true" />
        {t('saveDraft')}
      </Button>
    </>
  );
}

function ComposeForm({
  identities,
}: {
  readonly identities: readonly IdentityProjection[];
}): ReactElement {
  const t = useTranslations('compose');
  const composed = useComposeStore();
  const { sealMode, publishInFlight, publish, addFiles, paramsForGroup } = composed;

  // The identity that is active everywhere else publishes here too, and choosing one here
  // makes it so.
  const activeIdentityId = useActiveIdentityStore((s) => s.activeIdentityId);
  const active = activeIdentityOf(identities, activeIdentityId);
  // The one a draft was to be published as may be gone, and nobody is put in its place.
  const identityId = composed.goneAuthor === null ? (active?.identity_id ?? null) : null;
  const { nameFor } = useIdentityLabels();
  const author =
    identityId === null || active === null ? '' : nameFor(identityId, identities.indexOf(active));
  const isLocked = useLockStore(selectSensitiveDisabled);
  const locks = useLockStore((s) => s.locks);
  const gateway = useProviderStore((s) => s.active);
  const balanceMicros = useProviderStore(selectBalance);
  const getBalance = useProviderStore((s) => s.getBalance);
  const askKeychainAgain = useKeychainStore((s) => s.askAgain);
  // Whom the contacts are sealed to is known once these were read.
  const { refresh: readContacts } = useContactsStore();

  // It goes when it is handed to the core, when another mode is chosen, when another form
  // takes the place of this one, and with the lock of the vault, which puts secrets away.
  const [typed, setTyped] = useState(NOTHING_TYPED);
  const isByPassphrase = sealMode === 'passphrase';
  useEffect(() => setTyped(NOTHING_TYPED), [isByPassphrase, composed.forms, locks]);

  const isGatewayReady = gateway?.has_key === true;
  const gatewayId = isGatewayReady && !isLocked ? gateway.id : null;
  // Whether the balance covers the price is said before the user agrees to it.
  useEffect(() => {
    if (gatewayId !== null) void getBalance(gatewayId);
  }, [gatewayId, getBalance]);
  const price = useComposerPrice({
    identityId,
    account: gateway?.account ?? null,
    // The core forgets what it has prepared when the vault is locked. News of the same
    // gateway change nothing.
    circumstances: [identityId, gateway?.account, locks, isLocked].join(' '),
    // What is being published, or waits to be, has its price already.
    isPriceable:
      isGatewayReady &&
      composed.publicationId === null &&
      !composed.files.some(isNotRead) &&
      paramsForGroup(0) !== null,
  });
  const reason = deriveBlockReason(price.isOld ? { ...composed, quoteStatus: 'idle' } : composed, {
    locked: isLocked,
    identitySelected: identityId !== null,
    gateway: gateway === null ? 'none' : gateway.has_key ? 'ready' : 'without-key',
    passphraseReady: !isByPassphrase || (typed.first.length > 0 && typed.first === typed.again),
    balanceMicros,
  });

  const { zone, dragging } = useDropZone<HTMLDivElement>(addFiles, publishInFlight);
  return (
    <SinglePaneFrame
      ariaLabel={t('title')}
      tools={<FormTools />}
      footer={
        <PublishBar
          reason={reason}
          author={author}
          onAskAgain={() => {
            if (reason?.code === 'needs-contacts') void readContacts();
            else if (reason?.quoteError === 'keychain-unavailable')
              void askKeychainAgain().then(price.ask);
            else if (reason?.code !== 'needs-funds') price.ask();
            else if (gateway !== null) void getBalance(gateway.id);
          }}
          onPublish={(offerId) => {
            void publish(offerId, isByPassphrase ? typed.first : null);
            setTyped(NOTHING_TYPED);
          }}
        />
      }
    >
      <div {...zone} className="flex-1 px-6 py-6">
        <div className="mx-auto flex max-w-2xl flex-col gap-8">
          {/* What is being published cannot be changed any more. */}
          <fieldset
            disabled={publishInFlight}
            data-testid="compose-form-fieldset"
            className={cn('flex min-w-0 flex-col gap-8', publishInFlight && 'opacity-60')}
          >
            <ContentSection isHeldOver={dragging} />
            <PrivacySection passphrase={typed} onPassphraseChange={setTyped} />
            <AuthorSection
              identities={identities}
              identityId={identityId}
              onChoose={composed.chooseAuthor}
            />
            <MoreOptions />
          </fieldset>
          <TechnicalData />
        </div>
      </div>
    </SinglePaneFrame>
  );
}

export function ComposeView(): ReactElement {
  const t = useTranslations('compose');
  const navigate = useRouteStore((s) => s.navigate);
  // Which there are is read anew with every lock of the vault. What is typed waits for that.
  const { data: identities } = useIdentitiesQuery();
  const composed = useComposedPublication();
  useSetAside();

  if (identities?.length === 0) {
    return (
      <SinglePaneFrame ariaLabel={t('title')}>
        <EmptyState
          testId="compose-no-identities"
          icon={<UserRoundPlus size={28} aria-hidden="true" className="text-muted-foreground" />}
          title={t('identityNone')}
          body={t('identityNoneBody')}
          action={
            <Button
              className="mt-2"
              onClick={() => navigate('identities')}
              data-testid="compose-no-identities-cta"
            >
              {t('ctaGoIdentities')}
            </Button>
          }
        />
      </SinglePaneFrame>
    );
  }
  switch (composed.state) {
    case 'form':
      return <ComposeForm identities={identities ?? NONE} />;
    case 'unfinished':
      return (
        <SinglePaneFrame ariaLabel={t('title')}>
          <div className="mx-auto w-full max-w-2xl p-6">
            <UnfinishedPublication publication={composed.publication} />
          </div>
        </SinglePaneFrame>
      );
    case 'finished':
      return <PublishSuccess published={composed.records} />;
    case 'asking':
      return (
        <SinglePaneFrame ariaLabel={t('title')}>
          <DetailPending failed={composed.hasFailed} testId="compose-ending" />
        </SinglePaneFrame>
      );
  }
}
