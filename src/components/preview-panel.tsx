// The preview of one open file.
//
// The core opened it: fetched and decrypted it, compared it with the hash in the
// record, and told its type from the first bytes. This component mounts ONE renderer
// for the `render` it was given and points it at the file's `stream://` URL. The
// webview never holds the bytes and never guesses the type: both come from the core,
// so the renderer and the extension of a saved file can never disagree.
//
// Hardening (the security core of the preview):
//   - Document types (html/text/json/csv) render in an `<iframe>` whose
//     `sandbox` carries NONE of allow-scripts / allow-same-origin /
//     allow-top-navigation / allow-popups / allow-forms / allow-modals /
//     allow-downloads — an opaque origin with scripts inert. The strict response
//     CSP and the locked-down Content-Type both ride on the `stream://` response
//     from the core, so untrusted markup is inert beyond the sandbox attribute
//     too. Bytes flow ONLY through `stream://` (never injected into `srcDoc`),
//     so the document can reference no other handle.
//   - PDFs render through PDF.js with scripting, auto-fetch, streaming, XFA, and
//     the annotation layer all disabled, to a canvas only — no viewer chrome, no
//     link service, no scripting manager. The worker is a locally bundled asset
//     (never a CDN), served same-origin under `worker-src 'self'`.
//   - An SVG is shown by an `<img>`: a document that is an image runs no script and
//     loads nothing, not even in ways that no content policy governs.
//   - Images and audio/video use native elements pointed at the stream URL; the handler's HTTP range support gives media seeking.
//   - A file with no inline renderer (`render === 'none'`) or of a denylisted type
//     (an executable / unrecognised shape) is not shown at all, only offered for
//     saving, and the core asks before it saves a denylisted one. The same for one that
//     is too large to be held as a whole (`render === 'too_large'`).

