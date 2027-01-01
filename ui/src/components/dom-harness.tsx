// Shared DOM harness for bun component tests (happy-dom + React 19 act).
//
// Modules under test must be imported AFTER installDom(): Radix and
// React read DOM globals at module load. Tests therefore use dynamic
// `await import(...)` inside each case, never top-level imports of
// components (type-only imports are fine — they erase).
import { Window } from "happy-dom";
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";

const KEEP = new Set([
  "window", "self", "top", "parent", "globalThis", "document", "navigator",
  "location", "fetch", "Response", "Request", "Headers", "URL",
  "URLSearchParams", "AbortController", "AbortSignal", "TextEncoder",
  "TextDecoder", "Blob", "FormData", "setTimeout", "clearTimeout",
  "setInterval", "clearInterval", "queueMicrotask", "structuredClone",
  "performance", "crypto", "MessageChannel", "MessagePort", "console",
  "process", "addEventListener", "removeEventListener",
  "Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError",
  "URIError", "EvalError", "AggregateError",
]);

let win: Window | null = null;
let saved: Map<string, PropertyDescriptor | undefined> | null = null;

export interface Mounted {
  container: HTMLElement;
  root: Root;
}

export function installDom(): void {
  win = new Window({ url: "http://localhost/" });
  saved = new Map();
  const g = globalThis as unknown as Record<string, unknown>;
  const w = win as unknown as Record<string, unknown>;
  const set = (key: string, value: unknown) => {
    if (saved === null || saved.has(key)) return;
    saved.set(key, Object.getOwnPropertyDescriptor(g, key));
    try {
      Object.defineProperty(g, key, { value, writable: true, configurable: true, enumerable: true });
    } catch {
      try { g[key] = value; } catch { /* read-only global: leave it */ }
    }
  };
  set("window", win);
  set("document", w.document);
  set("navigator", w.navigator);
  for (const key of Object.getOwnPropertyNames(win)) {
    if (KEEP.has(key)) continue;
    const d = Object.getOwnPropertyDescriptor(win, key);
    if (!d || d.get || d.set) continue;
    if (d.value === undefined) continue;
    set(key, d.value);
  }
  set("IS_REACT_ACT_ENVIRONMENT", true);
  // happy-dom animations never finish; Animate UI presence layers
  // await `animation.finished`, which then rejects on unmount with
  // AbortError noise between tests. Stub `animate()` to an already-
  // finished animation (what a completed browser animation looks like
  // to the presence layer).
  const fakeAnimate = () => ({
    finished: Promise.resolve(),
    cancel: () => {},
    finish: () => {},
    playState: "finished",
    currentTime: 0,
    startTime: 0,
  });
  for (
    let proto: object | null = Object.getPrototypeOf(win.document.createElement("div"));
    proto !== null;
    proto = Object.getPrototypeOf(proto)
  ) {
    const holder = proto as Record<string, unknown>;
    if (typeof holder.animate === "function") holder.animate = fakeAnimate;
  }
}

export function uninstallDom(): void {
  const g = globalThis as unknown as Record<string, unknown>;
  if (saved !== null) {
    for (const [key, d] of saved) {
      try { if (d) Object.defineProperty(g, key, d); else delete g[key]; } catch { /* best effort restore */ }
    }
  }
  saved = null;
  win?.close();
  win = null;
}

/** Create a fresh container + root attached to the happy-dom body. */
export function mount(): Mounted {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  return { container, root };
}

/** Render (or re-render) inside act so effects settle synchronously. */
export async function render(mounted: Mounted, element: ReactElement): Promise<void> {
  await act(async () => {
    mounted.root.render(element);
  });
}

export function unmount(mounted: Mounted): void {
  act(() => { mounted.root.unmount(); });
  mounted.container.remove();
}

export { act };
