// The library with what the webview of an older system lacks taken away. In the app
// `Object.prototype` is frozen as well.

import { expect, it } from 'vitest';

import { loadPdfjs } from './pdfjs';

const ONE_PAGE = `%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>endobj
4 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj
5 0 obj<</Length 39>>stream
BT /F1 24 Tf 10 40 Td (An old page) Tj ET
endstream endobj
trailer<</Root 1 0 R>>
`;

it('reads a document in the webview of an older system', async () => {
  const lacking: ReadonlyArray<readonly [object, readonly string[]]> = [
    [Math, ['sumPrecise']],
    [Promise, ['try']],
    [URL, ['parse']],
    [Map.prototype, ['getOrInsert', 'getOrInsertComputed']],
    [WeakMap.prototype, ['getOrInsert', 'getOrInsertComputed']],
    [Uint8Array, ['fromBase64', 'fromHex']],
    [Uint8Array.prototype, ['toBase64', 'toHex']],
  ];
  for (const [owner, names] of lacking) {
    for (const name of names) Reflect.deleteProperty(owner, name);
  }
  Object.freeze(Object.prototype);

  const pdfjs = await loadPdfjs();
  // There are no workers here, so the library takes the same file into its own thread.
  const worker: unknown = await import(/* @vite-ignore */ pdfjs.GlobalWorkerOptions.workerSrc);
  Object.assign(globalThis, { pdfjsWorker: worker });

  const data = new TextEncoder().encode(ONE_PAGE);
  const doc = await pdfjs.getDocument({ data, verbosity: 0 }).promise;
  const { items } = await (await doc.getPage(1)).getTextContent();
  expect(items.map((item) => 'str' in item && item.str)).toEqual(['An old page']);
});
