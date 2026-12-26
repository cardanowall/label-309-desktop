import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import source from '../../src-tauri/src/ipc/bridge.js?raw';

const KEY = 'the key of this start';

interface Internals {
  convertFileSrc: (path: string, protocol: string) => string;
  runCallback: ReturnType<typeof vi.fn>;
  postMessage?: (message: unknown) => Promise<void>;
}

// Run the script as the system does before a page loads, in a window or in a frame of one.
function start(where: 'window' | 'frame' = 'window'): Internals {
  const internals: Internals = {
    convertFileSrc: (path, protocol) => `${protocol}://localhost/${path}`,
    runCallback: vi.fn(),
  };
  const page: Record<string, unknown> = { __TAURI_INTERNALS__: internals };
  page.top = where === 'window' ? page : {};
  page.ipc = { postMessage: otherWay };
  new Function('window', source.replace('__INVOKE_KEY__', JSON.stringify(KEY)))(page);
  return internals;
}

const otherWay = vi.fn();
const fetched = vi.fn<typeof fetch>();
const message = { cmd: 'get_locale', callback: 3, error: 4, payload: { of: new Map([['a', 1]]) } };

function answer(body: string, how: 'ok' | 'error'): Response {
  return new Response(body, {
    headers: { 'content-type': 'application/json', 'Tauri-Response': how },
  });
}

beforeEach(() => {
  vi.stubGlobal('fetch', fetched);
});

afterEach(() => {
  vi.unstubAllGlobals();
  fetched.mockReset();
  otherWay.mockReset();
});

describe('the bridge to the core', () => {
  it('sends a command with the key and hands its answer to the one who asked', async () => {
    const { postMessage, runCallback } = start();
    fetched.mockResolvedValueOnce(answer('"ru"', 'ok'));
    await postMessage?.(message);
    expect(runCallback).toHaveBeenLastCalledWith(3, 'ru');

    const [url, init] = fetched.mock.calls[0]!;
    expect(url).toBe('ipc://localhost/get_locale');
    expect(init?.body).toBe('{"of":{"a":1}}');
    const headers = new Headers(init?.headers);
    expect(headers.get('Tauri-Invoke-Key')).toBe(KEY);
    expect(headers.get('Content-Type')).toBe('application/json');

    fetched.mockResolvedValueOnce(answer('{"code":"locked"}', 'error'));
    await postMessage?.(message);
    expect(runCallback).toHaveBeenLastCalledWith(4, { code: 'locked' });
  });

  it('fails a command that did not get through, and sends the next one like it', async () => {
    const { postMessage, runCallback } = start();
    fetched.mockRejectedValueOnce(new TypeError('Load failed'));
    await postMessage?.(message);
    expect(runCallback).toHaveBeenLastCalledWith(4, expect.objectContaining({ code: 'internal' }));

    fetched.mockResolvedValueOnce(answer('"ru"', 'ok'));
    await postMessage?.(message);
    expect(runCallback).toHaveBeenLastCalledWith(3, 'ru');
    expect(otherWay).not.toHaveBeenCalled();
  });

  it('is not there for what is shown in a frame', () => {
    expect(start('frame').postMessage).toBeUndefined();
  });
});
