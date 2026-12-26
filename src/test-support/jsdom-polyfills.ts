// jsdom polyfills for the component tests.
//
// jsdom does not implement `ResizeObserver`, but `react-resizable-panels` (which
// backs the shared `ListDetailFrame`) constructs `new ResizeObserver(...)` at
// mount — so any test that renders a list-detail surface throws `n is not a
// constructor` without this shim. The polyfill is a no-op observer: the tests
// assert on rendered roles / data hooks, not on measured sizes, so an observer
// that never fires is sufficient to let the component mount.
//
// Importing this module installs the polyfill as a side effect. Component tests
// that render a `ListDetailFrame` import it at the top of the file.

class NoopResizeObserver implements ResizeObserver {
  observe(): void {
    // no-op: tests do not depend on resize callbacks
  }
  unobserve(): void {
    // no-op
  }
  disconnect(): void {
    // no-op
  }
}

const globalWithObserver = globalThis as typeof globalThis & {
  ResizeObserver?: typeof ResizeObserver;
};

if (globalWithObserver.ResizeObserver === undefined) {
  globalWithObserver.ResizeObserver = NoopResizeObserver;
}

// Radix popup primitives (DropdownMenu, Select, …) drive their open/focus state
// through Pointer Events + pointer capture + scrollIntoView, none of which jsdom
// implements. Without these shims a Radix menu never opens under a component test
// (the trigger's pointerdown throws or is ignored). They are no-op / minimal
// stand-ins: the tests assert on the resulting DOM (menu items, invoked actions),
// not on real pointer capture or scrolling, so a shim that satisfies the calls is
// enough. Installed only if missing so a fuller environment is never clobbered.
const elementProto = globalThis.Element?.prototype as
  | (Element & {
      hasPointerCapture?: (pointerId: number) => boolean;
      setPointerCapture?: (pointerId: number) => void;
      releasePointerCapture?: (pointerId: number) => void;
      scrollIntoView?: () => void;
    })
  | undefined;

if (elementProto !== undefined) {
  if (typeof elementProto.hasPointerCapture !== 'function') {
    elementProto.hasPointerCapture = (): boolean => false;
  }
  if (typeof elementProto.setPointerCapture !== 'function') {
    elementProto.setPointerCapture = (): void => {};
  }
  if (typeof elementProto.releasePointerCapture !== 'function') {
    elementProto.releasePointerCapture = (): void => {};
  }
  if (typeof elementProto.scrollIntoView !== 'function') {
    elementProto.scrollIntoView = (): void => {};
  }
}

// jsdom has no PointerEvent constructor; alias it to MouseEvent (with the
// pointer-specific fields Radix reads) so `fireEvent.pointerDown` dispatches a
// usable event. Typed through `unknown` so the shim does not have to satisfy the
// full lib.dom PointerEvent surface.
const globalWithPointer = globalThis as { PointerEvent?: unknown };
if (globalWithPointer.PointerEvent === undefined && typeof MouseEvent === 'function') {
  class PointerEventPolyfill extends MouseEvent {
    readonly pointerId: number;
    readonly pointerType: string;
    constructor(type: string, params: (MouseEventInit & { pointerType?: string }) | undefined) {
      super(type, params);
      this.pointerId = 1;
      this.pointerType = params?.pointerType ?? 'mouse';
    }
  }
  globalWithPointer.PointerEvent = PointerEventPolyfill;
}
