// The data files of the PDF library, as files of the app at `/pdfjs/`.
//
// A document need not bring everything along: it can name a table of characters that every
// reader has, or one of the standard fonts. And the decoders of the pictures that a scanner
// makes are files of their own. The library asks for these by name, so they keep theirs.

import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, extname, join, resolve } from 'node:path';

import type { Plugin } from 'vite';

const LIBRARY = dirname(createRequire(import.meta.url).resolve('pdfjs-dist/package.json'));
const OURS = resolve(import.meta.dirname, '../fonts');

// The files by whose they are. `folder` is the one the library asks for them in, and `at` the
// one they are in here, with the texts of their licences.
export const DATA = [
  {
    name: 'Adobe CMap Resources',
    license: 'BSD-3-Clause',
    source: 'https://github.com/adobe-type-tools/cmap-resources',
    folder: 'cmaps',
    at: join(LIBRARY, 'cmaps'),
    files: /\.bcmap$/,
    texts: ['LICENSE'],
  },
  {
    name: 'Foxit fonts of PDFium',
    license: 'BSD-3-Clause',
    source: 'https://pdfium.googlesource.com/pdfium',
    folder: 'standard_fonts',
    at: join(LIBRARY, 'standard_fonts'),
    files: /^Foxit.+\.pfb$/,
    texts: ['LICENSE_FOXIT'],
  },
  // The library has it too, but in an older version, which is under the GPL.
  {
    name: 'Liberation Sans',
    version: '2.1.5',
    license: 'OFL-1.1',
    source: 'https://github.com/liberationfonts/liberation-fonts/tree/2.1.5',
    folder: 'standard_fonts',
    at: join(OURS, 'liberation-sans'),
    files: /^LiberationSans-.+\.ttf$/,
    texts: ['LICENSE'],
  },
  // The decoders as JavaScript: the policy of the window allows no WebAssembly.
  {
    name: 'JBIG2 decoder of PDFium',
    license: 'BSD-3-Clause AND Apache-2.0',
    source: 'https://github.com/mozilla/pdf.js.jbig2',
    folder: 'wasm',
    at: join(LIBRARY, 'wasm'),
    files: /^jbig2_nowasm_fallback\.js$/,
    texts: ['LICENSE_JBIG2', 'LICENSE_PDFJS_JBIG2'],
  },
  {
    name: 'OpenJPEG',
    license: 'BSD-2-Clause',
    source: 'https://github.com/mozilla/pdf.js.openjpeg',
    folder: 'wasm',
    at: join(LIBRARY, 'wasm'),
    files: /^openjpeg_nowasm_fallback\.js$/,
    texts: ['LICENSE_OPENJPEG', 'LICENSE_PDFJS_OPENJPEG'],
  },
] as const;

// Where the files are, by the path in the app.
export function files(): Map<string, string> {
  const all = DATA.flatMap(({ folder, at, files: wanted }) =>
    readdirSync(at)
      .filter((name) => wanted.test(name))
      .map((name) => [`pdfjs/${folder}/${name}`, join(at, name)] as const),
  );
  return new Map(all);
}

export function pdfjsData(): Plugin {
  return {
    name: 'pdfjs-data',
    generateBundle() {
      for (const [fileName, path] of files()) {
        this.emitFile({ type: 'asset', fileName, source: readFileSync(path) });
      }
    },
    configureServer(server) {
      const served = files();
      server.middlewares.use((request, response, next) => {
        const path = served.get((request.url ?? '').slice(1).replace(/\?.*$/, ''));
        if (path === undefined) return next();
        const isScript = extname(path) === '.js';
        response.setHeader(
          'content-type',
          isScript ? 'text/javascript' : 'application/octet-stream',
        );
        response.end(readFileSync(path));
      });
    },
  };
}
