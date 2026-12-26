// What was checked on a test network looks like any other. Anyone can have a record there
// for nothing, and such a network may be started anew, so it is said beside the outcome.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { DeploymentNetwork } from '../../bindings';
import { Notice } from '../ui/notice';

export function TestNetworkNote({
  network,
}: {
  readonly network: DeploymentNetwork;
}): ReactElement | null {
  const t = useTranslations('verify');
  return network === 'mainnet' ? null : (
    <Notice testId="verify-test-network">{t('testNetwork', { network })}</Notice>
  );
}
