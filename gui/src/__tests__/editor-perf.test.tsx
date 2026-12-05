/**
 * Editor per-keystroke store-sync performance invariants.
 *
 * Two categories of tests:
 *
 * 1. Deterministic spy-based invariant tests — always run.
 *    Verify that Editor.tsx's updateListener does NOT call store.updateFileContent
 *    or bridge.updateSource per keystroke; only the 300ms-debounced path does.
 *
 * 2. Wall-clock latency guard — runs only under REIFY_GUI_PERF=1.
 *    Feeds 100 keystrokes into a 10k-line document and asserts the median
 *    per-keystroke dispatch time stays under MEDIAN_BUDGET_MS. An absolute
 *    wall-clock bound in the shared merge gate reds unrelated branches
 *    whenever the host is loaded, so it is opt-in. The median is used because
 *    it is robust to tail spikes. A sensitivity test injects a
 *    INJECTED_REGRESSION_MS-per-keystroke regression and asserts the budget
 *    catches it, so the budget cannot drift above the regression it promises
 *    to detect.
 *
 *    Run it on its own, so it is serialized:
 *      REIFY_GUI_PERF=1 scripts/gui-test.sh --no-typecheck -- src/__tests__/editor-perf.test.tsx
 *
 * Reuses the @tauri-apps mocking pattern, setupStore helpers, and getEditorView
 * from Editor.test.tsx.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen } from '@solidjs/testing-library';
import { EditorView } from '@codemirror/view';
import { StateEffect, type Extension } from '@codemirror/state';
import { createEditorStore } from '../stores/editorStore';
import * as bridge from '../bridge';
import type { FileData } from '../types';
import { median, formatPerfSamples } from './test-utils';

// Mock Tauri API modules before importing Editor (same pattern as Editor.test.tsx)
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(),
}));

import { Editor, EDITOR_DEBOUNCE_MS } from '../editor/Editor';

// 10k-line synthetic document (~90KB).  All lines are comments so the
// reify-language parser's lex cost is predictable and small.
const LARGE_DOC = Array.from({ length: 10_000 }, (_, i) => `// line ${i + 1}`).join('\n');
const LARGE_FILE: FileData = {
  path: '/project/src/large.ri',
  content: LARGE_DOC,
};

/** Create an editorStore pre-loaded with the 10k-line file. */
function setupLargeStore() {
  const store = createEditorStore();
  store.openFile(LARGE_FILE);
  return store;
}

