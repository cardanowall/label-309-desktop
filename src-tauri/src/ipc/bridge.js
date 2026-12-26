// How the window reaches the core. It is in the place of Tauri's own bridge, which it
// follows, except for two things:
//
// - A frame has no bridge. What stands in one is opened content, and on Windows the
//   system runs this in every frame. Without the key no command is answered, neither one
//   of the app nor one of Tauri, so the content has nothing to ask with.
// - A request that does not get through has failed, and the next one is sent like it.
//   Tauri would send it and all that follow another way, on which nothing but the page
//   itself says where they are from; the core refuses those, so one lost request would
//   take the whole window with it.
/* eslint no-undef: off -- it runs in the window, with the key put in by the core */
(function () {
  if (window.top !== window) return;
  const key = __INVOKE_KEY__;

  // What has a form of its own for the core says so under this name.
  const TO_CORE = '__TAURI_TO_IPC_KEY__';
  const forCore = (_name, value) => {
    if (value instanceof Map) return Object.fromEntries(value);
    if (value instanceof Uint8Array) return Array.from(value);
    if (value instanceof ArrayBuffer) return Array.from(new Uint8Array(value));
    if (typeof value === 'object' && value !== null && TO_CORE in value) return value[TO_CORE]();
    return value;
  };
  const isBytes = (payload) =>
    payload instanceof ArrayBuffer || ArrayBuffer.isView(payload) || Array.isArray(payload);

  const read = (response) => {
    const type = response.headers.get('content-type') || '';
    if (type.startsWith('application/json')) return response.json();
    return type.startsWith('text/plain') ? response.text() : response.arrayBuffer();
  };

  const postMessage = async ({ cmd, callback, error, payload, options }) => {
    const headers = new Headers((options && options.headers) || {});
    headers.set('Content-Type', isBytes(payload) ? 'application/octet-stream' : 'application/json');
    headers.set('Tauri-Callback', callback);
    headers.set('Tauri-Error', error);
    headers.set('Tauri-Invoke-Key', key);
    const { convertFileSrc, runCallback } = window.__TAURI_INTERNALS__;
    let answer;
    try {
      const response = await fetch(convertFileSrc(cmd, 'ipc'), {
        method: 'POST',
        body: isBytes(payload) ? payload : JSON.stringify(payload, forCore),
        headers,
      });
      const isOk = response.headers.get('Tauri-Response') === 'ok';
      answer = [isOk ? callback : error, await read(response)];
    } catch {
      answer = [error, { code: 'internal', message: 'The core was not reached.' }];
    }
    runCallback(...answer);
  };

  Object.defineProperty(window.__TAURI_INTERNALS__, 'postMessage', { value: postMessage });
})();
