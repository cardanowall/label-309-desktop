// The transaction the user means, by what they typed or pasted.

import type { DeploymentNetwork } from '../bindings';

export interface Transaction {
  // In lowercase hex.
  readonly hash: string;
  // The network it is on, where the address of its page says so.
  readonly network: DeploymentNetwork | null;
}

const HASH = /(?<![0-9a-f])[0-9a-f]{64}(?![0-9a-f])/g;
const ADDRESS = /https?:\/\/\S+/;

// The sites whose pages are about the main network unless the address names another one.
const OF_MAINNET = [
  'cardanoscan.io',
  'cexplorer.io',
  'adastat.net',
  'explorer.cardano.org',
  'cardanowall.com',
];

function networkOf(text: string): DeploymentNetwork | null {
  const address = ADDRESS.exec(text)?.[0];
  if (address === undefined || !URL.canParse(address)) return null;
  const { hostname, href } = new URL(address);
  for (const network of ['preprod', 'preview'] as const) {
    if (new RegExp(`(?<![a-z0-9])${network}(?![a-z0-9])`).test(href)) return network;
  }
  const isKnown = OF_MAINNET.some((site) => hostname === site || hostname.endsWith(`.${site}`));
  return isKnown ? 'mainnet' : null;
}

// Its hash, or the address of its page in some explorer, which has the hash in it. Null
// when there is none, or more than one.
export function transactionIn(text: string): Transaction | null {
  const lower = text.toLowerCase();
  const [hash, ...others] = new Set(lower.match(HASH) ?? []);
  return hash !== undefined && others.length === 0 ? { hash, network: networkOf(lower) } : null;
}

export function txHashIn(text: string): string | null {
  return transactionIn(text)?.hash ?? null;
}