/** Extract the CM6 EditorView from the rendered container. */
function getEditorView(container: HTMLElement): EditorView {
  const cmEditor = container.querySelector('.cm-editor')!;
  return EditorView.findFromDOM(cmEditor as HTMLElement)!;
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

// ─── Per-keystroke store-sync invariants ──────────────────────────────────
describe('Editor per-keystroke invariants', () => {
  it('store.updateFileContent is never called during 100 keystrokes (invariant guard)', () => {
    const store = setupLargeStore();
    // Spy on store.updateFileContent — Editor.tsx updateListener must never invoke it
    const updateFileContentSpy = vi.spyOn(store, 'updateFileContent');
    // Mock bridge.updateSource to prevent invoke() failures when the debounce timer fires
    vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Dispatch 100 single-character insertions under fake timers
    for (let i = 0; i < 100; i++) {
      view.dispatch({ changes: { from: 0, insert: 'x' } });
    }

    // Not called synchronously per keystroke
    expect(updateFileContentSpy).not.toHaveBeenCalled();

    // Not called even after the 300ms debounce fires — bridge.updateSource is the
    // debounced call, not store.updateFileContent
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    expect(updateFileContentSpy).not.toHaveBeenCalled();
  });

  // bridge.updateSource must be debounced, not per-keystroke
  it('bridge.updateSource not called per-keystroke — coalesces to exactly one call after 300ms', () => {
    const store = setupLargeStore();
    const updateSourceSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // 100 rapid keystrokes under fake timers
    for (let i = 0; i < 100; i++) {
      view.dispatch({ changes: { from: 0, insert: 'x' } });
    }

    // (a) No synchronous serialization per keystroke — zero calls so far
    expect(updateSourceSpy).not.toHaveBeenCalled();

    // (b) All 100 keystrokes coalesce into exactly one debounced call after 300ms
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    expect(updateSourceSpy).toHaveBeenCalledTimes(1);
    expect(updateSourceSpy).toHaveBeenCalledWith(LARGE_FILE.path, expect.any(String));
  });
});

// ─── Wall-clock latency guard (REIFY_GUI_PERF=1) ──────────────────────────
const GUI_PERF_MODE = process.env.REIFY_GUI_PERF === '1';
const MEDIAN_BUDGET_MS = 10;
const INJECTED_REGRESSION_MS = 10;

/**
 * The file-level beforeEach installs fake timers, which freeze
 * performance.now().  Timing helpers called under them would record all-zero
 * samples (a vacuous pass) or, for a busy-wait, spin forever past any
 * testTimeout, so they refuse to run instead.
 */
function requireRealTimers(caller: string): void {
  if (vi.isFakeTimers()) {
    throw new Error(`${caller}: needs real timers (performance.now is faked)`);
  }
}

/**
 * Wall-clock cost of 100 single-character insertions into the 10k-line editor,
 * one sample per keystroke.  `extensions` are appended to the live editor
 * before timing starts, so a test can inject extra per-keystroke work.
 */
function timeKeystrokes(extensions: Extension[] = []): number[] {
  requireRealTimers('timeKeystrokes');
  const store = setupLargeStore();
  // Prevent bridge.updateSource from calling invoke (mock returns undefined → would fail)
  vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

  const { unmount } = render(() => <Editor store={store} />);
  const view = getEditorView(screen.getByTestId('editor-container'));
  view.dispatch({ effects: StateEffect.appendConfig.of(extensions) });

  const perKeystroke: number[] = [];
  try {
    for (let i = 0; i < 100; i++) {
      const t0 = performance.now();
      view.dispatch({ changes: { from: 0, insert: 'x' } });
      perKeystroke.push(performance.now() - t0);
    }
  } finally {
    // Unmount in a finally block so the 300ms debounce timer is always
    // cancelled via Editor.tsx's onCleanup → clearTimeout(debounceTimer),
    // even if an unexpected error is thrown inside the loop.
    unmount();
  }
  return perKeystroke;
}

function busyWaitMs(ms: number): void {
  requireRealTimers('busyWaitMs');
  const start = performance.now();
  while (performance.now() - start < ms) {
    // spin: forces at least `ms` of wall time
  }
}

describe.runIf(GUI_PERF_MODE)('Editor wall-clock latency (REIFY_GUI_PERF=1)', () => {
  beforeEach(() => {
    // Real timers so performance.now() measures genuine wall-clock time
    vi.useRealTimers();
  });

  it(`median per-keystroke dispatch on a 10k-line doc stays under ${MEDIAN_BUDGET_MS}ms`, () => {
    const samples = timeKeystrokes();
    // The second argument surfaces median, min, max, and the full sample list
    // in the Vitest failure message so CI triage does not require a local re-run.
    expect(median(samples), formatPerfSamples(samples)).toBeLessThan(MEDIAN_BUDGET_MS);
  });

  it(`an injected ${INJECTED_REGRESSION_MS}ms-per-keystroke regression breaches the median budget`, () => {
    const samples = timeKeystrokes([
      EditorView.updateListener.of(update => {
        if (update.docChanged) busyWaitMs(INJECTED_REGRESSION_MS);
      }),
    ]);
    expect(median(samples), formatPerfSamples(samples)).toBeGreaterThanOrEqual(MEDIAN_BUDGET_MS);
  });
});

// ─── Combined store-sync integration under load ───────────────────────────
describe('Editor store sync under load', () => {
  it('200 keystrokes: updateFileContent=0, markDirty=200, updateSource=0 sync then 1 after debounce', () => {
    const store = setupLargeStore();

    const updateFileContentSpy = vi.spyOn(store, 'updateFileContent');
    const markDirtySpy = vi.spyOn(store, 'markDirty');
    const updateSourceSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    for (let i = 0; i < 200; i++) {
      view.dispatch({ changes: { from: 0, insert: 'x' } });
    }

    // (a) store.updateFileContent: 0 calls
    //     Editor.tsx updateListener never calls store.updateFileContent —
    //     it only calls store.markDirty synchronously then defers the rest
    expect(updateFileContentSpy).not.toHaveBeenCalled();

    // (b) store.markDirty: exactly 200 calls — once per keystroke
    //     Editor.tsx unconditionally calls markDirty on every docChanged update.
    //     Idempotency is enforced inside markDirty via the includes-guard
    //     (no extra setState when path is already dirty).
    expect(markDirtySpy).toHaveBeenCalledTimes(200);

    // (c) bridge.updateSource: 0 calls synchronously (behind 300ms debounce)
    expect(updateSourceSpy).not.toHaveBeenCalled();

    // (d) After the 300ms debounce fires: exactly 1 call (all 200 keystrokes coalesced)
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    expect(updateSourceSpy).toHaveBeenCalledTimes(1);
  });
});
