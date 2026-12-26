// The PDF library, as the webview of any system the app runs on can use it.
//
// The webview is the one of the system, which can be years older than a browser that
// updates itself, and the main build of the library calls what only the newest have. Its
// legacy build brings along what an older one lacks, down to `Promise.withResolvers`: the
// oldest systems that the package installs on have that.

import type * as Pdfjs from 'pdfjs-dist';

export async function loadPdfjs(): Promise<typeof Pdfjs> {
  const [pdfjs, worker] = await Promise.all([
    import('pdfjs-dist/legacy/build/pdf.mjs'),
    // The worker is an asset of the app (`worker-src 'self'`), never one of a CDN, which
    // could put a script into the preview.
    import('pdfjs-dist/legacy/build/pdf.worker.min.mjs?url'),
  ]);
  pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
  return pdfjs;
}

// What a document can need beyond its own bytes, all of it files of the app (see
// `scripts/pdfjs-data.ts`). The library asks for them by name, and no document can have it
// ask for anything else.
export function pdfjsData(): Pick<
  NonNullable<Exclude<Parameters<typeof Pdfjs.getDocument>[0], string | URL | ArrayBuffer>>,
  'cMapUrl' | 'cMapPacked' | 'standardFontDataUrl' | 'wasmUrl' | 'useWasm'
> {
  // The worker asks too, and is itself in another folder.
  const at = (folder: string): string => new URL(`/pdfjs/${folder}/`, document.baseURI).href;
  return {
    cMapUrl: at('cmaps'),
    cMapPacked: true,
    standardFontDataUrl: at('standard_fonts'),
    // The decoders of pictures. There, and only there, the library finds them as JavaScript
    // too, which it takes as WebAssembly is off: the policy of the window does not allow it.
    wasmUrl: at('wasm'),
    useWasm: false,
  };
}
