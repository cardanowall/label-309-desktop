// @vitest-environment jsdom

// PreviewPanel renderer-dispatch lock. The core decides the render kind and
// mints a `stream://` token; this component must mount exactly the right element
// per kind and point it at the stream URL. The security-load-bearing assertions:
// the document iframe carries a `sandbox` attribute WITHOUT `allow-scripts` and
// WITHOUT `allow-same-origin` (an opaque origin with scripts inert), and a
// `none` / denylisted item shows the download affordance — never a media element
// that would try to load executable/unknown bytes.
//
// Assertions are on element kind / attributes / data-state, never on copy or
// Tailwind classes. The IPC + stream-URL boundary is mocked: `convertFileSrc`
// returns a deterministic URL so we can assert the element src derives from the
// token.

import { cleanup, screen } from '@testing-library/react';

import { renderWithIntl } from '../test-support/intl';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { OpenedItemDto_Serialize, PreviewRenderDto, FileLabelDto } from '../bindings';

// Deterministic stream URL from the token, so a test can assert the element's
// src carries the token. The real helper calls Tauri's convertFileSrc; mocking
// it here keeps the test hermetic (no window.__TAURI_INTERNALS__ in jsdom).
vi.mock('@tauri-apps/api/core', () => ({
  convertFileSrc: (token: string, protocol: string) => `${protocol}://localhost/${token}`,
}));

// The PDF branch loads the library, which draws into a real DOM.
vi.mock('../lib/pdfjs', () => ({
  loadPdfjs: () =>
    Promise.resolve({
      AnnotationMode: { DISABLE: 0 },
      getDocument: () => ({
        promise: Promise.resolve({ numPages: 0, getPage: () => Promise.resolve({}) }),
        destroy: () => {},
      }),
    }),
}));

import { PreviewPanel } from './preview-panel';

function openFor(
  render: PreviewRenderDto,
  overrides: Partial<OpenedItemDto_Serialize> = {},
): OpenedItemDto_Serialize {
  const label: FileLabelDto =
    render === 'raster'
      ? 'image'
      : render === 'pdf'
        ? 'pdf'
        : render === 'audio'
          ? 'audio'
          : render === 'video'
            ? 'video'
            : render === 'none'
              ? 'unknown'
              : 'text';
  return {
    token: 'f'.repeat(64),
    render,
    label,
    ext: '.bin',
    mime: null,
    size_bytes: '1024',
    is_denylisted: false,
    ...overrides,
  };
}

function renderPanel(open: OpenedItemDto_Serialize) {
  return renderWithIntl(<PreviewPanel open={open} onClose={() => {}} />);
}

afterEach(cleanup);

