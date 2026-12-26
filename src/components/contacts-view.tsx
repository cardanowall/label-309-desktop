// The contacts: who the user knows, by the key they sign with, and the addresses that
// records can be sealed to for them.
//
// Nothing but the word of the user ties an address to a signing key, and the screen says
// so wherever a contact is shown.

import { FilePlus2, Pencil, Plus, Trash2, Users } from 'lucide-react';
import { useEffect, useMemo, useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { BarActions, ContextActions, type Action } from './actions';
import { ContactForm } from './contact-form';
import { ContactMark } from './contact-mark';
import { DetailBody, DetailHeader, DetailSection, Fact, Facts, NothingSelected } from './detail';
import { Fingerprint } from './fingerprint';
import { ListDetailFrame } from './list-detail-frame';
import { ListRow } from './list-row';
import { RowList } from './row-list';
import { Button } from './ui/button';
import { CopyButton, CopyField } from './ui/copy-field';
import { EmptyState } from './ui/empty-state';
import { SearchField } from './ui/search-field';
import type { ContactDto_Serialize } from '../bindings';
import { useOutcome } from '../hooks/use-outcome';
import { formatBlockTime } from '../lib/block-time';
import { contactFields } from '../lib/contact-fields';
import { isOk } from '../lib/ipc';
import { hasAddress } from '../lib/recipients';
import { verifiedVia } from '../lib/verified-via';
import { useComposeStore } from '../stores/compose-store';
import { NEW_CONTACT, useContactDraftsStore } from '../stores/contact-drafts-store';
import { useContactsStore } from '../stores/contacts-store';
import { useRouteStore } from '../stores/route-store';

const keyOf = (contact: ContactDto_Serialize): string => contact.ed25519_pub;

function isMeant(contact: ContactDto_Serialize, typed: string): boolean {
  const { label, notes, ed25519_pub, x25519_recipient, xwing_recipient } = contact;
  return [label, notes, ed25519_pub, x25519_recipient, xwing_recipient].some(
    (field) => field?.toLocaleLowerCase().includes(typed) ?? false,
  );
}

function ContactDetail({ contact }: { readonly contact: ContactDto_Serialize }): ReactElement {
  const t = useTranslations('contacts');
  const tChrome = useTranslations('chrome');
  const locale = useLocale();
  const verified = verifiedVia(contact);
  return (
    <DetailBody testId="contact-detail">
      <DetailHeader
        picture={
          <Fingerprint
            value={contact.fingerprint}
            size={40}
            ariaLabel={t('contactFingerprintAria')}
          />
        }
        title={contact.label}
        subtitle={t(hasAddress(contact) ? 'hasReceiveAddress' : 'noReceiveAddress')}
      />

      <DetailSection heading={t('fingerprintCompareTitle')} testId="contact-fingerprint-compare">
        <p className="text-sm text-muted-foreground">{t('fingerprintComparePrompt')}</p>
        <div className="flex items-start gap-2 rounded-lg border border-border bg-card py-1.5 pr-1.5 pl-3">
          <code
            data-testid="contact-fingerprint-value"
            className="min-w-0 flex-1 py-0.5 font-mono text-sm break-all text-foreground"
          >
            {contact.fingerprint}
          </code>
          <CopyButton
            value={contact.fingerprint}
            label={tChrome('copyValue', { label: t('contactFingerprintAria') })}
            testId="contact-fingerprint"
          />
        </div>
      </DetailSection>

      <Facts>
        <Fact label={t('verifiedLabel')} testId="contact-verified-via-badge">
          <span className="inline-flex items-center gap-1.5">
            <ContactMark isChecked={verified !== undefined} />
            {t(verified ?? 'verifiedViaNone')}
            {contact.verified_at === null
              ? null
              : ` · ${formatBlockTime(contact.verified_at, locale)}`}
          </span>
        </Fact>
        {contact.notes === null ? null : (
          <Fact label={t('notesField')}>
            <span className="whitespace-pre-wrap">{contact.notes}</span>
          </Fact>
        )}
      </Facts>

      {hasAddress(contact) ? (
        <div className="flex flex-col gap-1">
          {contact.xwing_recipient === null ? null : (
            <CopyField
              label={t('pqcAddressLabel')}
              value={contact.xwing_recipient}
              testId="contact-pqc-value"
            />
          )}
          {contact.x25519_recipient === null ? null : (
            <CopyField
              label={t('classicalAddressLabel')}
              value={contact.x25519_recipient}
              testId="contact-classical-value"
            />
          )}
        </div>
      ) : null}

      <p
        role="note"
        data-testid="contact-pairing-disclaimer"
        className="text-xs text-muted-foreground"
      >
        {t('pairingDisclaimer')}
      </p>
    </DetailBody>
  );
}

export function ContactsView(): ReactElement {
  const t = useTranslations('contacts');
  const tChrome = useTranslations('chrome');
  const { contacts, phase, refresh, add, remove } = useContactsStore();
  const { drafts, keep } = useContactDraftsStore();
  const navigate = useRouteStore((s) => s.navigate);
  const say = useOutcome();

  // The contact that is open, or a new one.
  const [selectedId, setSelectedId] = useState<string | null>(() =>
    drafts[NEW_CONTACT] === undefined ? null : NEW_CONTACT,
  );
  const [search, setSearch] = useState('');

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const typed = search.trim().toLocaleLowerCase();
  const rows = useMemo(
    () => (typed === '' ? contacts : contacts.filter((one) => isMeant(one, typed))),
    [contacts, typed],
  );
  // The pane beside the list has the form as long as there is something typed that is not
  // saved.
  const draft = selectedId === null ? undefined : drafts[selectedId];
  // What is being changed stays, whatever is typed into the search meanwhile.
  const selected =
    (draft === undefined ? rows : contacts).find((one) => one.ed25519_pub === selectedId) ?? null;

  const showSaved = (contact: ContactDto_Serialize): void => {
    if (!isMeant(contact, typed)) setSearch('');
    setSelectedId(contact.ed25519_pub);
  };

  const actionsOf = (contact: ContactDto_Serialize): readonly Action[] => [
    ...(hasAddress(contact)
      ? [
          {
            id: 'write',
            label: t('write'),
            icon: FilePlus2,
            run: () => {
              // While something is being published, the composer shows that instead.
              useComposeStore.getState().prefillReply(contact);
              navigate('compose');
            },
          },
        ]
      : []),
    {
      id: 'edit',
      label: t('edit'),
      icon: Pencil,
      run: () => {
        setSelectedId(contact.ed25519_pub);
        if (drafts[contact.ed25519_pub] === undefined) {
          keep(contact.ed25519_pub, contactFields(contact));
        }
      },
    },
    {
      id: 'delete',
      label: t('delete'),
      icon: Trash2,
      isDestructive: true,
      startsGroup: true,
      run: () => {
        const { fingerprint: _, added_at: __, ...asItWas } = contact;
        const removed = remove(contact.ed25519_pub).then(isOk);
        void removed.then((isRemoved) => {
          if (isRemoved) keep(contact.ed25519_pub, null);
        });
        void say(removed, {
          text: t('deletedDone', { name: contact.label }),
          undo: async () => {
            const back = await add(asItWas);
            return isOk(back) && back.data.kind === 'saved';
          },
        });
      },
    },
  ];
  const shown = selected === null || draft !== undefined ? [] : actionsOf(selected);
  const main = shown.find(({ id }) => id === 'write');
  const form =
    selectedId !== null && draft !== undefined && (selectedId === NEW_CONTACT || selected !== null)
      ? { of: selectedId, fields: draft }
      : null;

  return (
    <ListDetailFrame
      listAriaLabel={tChrome('paneList', { name: t('title') })}
      detailAriaLabel={tChrome('paneDetail', { name: t('title') })}
      onClose={form !== null || selected !== null ? () => setSelectedId(null) : null}
      listTools={
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={() => {
            setSelectedId(NEW_CONTACT);
            if (drafts[NEW_CONTACT] === undefined) keep(NEW_CONTACT, contactFields(null));
          }}
          aria-label={t('add')}
          title={t('add')}
          data-testid="contacts-add"
        >
          <Plus aria-hidden="true" />
        </Button>
      }
      list={
        <>
          <div className="px-3 py-2">
            <SearchField
              value={search}
              onChange={setSearch}
              label={t('search')}
              testId="contacts-search"
            />
          </div>
          <RowList
            rows={rows}
            idOf={keyOf}
            renderRow={(contact, props, isSelected) => (
              <ListRow
                key={contact.ed25519_pub}
                row={props}
                testId={`contact-row-${contact.ed25519_pub}`}
                selected={isSelected}
                picture={<Fingerprint value={contact.fingerprint} size={28} decorative />}
                title={contact.label}
                mark={<ContactMark isChecked={verifiedVia(contact) !== undefined} />}
                time={null}
                state={drafts[contact.ed25519_pub] === undefined ? null : t('notSaved')}
                detail={
                  hasAddress(contact) ? (
                    <span className="font-mono">{contact.ed25519_pub.slice(0, 16)}…</span>
                  ) : (
                    t('noReceiveAddress')
                  )
                }
                menu={<ContextActions actions={actionsOf(contact)} />}
                data={{ 'data-can-receive': hasAddress(contact) ? 'true' : 'false' }}
              />
            )}
            selectedId={selectedId}
            onSelect={setSelectedId}
            onClose={() => setSelectedId(null)}
            label={t('listHeading')}
            empty={
              typed !== '' ? (
                <EmptyState title={tChrome('nothingFound')} />
              ) : (
                <EmptyState
                  icon={<Users size={28} aria-hidden="true" className="text-muted-foreground" />}
                  title={t('emptyTitle')}
                  body={t('emptyBody')}
                />
              )
            }
            phase={phase}
            onRetry={refresh}
            testId="contacts-list"
          />
        </>
      }
      detailTools={
        shown.length === 0 ? null : (
          <BarActions main={main} others={shown.filter((action) => action !== main)} />
        )
      }
      detail={
        form !== null ? (
          <div className="min-h-0 flex-1 scroll-area">
            <div className="mx-auto max-w-2xl">
              <ContactForm
                key={form.of}
                existing={selected}
                fields={form.fields}
                onFields={(fields) => keep(form.of, fields)}
                onSaved={(contact, isShown) => {
                  keep(form.of, null);
                  if (isShown) showSaved(contact);
                }}
                onExisting={(contact) => {
                  keep(form.of, null);
                  keep(contact.ed25519_pub, contactFields(contact, form.fields));
                  setSelectedId(contact.ed25519_pub);
                }}
                onCancel={() => {
                  keep(form.of, null);
                  if (selected === null) setSelectedId(null);
                }}
              />
            </div>
          </div>
        ) : selected !== null ? (
          <ContactDetail key={selected.ed25519_pub} contact={selected} />
        ) : contacts.length > 0 ? (
          <NothingSelected testId="contacts-detail-empty">{t('detailEmpty')}</NothingSelected>
        ) : null
      }
    />
  );
}
