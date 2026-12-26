// Dropping files on a part of the window.
//
// The system tells the whole window of a drag, and the core takes the files: it gives
// the window their numbers and names, and where they fell. A zone takes what is over it
// and over no other zone inside it, nor over something that covers it, such as a dialog.

import { getCurrentWebview } from '@tauri-apps/api/webview';
import { useEffect, useRef, useState, type RefObject } from 'react';

import type { ChosenFileDto } from '../bindings';
import { events } from '../bindings';

const ZONE = 'data-drop-zone';

// The zone at a place of the window. The place comes in physical pixels.
function zoneAt({ x, y }: { readonly x: number; readonly y: number }): Element | null {
  const ratio = window.devicePixelRatio || 1;
  return document.elementFromPoint(x / ratio, y / ratio)?.closest(`[${ZONE}]`) ?? null;
}

interface DropZone<T extends HTMLElement> {
  // The attributes of the element that is the zone.
  readonly zone: {
    readonly ref: RefObject<T | null>;
    readonly [ZONE]: true;
    readonly 'data-dragging': boolean;
  };
  // Whether files are held over it.
  readonly dragging: boolean;
}

// `onDrop` gets the files that are dropped on the zone. One that `isDisabled` takes none,
// and leaves none to the zone around it either: a drop is no input of the page, so the
// page being disabled does not stop it.
export function useDropZone<T extends HTMLElement>(
  onDrop: (files: ChosenFileDto[]) => void,
  isDisabled = false,
): DropZone<T> {
  const ref = useRef<T | null>(null);
  const [dragging, setDragging] = useState(false);

  useEffect(() => {
    if (isDisabled) {
      setDragging(false);
      return;
    }
    let isStopped = false;
    const isMine = (position: { x: number; y: number }): boolean =>
      !isStopped && ref.current !== null && zoneAt(position) === ref.current;
    const listening = [
      getCurrentWebview().onDragDropEvent(({ payload }) => {
        const isHeld = payload.type === 'enter' || payload.type === 'over';
        setDragging(isHeld && isMine(payload.position));
      }),
      events.filesDropped.listen(({ payload }) => {
        if (payload.files.length > 0 && isMine(payload)) onDrop(payload.files);
      }),
    ];
    return () => {
      isStopped = true;
      for (const one of listening) void one.then((stop) => stop());
    };
  }, [onDrop, isDisabled]);

  return { zone: { ref, [ZONE]: true, 'data-dragging': dragging }, dragging };
}