describe('PreviewPanel renderer dispatch', () => {
  // An SVG in a frame could connect to a server its author names.
  it.each<PreviewRenderDto>(['raster', 'svg'])('shows %s as an image', (renderKind) => {
    renderPanel(openFor(renderKind));
    const img = screen.getByTestId('preview-image') as HTMLImageElement;
    expect(img.tagName).toBe('IMG');
    // The src derives from the minted token via the stream protocol.
    expect(img.getAttribute('src')).toBe(`stream://localhost/${'f'.repeat(64)}`);
  });

  // Every document-family render kind goes to the sandboxed iframe.
  it.each<PreviewRenderDto>(['html', 'text', 'json', 'csv'])(
    'mounts a sandboxed <iframe> for %s with no scripts and no same-origin',
    (renderKind) => {
      renderPanel(openFor(renderKind));
      const iframe = screen.getByTestId('preview-iframe') as HTMLIFrameElement;
      expect(iframe.tagName).toBe('IFRAME');
      // The bytes flow via src (stream://), never srcDoc.
      expect(iframe.getAttribute('src')).toBe(`stream://localhost/${'f'.repeat(64)}`);
      expect(iframe.getAttribute('srcdoc')).toBeNull();

      // The load-bearing sandbox assertion: the attribute is present and carries
      // NEITHER allow-scripts NOR allow-same-origin (an opaque, inert origin).
      const sandbox = iframe.getAttribute('sandbox');
      expect(sandbox).not.toBeNull();
      expect(sandbox).toBe('');
      const tokens = (sandbox ?? '').split(/\s+/).filter(Boolean);
      expect(tokens).not.toContain('allow-scripts');
      expect(tokens).not.toContain('allow-same-origin');
      expect(tokens).not.toContain('allow-top-navigation');
      expect(tokens).not.toContain('allow-popups');
      expect(tokens).not.toContain('allow-forms');
      expect(tokens).not.toContain('allow-modals');
      expect(tokens).not.toContain('allow-downloads');
    },
  );

  it('mounts a native <audio> element for audio', () => {
    renderPanel(openFor('audio', { mime: 'audio/mpeg', ext: '.mp3' }));
    const audio = screen.getByTestId('preview-audio') as HTMLAudioElement;
    expect(audio.tagName).toBe('AUDIO');
    expect(audio.getAttribute('src')).toBe(`stream://localhost/${'f'.repeat(64)}`);
  });

  it('mounts a native <video> element for video', () => {
    renderPanel(openFor('video', { mime: 'video/mp4', ext: '.mp4' }));
    const video = screen.getByTestId('preview-video') as HTMLVideoElement;
    expect(video.tagName).toBe('VIDEO');
    expect(video.getAttribute('src')).toBe(`stream://localhost/${'f'.repeat(64)}`);
  });

  it('mounts the PDF.js page for a pdf', () => {
    renderPanel(openFor('pdf', { mime: 'application/pdf', ext: '.pdf' }));
    expect(screen.getByTestId('preview-pdf-page')).not.toBeNull();
    // A pdf is not a document-family render (it is fetched, not framed).
    expect(screen.getByTestId('preview-panel').getAttribute('data-document')).toBe('false');
  });

  it('shows no content of a file that has no renderer', () => {
    renderPanel(openFor('none', { ext: '.bin' }));
    expect(screen.getByTestId('preview-unavailable')).not.toBeNull();
    // No media/document element is mounted for an unrenderable item.
    expect(screen.queryByTestId('preview-image')).toBeNull();
    expect(screen.queryByTestId('preview-iframe')).toBeNull();
    expect(screen.queryByTestId('preview-audio')).toBeNull();
    expect(screen.queryByTestId('preview-video')).toBeNull();
  });

  it('says of a file that is only too large that it is, and of a denylisted one what it is', () => {
    renderPanel(openFor('too_large', { ext: '.pdf' }));
    expect(screen.getByTestId('preview-too-large')).not.toBeNull();
    expect(screen.queryByTestId('preview-unavailable')).toBeNull();
    cleanup();
    renderPanel(openFor('too_large', { ext: '.bin', is_denylisted: true }));
    expect(screen.getByTestId('preview-unavailable-advisory')).not.toBeNull();
  });

  it('shows no content of a denylisted file, and warns about it', () => {
    // Even when the core names a renderer for it.
    renderPanel(openFor('raster', { is_denylisted: true, ext: '.bin', label: 'executable' }));
    const unavailable = screen.getByTestId('preview-unavailable');
    expect(unavailable.getAttribute('data-denylisted')).toBe('true');
    expect(screen.getByTestId('preview-unavailable-advisory')).not.toBeNull();
    // No raster element despite render=raster, because the bytes are denylisted.
    expect(screen.queryByTestId('preview-image')).toBeNull();
  });

  it('the close affordance invokes onClose', () => {
    const onClose = vi.fn();
    renderWithIntl(<PreviewPanel open={openFor('raster')} onClose={onClose} />);
    (screen.getByTestId('preview-close') as HTMLButtonElement).click();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('shows the detected MIME beside the label when present', () => {
    renderPanel(openFor('svg', { mime: 'image/svg+xml', ext: '.svg' }));
    expect(screen.getByTestId('preview-mime').textContent).toBe('image/svg+xml');
  });

  it('falls back to the extension when the MIME is null (never blank)', () => {
    // A format with no stable MIME (e.g. HEIC) still shows a non-empty type facet:
    // the safe detected extension rather than an empty string.
    renderPanel(openFor('none', { mime: null, ext: '.heic', label: 'image' }));
    expect(screen.getByTestId('preview-mime').textContent).toBe('.heic');
  });
});
