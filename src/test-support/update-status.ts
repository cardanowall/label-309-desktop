// What the core says of new versions, for a copy of the app that replaces itself.

import type { UpdateStatus_Serialize } from '../bindings';

export function updateStatus(over: Partial<UpdateStatus_Serialize> = {}): UpdateStatus_Serialize {
  return {
    replaces_itself: true,
    channel: 'stable',
    automatic: true,
    checking: false,
    answered: true,
    stage: { kind: 'none' },
    problem: null,
    ...over,
  };
}
