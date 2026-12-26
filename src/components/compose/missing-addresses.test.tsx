// @vitest-environment jsdom

// The recipients without an address of the encryption the user prefers: what that means for
// the records is told as it is, and the address can be added.

import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { useComposeStore } from '../../stores/compose-store';
import { renderWithIntl } from '../../test-support/intl';
import { MissingAddresses } from './missing-addresses';

const form = () => useComposeStore.getState();
const records = () => screen.queryByTestId('compose-missing-addresses')?.dataset['records'];
const typed = (value: string) =>
  fireEvent.change(screen.getByTestId('compose-missing-address'), { target: { value } });
const add = () => screen.getByTestId<HTMLButtonElement>('compose-missing-address-add');

beforeEach(() => {
  form().reset();
  renderWithIntl(<MissingAddresses />);
});

afterEach(cleanup);

describe('a recipient without an address of the preferred encryption', () => {
  it('gets a record of their own when the others have one', () => {
    act(() => form().addRecipient('age1pqc1ada'));
    expect(records()).toBeUndefined();
    act(() => form().addRecipient('age1bob'));
    expect(records()).toBe('2');
    act(() => form().removeRecipient(form().recipients[0]!.id));
    expect(records()).toBe('1');
    // What the user prefers is what they have.
    act(() => form().setSchemePreference('x25519'));
    expect(records()).toBeUndefined();
  });

  it('is in the record of the others once the address is added', () => {
    act(() => {
      form().addRecipient('age1pqc1ada');
      form().addRecipient('age1bob');
    });
    // Neither an address of the other encryption nor one that somebody has already.
    for (const address of ['age1carol', 'age1pqc1ada', 'nonsense']) {
      typed(address);
      expect(add().disabled).toBe(true);
    }
    typed(' age1pqc1bob ');
    fireEvent.click(add());
    expect(form().recipients[1]).toMatchObject({ classical: 'age1bob', pqc: 'age1pqc1bob' });
    expect(records()).toBeUndefined();
  });
});
