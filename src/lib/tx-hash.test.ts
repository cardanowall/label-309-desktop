import { describe, expect, it } from 'vitest';

import { transactionIn, txHashIn } from './tx-hash';

const TX = 'ab'.repeat(32);

describe('transactionIn', () => {
  it('knows the network where the address of a page says it', () => {
    const networkOf = (text: string) => transactionIn(text)?.network;
    expect(networkOf(`https://preprod.cardanoscan.io/transaction/${TX}`)).toBe('preprod');
    expect(networkOf(`https://explorer.cardano.org/preview/tx/${TX}`)).toBe('preview');
    expect(networkOf(`see https://cardanoscan.io/transaction/${TX}`)).toBe('mainnet');
    expect(networkOf(`https://www.cardanowall.com/r/${TX}`)).toBe('mainnet');
    // Nothing says which one these are about.
    expect(networkOf(TX)).toBeNull();
    expect(networkOf(`https://explorer.example/${TX}`)).toBeNull();
    expect(networkOf(`https://cardanoscan.io.example/${TX}`)).toBeNull();
  });
});

describe('txHashIn', () => {
  it('finds the hash in what people have at hand', () => {
    for (const text of [
      TX,
      `  ${TX}\n`,
      TX.toUpperCase(),
      `https://cardanoscan.io/transaction/${TX}?tab=metadata`,
      `https://cexplorer.io/tx/${TX}#data`,
      `tx ${TX}`,
      // The same one twice is one.
      `https://explorer.example/${TX}?tx=${TX}`,
    ]) {
      expect(txHashIn(text), text).toBe(TX);
    }
  });

  it('takes no other number for a hash, and does not choose between two', () => {
    for (const text of [
      '',
      'not a hash',
      TX.slice(1),
      `${TX}a`,
      `${TX}${TX}`,
      `${TX} ${'cd'.repeat(32)}`,
    ]) {
      expect(txHashIn(text), text).toBeNull();
    }
  });
});
