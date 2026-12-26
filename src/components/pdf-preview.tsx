// PDF preview through PDF.js: one page at a time, rendered to a canvas with every
// active feature off.
//
// A document may have thousands of pages, and a page may claim any size. Only the
// page on screen has a canvas, and its resolution is bounded, so the memory a preview
// takes does not depend on the document.
//
// The bytes are fetched once from the stream URL and handed to PDF.js as an
// ArrayBuffer. The document is destroyed on unmount, so the plaintext does not stay in
// the JS heap; the parent revokes the handle.

import type { PDFDocumentProxy, PDFPageProxy } from 'pdfjs-dist';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { useEffect, useRef, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './ui/button';
import { Input } from './ui/input';
import { loadPdfjs, pdfjsData } from '../lib/pdfjs';
import { streamUrl } from '../lib/stream-url';

// A PDF point is 1/72 inch, a CSS pixel 1/96.
const CSS_PIXELS_PER_POINT = 96 / 72;

// The largest canvas of a page. An A3 page at twice the CSS resolution fits; a page of
// several metres is drawn coarser instead of taking gigabytes.
const MAX_CANVAS_PIXELS = 16_000_000;
const MAX_CANVAS_SIDE = 8192;

// The largest picture in a document that is decoded, at up to four bytes a pixel. No canvas
// takes a larger one, so nothing is lost that could be shown.
const MAX_IMAGE_PIXELS = 2 ** 28;

// The scale to draw a page of the given size (in points) at.
function drawingScale(width: number, height: number, pixelRatio: number): number {
  return Math.min(
    CSS_PIXELS_PER_POINT * pixelRatio,
    Math.sqrt(MAX_CANVAS_PIXELS / (width * height)),
    MAX_CANVAS_SIDE / Math.max(width, height),
  );
}

// The loaded library and document, or how loading ended.
function usePdfDocument(token: string): { doc: PDFDocumentProxy | null; failed: boolean } {
  const [doc, setDoc] = useState<PDFDocumentProxy | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const closed = new AbortController();

    async function load(): Promise<void> {
      const pdfjs = await loadPdfjs();

      // PDF.js gets the bytes and never fetches the document.
      const response = await fetch(streamUrl(token), { signal: closed.signal });
      if (!response.ok) throw new Error('stream fetch failed');
      const data = await response.arrayBuffer();
      if (closed.signal.aborted) return;

      const task = pdfjs.getDocument({
        // The document does nothing by itself: no fetching, no forms, no looking into the
        // fonts of the system. What it names without having it comes from the app. There is
        // no option against `eval` in this line of the library: its worker has none.
        ...pdfjsData(),
        data,
        disableAutoFetch: true,
        disableStream: true,
        enableXfa: false,
        useSystemFonts: false,
        maxImageSize: MAX_IMAGE_PIXELS,
      });
      // Destroying the loading task tears down the worker and the transport, which is
      // what releases the plaintext the document retains.
      closed.signal.addEventListener('abort', () => void task.destroy());
      const loaded = await task.promise;
      if (!closed.signal.aborted) setDoc(loaded);
    }

    load().catch(() => {
      if (!closed.signal.aborted) setFailed(true);
    });
    return (): void => closed.abort();
  }, [token]);

  return { doc, failed };
}

// The text of a page, in the order the document has it. It is empty for a scan.
async function writtenOn(page: PDFPageProxy): Promise<string> {
  const { items } = await page.getTextContent();
  return items
    .map((item) => ('str' in item ? `${item.str}${item.hasEOL ? '\n' : ''}` : ''))
    .join('');
}

