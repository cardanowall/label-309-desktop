// @vitest-environment jsdom

// The PDF preview keeps one page in memory, whatever the document claims. PDF.js is
// replaced by a document whose pages the test controls.

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { renderWithIntl } from '../test-support/intl';

const pdf = vi.hoisted(() => ({
  numPages: 1000,
  size: { width: 600, height: 800 },
  opened: [] as number[],
  destroyed: 0,
  released: [] as number[],
  // Resolves with the page once it may be had.
  get: (_page: number): Promise<void> => Promise.resolve(),
  // Resolves the drawing of a page, or rejects it.
  draw: (_page: number): Promise<void> => Promise.resolve(),
  // Resolves with what is written on a page.
  read: (_page: number): Promise<object[]> => Promise.resolve([]),
}));

vi.mock('@tauri-apps/api/core', () => ({
  convertFileSrc: (token: string, protocol: string) => `${protocol}://localhost/${token}`,
}));
const library = {
  AnnotationMode: { DISABLE: 0 },
  getDocument: () => ({
    promise: Promise.resolve({
      numPages: pdf.numPages,
      getPage: (page: number) => {
        pdf.opened.push(page);
        return pdf.get(page).then(() => ({
          getViewport: ({ scale }: { scale: number }) => ({
            width: pdf.size.width * scale,
            height: pdf.size.height * scale,
          }),
          render: ({ canvas }: { canvas: HTMLCanvasElement }) => {
            canvas.dataset['page'] = String(page);
            return { promise: pdf.draw(page), cancel: () => {} };
          },
          getTextContent: () => pdf.read(page).then((items) => ({ items })),
          cleanup: () => {
            pdf.released.push(page);
          },
        }));
      },
    }),
    destroy: () => {
      pdf.destroyed += 1;
      return Promise.resolve();
    },
  }),
};
vi.mock('../lib/pdfjs', () => ({
  loadPdfjs: () => Promise.resolve(library),
  pdfjsData: () => ({}),
}));

import { PdfPreview } from './pdf-preview';

beforeEach(() => {
  pdf.numPages = 1000;
  pdf.size = { width: 600, height: 800 };
  pdf.opened = [];
  pdf.destroyed = 0;
  pdf.released = [];
  pdf.get = () => Promise.resolve();
  pdf.draw = () => Promise.resolve();
  pdf.read = () => Promise.resolve([]);
  vi.stubGlobal('fetch', () => Promise.resolve(new Response(new Uint8Array([1]))));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function canvases(): HTMLCanvasElement[] {
  return [...screen.getByTestId('preview-pdf-page').querySelectorAll('canvas')];
}

async function shown(page: number): Promise<void> {
  await waitFor(() => expect(canvases().map((c) => c.dataset['page'])).toEqual([String(page)]));
}

describe('PdfPreview', () => {
  it('opens a page only when it is asked for, and keeps one canvas', async () => {
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    expect(pdf.opened).toEqual([1]);

    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await shown(2);

    const field = screen.getByTestId('preview-pdf-page-number');
    fireEvent.change(field, { target: { value: '640' } });
    fireEvent.submit(field);
    await shown(640);
    expect(pdf.opened).toEqual([1, 2, 640]);
  });

  it('keeps the page number inside the document and ignores what is not a number', async () => {
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    const field = screen.getByTestId('preview-pdf-page-number') as HTMLInputElement;

    fireEvent.change(field, { target: { value: '99999' } });
    fireEvent.blur(field);
    await shown(1000);

    fireEvent.change(field, { target: { value: 'abc' } });
    fireEvent.blur(field);
    expect(field.value).toBe('1000');
  });

  it('draws a page of any size on a canvas of a bounded one', async () => {
    pdf.size = { width: 14_400, height: 14_400 };
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    const [canvas] = canvases();
    expect(canvas!.width * canvas!.height).toBeLessThanOrEqual(16_000_000);

    cleanup();
    pdf.size = { width: 200_000, height: 10 };
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    expect(canvases()[0]!.width).toBeLessThanOrEqual(8192);
    expect(canvases()[0]!.height).toBeGreaterThan(0);
  });

  it('does not show a page that was left before it was ready', async () => {
    let finishSecond = (): void => {};
    pdf.draw = (page) =>
      page === 2 ? new Promise((resolve) => (finishSecond = resolve)) : Promise.resolve();
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);

    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await waitFor(() => expect(pdf.opened).toEqual([1, 2]));
    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await shown(3);
    finishSecond();
    await new Promise((resolve) => setTimeout(resolve, 0));
    await shown(3);
  });

  it('names the page that is on the screen, not the one that is on its way', async () => {
    let finishSecond = (): void => {};
    pdf.draw = (page) =>
      page === 2 ? new Promise((resolve) => (finishSecond = resolve)) : Promise.resolve();
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    const name = screen.getByRole('img').getAttribute('aria-label');

    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await waitFor(() => expect(pdf.opened).toEqual([1, 2]));
    expect(screen.getByRole('img').getAttribute('aria-label')).toBe(name);
    finishSecond();
    await shown(2);
    expect(screen.getByRole('img').getAttribute('aria-label')).not.toBe(name);
  });

  it('releases a page that was left before the document gave it', async () => {
    let giveSecond = (): void => {};
    pdf.get = (page) =>
      page === 2 ? new Promise((resolve) => (giveSecond = resolve)) : Promise.resolve();
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await waitFor(() => expect(pdf.opened).toEqual([1, 2]));
    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await shown(3);
    giveSecond();
    await waitFor(() => expect([...pdf.released].sort()).toEqual([1, 2, 3]));
  });

  it('a page that cannot be drawn does not close the document', async () => {
    pdf.draw = (page) => (page === 2 ? Promise.reject(new Error('bad')) : Promise.resolve());
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);

    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    expect(await screen.findByTestId('preview-pdf-page-error')).not.toBeNull();
    // The page before must not stand under the number of the broken one.
    expect(canvases()).toEqual([]);

    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await shown(3);
    expect(screen.queryByTestId('preview-pdf-page-error')).toBeNull();
  });

  it('has the text of the page that is shown, for those who have it read out', async () => {
    pdf.read = (page) =>
      page === 2
        ? Promise.reject(new Error('bad'))
        : Promise.resolve([
            { str: `Page ${page}`, hasEOL: true },
            { type: 'mark' },
            { str: 'end' },
          ]);
    renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    expect(screen.getByTestId('preview-pdf-text').textContent).toBe('Page 1\nend');

    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await shown(2);
    expect(screen.queryByTestId('preview-pdf-text')).toBeNull();
    fireEvent.click(screen.getByTestId('preview-pdf-next'));
    await shown(3);
    expect(screen.getByTestId('preview-pdf-text').textContent).toBe('Page 3\nend');
  });

  it('releases the document when it is closed', async () => {
    const { unmount } = renderWithIntl(<PdfPreview token="t" />);
    await shown(1);
    unmount();
    expect(pdf.destroyed).toBe(1);
  });
});