import { CircleCheck, X } from 'lucide-react';
import { useEffect, useRef, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { PdfPreview } from './pdf-preview';
import { Button } from './ui/button';
import type { OpenedItemDto_Serialize, PreviewRenderDto } from '../bindings';
import { streamUrl } from '../lib/stream-url';

// The exact `sandbox` token set for the document iframe. Deliberately omits
// every capability — most importantly `allow-scripts` and `allow-same-origin` —
// so the framed document is an opaque origin with scripts inert. `''` (the empty
// string) is the maximally-restrictive sandbox; we still spell the intent out in
// one named constant so a future edit cannot quietly widen it, and tests assert
// against it.
const DOCUMENT_SANDBOX = '';

// Which `render` kinds are framed documents (served to the sandboxed iframe).
function isDocumentRender(render: PreviewRenderDto): boolean {
  return render === 'html' || render === 'text' || render === 'json' || render === 'csv';
}

// Image preview: a letterboxed `<img>` pointed at the stream URL. The
// natural aspect ratio is preserved (`object-contain` + auto sizing) and the
// image is bounded so a portrait picture does not push the surrounding layout
// around.
function ImagePreview({
  token,
  alt,
}: {
  readonly token: string;
  readonly alt: string;
}): ReactElement {
  return (
    <img
      src={streamUrl(token)}
      alt={alt}
      data-testid="preview-image"
      className="block h-auto max-h-[70vh] w-auto max-w-full self-start bg-white object-contain"
    />
  );
}

// Sandboxed document preview (html / text / json / csv). The `<iframe>`
// loads the bytes via `src={stream://…}` — never `srcDoc` — so nothing flows
// through JS, and the maximally-restrictive `sandbox` plus the response CSP from
// the core keep the document fully inert.
//
// A document is shown on white in either theme, as paper: it was written for a page of
// its own, and one that sets no background would be black text on a dark panel.
function DocumentPreview({
  token,
  render,
  title,
}: {
  readonly token: string;
  readonly render: PreviewRenderDto;
  readonly title: string;
}): ReactElement {
  return (
    <iframe
      src={streamUrl(token)}
      title={title}
      sandbox={DOCUMENT_SANDBOX}
      data-testid="preview-iframe"
      data-preview-type={render}
      className="block h-[480px] w-full bg-white [color-scheme:light]"
      style={{ border: 0 }}
    />
  );
}

// Native audio preview. The handler's Range support drives the seek bar without
// buffering the whole file (`preload="metadata"`).
function AudioPreview({
  token,
  ariaLabel,
}: {
  readonly token: string;
  readonly ariaLabel: string;
}): ReactElement {
  return (
    <audio
      src={streamUrl(token)}
      controls
      preload="metadata"
      aria-label={ariaLabel}
      data-testid="preview-audio"
      className="block w-full max-w-full self-start"
    />
  );
}

// Native video preview. Same Range-backed seeking; letterboxed to preserve the
// aspect ratio inside the detail pane.
function VideoPreview({
  token,
  ariaLabel,
}: {
  readonly token: string;
  readonly ariaLabel: string;
}): ReactElement {
  return (
    <video
      src={streamUrl(token)}
      controls
      preload="metadata"
      playsInline
      aria-label={ariaLabel}
      data-testid="preview-video"
      className="block h-auto max-h-[70vh] w-auto max-w-full self-start object-contain"
    />
  );
}

// The body of a file that is open and is not shown: its type has no renderer here, or
// is one that must not be shown. It can still be saved.
function PreviewUnavailable({
  ext,
  isDenylisted,
}: {
  readonly ext: string;
  readonly isDenylisted: boolean;
}): ReactElement {
  const t = useTranslations('preview');
  return (
    <div
      role="status"
      aria-live="polite"
      data-testid="preview-unavailable"
      data-denylisted={isDenylisted ? 'true' : 'false'}
      className="flex flex-col gap-2"
    >
      <p className="text-sm font-medium text-foreground">{t('unavailablePrimary', { ext })}</p>
      {isDenylisted ? (
        <p className="text-xs text-muted-foreground" data-testid="preview-unavailable-advisory">
          {t('unsafeAdvisory')}
        </p>
      ) : null}
    </div>
  );
}

// The one renderer the core's `render` selects.
function PreviewBody({ open }: { readonly open: OpenedItemDto_Serialize }): ReactElement {
  const t = useTranslations('preview');
  const { render, token, ext, is_denylisted: isDenylisted } = open;

  if (render === 'too_large' && !isDenylisted) {
    return (
      <p
        role="status"
        aria-live="polite"
        data-testid="preview-too-large"
        className="text-sm font-medium text-foreground"
      >
        {t('tooLarge')}
      </p>
    );
  }
  if (render === 'none' || render === 'too_large' || isDenylisted) {
    return <PreviewUnavailable ext={ext} isDenylisted={isDenylisted} />;
  }

  switch (render) {
    case 'raster':
    case 'svg':
      return <ImagePreview token={token} alt={t('imageAlt')} />;
    case 'html':
    case 'text':
    case 'json':
    case 'csv':
      return <DocumentPreview token={token} render={render} title={t('documentTitle')} />;
    case 'pdf':
      return <PdfPreview key={token} token={token} />;
    case 'audio':
      return <AudioPreview token={token} ariaLabel={t('audioAria')} />;
    case 'video':
      return <VideoPreview token={token} ariaLabel={t('videoAria')} />;
    default: {
      const _exhaustive: never = render;
      return _exhaustive;
    }
  }
}

export interface PreviewPanelProps {
  readonly open: OpenedItemDto_Serialize;
  readonly onClose: () => void;
}

export function PreviewPanel({ open, onClose }: PreviewPanelProps): ReactElement {
  const t = useTranslations('preview');
  const tVerify = useTranslations('verify');
  const render = open.render;

  // The type facet shown beside the human label: the core's detected MIME, or —
  // when a format has no stable MIME — the safe detected extension, which is
  // always present (never blank). The raw identifier is shown verbatim (no
  // translation): a MIME/extension is a stable technical token, not UI copy.
  const typeFacet = open.mime ?? open.ext;
  const sectionRef = useRef<HTMLElement | null>(null);

  // Bring the preview into view when it opens. The detail pane can be long (the
  // hashes, storage, encryption, and signatures sit above the file item), so an
  // inline preview would otherwise mount below the fold and force a manual scroll
  // to see it. Scrolling the panel to the top of the pane on open puts the opened
  // content where the user is already looking; a reduced-motion preference drops
  // the smooth animation.
  useEffect(() => {
    const el = sectionRef.current;
    if (el === null) return;
    const reduceMotion =
      typeof window !== 'undefined' &&
      window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true;
    el.scrollIntoView?.({ behavior: reduceMotion ? 'auto' : 'smooth', block: 'start' });
  }, []);

  return (
    <section
      ref={sectionRef}
      role="region"
      aria-label={t('regionAria')}
      data-testid="preview-panel"
      data-render={render}
      data-document={isDocumentRender(render) ? 'true' : 'false'}
      className="flex flex-col gap-3 border-t border-border/60 pt-3"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-baseline gap-2">
          <p className="text-xs uppercase tracking-wide text-muted-foreground">
            {t('label', { label: open.label })}
          </p>
          <span
            data-testid="preview-mime"
            title={typeFacet}
            className="truncate font-mono text-xs text-muted-foreground/80"
          >
            {typeFacet}
          </span>
        </div>
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={onClose}
          data-testid="preview-close"
          aria-label={t('closeAria')}
          className="shrink-0 text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
        >
          <X size={16} aria-hidden="true" />
        </Button>
      </div>
      {/* The core opens nothing it has not compared with every hash of the record. */}
      <p
        data-testid="preview-matches"
        className="flex items-center gap-1.5 text-sm text-success-text"
      >
        <CircleCheck size={14} aria-hidden="true" className="shrink-0" />
        {tVerify('contentState', { state: 'matches' })}
      </p>
      <PreviewBody open={open} />
    </section>
  );
}