// Draw page `pageNumber` into the referenced element. The page before stays on screen
// until the new one is ready.
function usePdfPage(
  doc: PDFDocumentProxy | null,
  pageNumber: number,
): {
  containerRef: React.RefObject<HTMLDivElement | null>;
  // The page on the screen, which is not the one asked for while that is being drawn.
  shownPage: number | null;
  // What is written on it.
  text: string;
  failed: boolean;
} {
  const containerRef = useRef<HTMLDivElement | null>(null);
  // The page drawn last, or that could not be drawn. Another page is not affected.
  const [last, setLast] = useState<{ page: number; drawn: boolean; text: string } | null>(null);

  useEffect(() => {
    if (doc === null) return;
    const pdf = doc;
    let left = false;
    let cancel = (): void => {};

    async function draw(): Promise<void> {
      const { AnnotationMode } = await loadPdfjs();
      const page = await pdf.getPage(pageNumber);
      if (left) {
        page.cleanup();
        return;
      }
      const { width, height } = page.getViewport({ scale: 1 });
      const viewport = page.getViewport({
        scale: drawingScale(width, height, window.devicePixelRatio || 1),
      });
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.floor(viewport.width));
      canvas.height = Math.max(1, Math.floor(viewport.height));
      canvas.style.width = `${Math.round(width * CSS_PIXELS_PER_POINT)}px`;
      canvas.className = 'block h-auto max-w-full';
      const task = page.render({
        viewport,
        canvas,
        // No annotation layer, no link actions.
        annotationMode: AnnotationMode.DISABLE,
      });
      cancel = (): void => task.cancel();
      let text: string;
      try {
        await task.promise;
        // A page whose text cannot be read is still shown.
        text = await writtenOn(page).catch(() => '');
      } finally {
        page.cleanup();
      }
      if (left) return;
      setLast({ page: pageNumber, drawn: true, text });
      containerRef.current?.replaceChildren(canvas);
    }

    draw().catch(() => {
      if (left) return;
      containerRef.current?.replaceChildren();
      setLast({ page: pageNumber, drawn: false, text: '' });
    });
    return (): void => {
      left = true;
      cancel();
    };
  }, [doc, pageNumber]);

  return {
    containerRef,
    shownPage: last?.drawn === true ? last.page : null,
    text: last?.text ?? '',
    failed: last !== null && !last.drawn && last.page === pageNumber,
  };
}

// Previous, next, and a field to go to any page.
function Pager({
  page,
  total,
  onGo,
}: {
  readonly page: number;
  readonly total: number;
  readonly onGo: (page: number) => void;
}): ReactElement {
  const t = useTranslations('preview');
  // What is being typed, or null when the field shows the current page.
  const [draft, setDraft] = useState<string | null>(null);

  function go(target: number): void {
    setDraft(null);
    onGo(Math.min(Math.max(target, 1), total));
  }

  function commitDraft(): void {
    const target = Number.parseInt(draft ?? '', 10);
    if (Number.isNaN(target)) {
      setDraft(null);
    } else {
      go(target);
    }
  }

  return (
    <form
      className="flex items-center gap-1 self-stretch text-xs text-muted-foreground"
      onSubmit={(event) => {
        event.preventDefault();
        commitDraft();
      }}
    >
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        disabled={page <= 1}
        onClick={() => go(page - 1)}
        aria-label={t('pdfPrevious')}
        data-testid="preview-pdf-previous"
      >
        <ChevronLeft size={16} aria-hidden="true" />
      </Button>
      <Input
        type="text"
        inputMode="numeric"
        value={draft ?? String(page)}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commitDraft}
        aria-label={t('pdfPageNumber')}
        data-testid="preview-pdf-page-number"
        className="h-8 w-16 text-center tabular-nums"
      />
      <span data-testid="preview-pdf-page-count" className="tabular-nums">
        / {total}
      </span>
      <Button
        type="button"
        variant="ghost"
        size="icon-sm"
        disabled={page >= total}
        onClick={() => go(page + 1)}
        aria-label={t('pdfNext')}
        data-testid="preview-pdf-next"
      >
        <ChevronRight size={16} aria-hidden="true" />
      </Button>
    </form>
  );
}

export function PdfPreview({ token }: { readonly token: string }): ReactElement {
  const t = useTranslations('preview');
  const [page, setPage] = useState(1);
  const { doc, failed: documentFailed } = usePdfDocument(token);
  const { containerRef, shownPage, text, failed: pageFailed } = usePdfPage(doc, page);
  const total = doc?.numPages ?? 0;

  return (
    <div className="flex flex-col items-center gap-3">
      {total > 1 ? <Pager page={page} total={total} onGo={setPage} /> : null}
      <div
        ref={containerRef}
        {...(shownPage !== null
          ? { role: 'img', 'aria-label': t('pdfPageOf', { page: shownPage, total }) }
          : {})}
        data-testid="preview-pdf-page"
        className="flex w-full flex-col items-center"
      />
      {/* The page is a picture, so its text is here for whoever has it read out. */}
      {text.trim() === '' ? null : (
        <p className="sr-only" data-testid="preview-pdf-text">
          {text}
        </p>
      )}
      {documentFailed || pageFailed ? (
        <p
          role="status"
          aria-live="polite"
          data-testid={documentFailed ? 'preview-pdf-error' : 'preview-pdf-page-error'}
          className="text-xs text-muted-foreground"
        >
          {documentFailed ? t('pdfError') : t('pdfPageError')}
        </p>
      ) : null}
    </div>
  );
}
