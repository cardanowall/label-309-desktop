// @vitest-environment jsdom

// CopyField / CopyButton semantics. The reusable copy affordance is used on every
// load-bearing public value in the detail panes, so this pins its observable
// behaviour: it copies the FULL value (regardless of on-screen truncation),
// reflects a transient "copied" state. Tests
// assert the rendered semantics (aria-label / data-copied / the value text /
// title), never a CSS token.

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { IntlProvider } from 'use-intl';

import { CopyButton, CopyField } from './copy-field';
import deCatalog from '../../messages/de.json';
import { playClipboard } from '../../test-support/clipboard';
import { renderWithIntl } from '../../test-support/intl';

let copied: string[];

beforeEach(() => {
  copied = playClipboard();
});
afterEach(cleanup);

describe('CopyButton', () => {
  it('copies the full value and reflects a transient copied state', async () => {
    renderWithIntl(<CopyButton value="the-full-value" label="Copy it" testId="thing" />);
    const button = screen.getByTestId('thing-copy');
    expect(button.getAttribute('aria-label')).toBe('Copy it');
    expect(button.getAttribute('data-copied')).toBe('false');

    fireEvent.click(button);

    // The WHOLE value is placed on the clipboard.
    expect(copied).toEqual(['the-full-value']);
    // The button flips to the copied state once the write resolves.
    await waitFor(() => {
      expect(button.getAttribute('data-copied')).toBe('true');
    });
  });
});

describe('CopyField', () => {
  it('middle-truncates a long value on screen but copies it whole', () => {
    const long = 'abcdef0123456789abcdef0123456789'; // 32 chars > the truncate threshold
    renderWithIntl(<CopyField label="tx" value={long} testId="field-tx" />);

    const value = screen.getByTestId('field-tx');
    // The on-screen text is truncated (an ellipsis), but the FULL value rides in
    // the title for inspection.
    expect(value.textContent).toContain('…');
    expect(value.textContent).not.toBe(long);
    expect(value.getAttribute('title')).toBe(long);

    // Copy puts the whole untruncated value on the clipboard.
    fireEvent.click(screen.getByTestId('field-tx-copy'));
    expect(copied).toEqual([long]);
  });

  it('renders a short value in full (no truncation)', () => {
    renderWithIntl(<CopyField label="v" value="1" testId="field-v" />);
    expect(screen.getByTestId('field-v').textContent).toBe('1');
  });

  it('renders an em dash for an empty value', () => {
    renderWithIntl(<CopyField label="x" value="" testId="field-x" />);
    expect(screen.getByTestId('field-x').textContent).toBe('—');
    // An empty value carries no inspection title.
    expect(screen.getByTestId('field-x').getAttribute('title')).toBeNull();
  });

  it('defaults the copy button label to the localized "Copy <label>"', () => {
    renderWithIntl(<CopyField label="nonce" value="ff" testId="field-n" />);
    // The default resolves through the catalog (chrome.copyValue).
    expect(screen.getByTestId('field-n-copy').getAttribute('aria-label')).toBe('Copy nonce');
  });

  it('translates the default copy label per locale (no hardcoded English)', () => {
    // Proving the name flows through chrome.copyValue rather than an English
    // literal: under the German catalog the same field must announce the German
    // phrasing. A regression to a hardcoded `Copy ${label}` would fail here.
    render(
      <IntlProvider locale="de" messages={deCatalog} onError={() => {}}>
        <CopyField label="nonce" value="ff" testId="field-de" />
      </IntlProvider>,
    );
    expect(screen.getByTestId('field-de-copy').getAttribute('aria-label')).toBe('nonce kopieren');
  });
});
