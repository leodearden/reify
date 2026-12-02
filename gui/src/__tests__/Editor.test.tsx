import { describe, it, expect, vi, beforeEach, afterEach, onTestFinished } from 'vitest';
import { deferred } from './test-utils';
import { render, screen } from '@solidjs/testing-library';
import { createSignal } from 'solid-js';
import { EditorView, keymap } from '@codemirror/view';
import { undo } from '@codemirror/commands';
import { foldAll, unfoldAll, foldedRanges } from '@codemirror/language';
import { diagnosticCount, forEachDiagnostic } from '@codemirror/lint';
import type { DiagnosticInfo } from '../types';
import { createEditorStore } from '../stores/editorStore';
import * as bridge from '../bridge';
import type { FileData, SourceLocation } from '../types';
import { EXTERNALLY_CHANGED_SAVE_BLOCKED_MSG } from '../editor/messages';

// Mock Tauri API modules before importing Editor
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(),
}));

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { Editor, EDITOR_DEBOUNCE_MS } from '../editor/Editor';

const mockListen = vi.mocked(listen);
const mockInvoke = vi.mocked(invoke);

const file1: FileData = { path: '/project/src/bracket.ri', content: 'structure Bracket {\n  param width = 80mm\n}' };
const file2: FileData = { path: '/project/src/mount.ri', content: 'structure Mount {}' };
const file3: FileData = { path: '/project/src/plate.ri', content: 'structure Plate {}' };

// A path with a space reaches the editor under TWO spellings: pathToUri leaves
// the store path decoded, while every URI the backend mints comes back
// percent-encoded from the `url` crate. They must resolve to ONE version
// counter — an ASCII-only fixture cannot tell the two apart.
const SPACED_PATH = '/project/src/hello world.ri';
const SPACED_URI = 'file:///project/src/hello world.ri';
const SPACED_URI_ENCODED = 'file:///project/src/hello%20world.ri';
const fileSpaced: FileData = { path: SPACED_PATH, content: 'structure Hello {}' };

beforeEach(() => {
  vi.clearAllMocks();
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

function setupStore(files: FileData[] = [file1]) {
  const store = createEditorStore();
  for (const f of files) store.openFile(f);
  return store;
}

/** Capture the Tauri diagnostics event handler so we can fire events manually. */
function setupListenCapture() {
  let diagnosticsHandler: ((event: { payload: any }) => void) | undefined;
  mockListen.mockImplementation(async (_event: any, handler: any) => {
    diagnosticsHandler = handler;
    return vi.fn(); // unlisten
  });
  return () => diagnosticsHandler;
}

describe('Editor mounting', () => {
  it('renders container div with data-testid', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    expect(screen.getByTestId('editor-container')).toBeTruthy();
  });

  it('container has a .cm-editor child (CM6 mounted)', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const cmEditor = container.querySelector('.cm-editor');
    expect(cmEditor).not.toBeNull();
  });

  it('editor contains active file content', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const cmContent = container.querySelector('.cm-content');
    expect(cmContent).not.toBeNull();
    expect(cmContent!.textContent).toContain('structure Bracket');
  });
});

/** Get the CM6 EditorView instance from the rendered container. */
function getEditorView(container: HTMLElement): EditorView {
  const cmEditor = container.querySelector('.cm-editor')!;
  return EditorView.findFromDOM(cmEditor as HTMLElement)!;
}

describe('Editor doc change handling', () => {
  it('editing marks file as dirty immediately', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Insert text via CM6 dispatch
    view.dispatch({ changes: { from: 0, insert: '// comment\n' } });

    expect(store.state.dirtyFiles).toContain(file1.path);
  });

  it('calls bridge.updateSource at EDITOR_DEBOUNCE_MS boundary — not before, yes after', () => {
    const store = setupStore();
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    view.dispatch({ changes: { from: 0, insert: '// comment\n' } });

    // Not called immediately
    expect(updateSpy).not.toHaveBeenCalled();

    // Must NOT fire 1ms before the boundary
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS - 1);
    expect(updateSpy).not.toHaveBeenCalled();

    // Must fire exactly at the EDITOR_DEBOUNCE_MS boundary
    vi.advanceTimersByTime(1);
    expect(updateSpy).toHaveBeenCalledWith(file1.path, expect.stringContaining('// comment'));
  });

  it('rapid edits collapse into a single updateSource call', () => {
    const store = setupStore();
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Three rapid edits
    view.dispatch({ changes: { from: 0, insert: 'a' } });
    vi.advanceTimersByTime(100);
    view.dispatch({ changes: { from: 1, insert: 'b' } });
    vi.advanceTimersByTime(100);
    view.dispatch({ changes: { from: 2, insert: 'c' } });

    // Not yet
    expect(updateSpy).not.toHaveBeenCalled();

    // 300ms after last edit
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    expect(updateSpy).toHaveBeenCalledTimes(1);
  });

  it('doc change with null activeFile does not call markDirty or updateSource', () => {
    // setupStore([]) leaves activeFile as null — validates the `if (path)` guard at Editor.tsx:139
    const store = setupStore([]);
    const markDirtySpy = vi.spyOn(store, 'markDirty');
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Dispatch a doc change — the EditorView has an empty doc but accepts dispatches
    view.dispatch({ changes: { from: 0, insert: 'x' } });

    // markDirty must not be called immediately (no activeFile to mark)
    expect(markDirtySpy).not.toHaveBeenCalled();

    // Advance past the debounce timer — updateSource must also not be called
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    expect(updateSpy).not.toHaveBeenCalled();
  });

  it('doc change with activeFile transitioning to null before debounce fires does not call updateSource', () => {
    // Start with one open file so activeFile is set
    const store = setupStore([file1]);
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Dispatch a doc change — starts the 300ms debounce timer
    view.dispatch({ changes: { from: 0, insert: 'x' } });

    // Mid-session: close the only file, setting activeFile back to null
    store.closeFile(file1.path);

    // When closeFile sets activeFile to null, the createEffect (Editor.tsx:218) fires and clears the debounce timer, preventing the updateSource call.
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    expect(updateSpy).not.toHaveBeenCalled();
  });

  // The backend refuses an edit for a file that is not the session's entry
  // (task 10939). Typing in such a tab must stay quiet: one toast per keystroke
  // would bury the editor. Re-evaluate is where the refusal is shown.
  it('a typing sync the backend refuses for a non-entry tab raises no toast', async () => {
    const store = setupStore();
    const onError = vi.fn();
    const refusal = `${file1.path} is not the entry file of the open design (/project/main.ri); only edits to the entry file are evaluated`;
    // A clean LSP start, so the only thing that could reach onError is the sync.
    mockInvoke.mockImplementation(async (_cmd: string, args: any) =>
      args?.method === 'initialize' ? JSON.stringify({ capabilities: {} }) : (undefined as any),
    );
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockRejectedValue(refusal);
    const consoleSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    onTestFinished(() => {
      mockInvoke.mockReset();
      consoleSpy.mockRestore();
    });
    render(() => <Editor store={store} onError={onError} />);
    const view = getEditorView(screen.getByTestId('editor-container'));

    view.dispatch({ changes: { from: 0, insert: 'x' } });
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);

    expect(updateSpy).toHaveBeenCalledTimes(1);
    expect(updateSpy).toHaveBeenCalledWith(file1.path, expect.any(String));
    await vi.waitFor(() => {
      expect(consoleSpy).toHaveBeenCalledWith(expect.any(String), refusal);
    });
    expect(onError).not.toHaveBeenCalled();
  });
});

describe('Editor save (Ctrl+S)', () => {
  it('save calls bridge.saveFile with active file path', () => {
    const store = setupStore();
    store.markDirty(file1.path);
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Simulate Ctrl+S by dispatching the key through CM6
    // Use the CM6 keymap dispatch by pressing Ctrl-s
    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    expect(saveSpy).toHaveBeenCalledWith(file1.path, file1.content);
  });

  it('save aborts without calling saveFile when file is not in store', () => {
    const store = setupStore([file1]);
    // Set activeFile to a path that is NOT in openFiles
    store.setActiveFile('/project/src/missing.ri');
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    const cleanSpy = vi.spyOn(store, 'markClean');
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Simulate Ctrl+S
    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // saveFile should NOT be called — the file isn't in the store
    expect(saveSpy).not.toHaveBeenCalled();
    // markClean should also NOT be called
    expect(cleanSpy).not.toHaveBeenCalled();
  });

  it('save clears dirty flag', async () => {
    const store = setupStore();
    store.markDirty(file1.path);
    vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    expect(store.state.dirtyFiles).toContain(file1.path);

    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // markClean now runs after the saveFile promise resolves
    await vi.waitFor(() => {
      expect(store.state.dirtyFiles).not.toContain(file1.path);
    });
  });

  it('Ctrl+S saves the live buffer content, not the stale store snapshot', () => {
    // Uses the anti-loop invariant: typing changes the view doc but NOT the store snapshot.
    // Ctrl+S must read the live CodeMirror doc, not the stale store content.
    const fileA: FileData = { path: '/a.ri', content: 'INITIAL' };
    const store = setupStore([fileA]);
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Type 'X' at position 0 — view.doc becomes 'XINITIAL'
    // but the store snapshot stays 'INITIAL' (anti-loop invariant: updateListener
    // calls markDirty + debounced updateSource, never updateFileContent).
    view.dispatch({ changes: { from: 0, insert: 'X' } });

    // DO NOT advance fake timers — debounced updateSource must not fire.
    // Confirm the divergence: live doc differs from store snapshot.
    expect(view.state.doc.toString()).toBe('XINITIAL');
    const storeFile = store.state.openFiles.find((f) => f.path === fileA.path);
    expect(storeFile!.content).toBe('INITIAL'); // store unchanged

    // Dispatch Ctrl+S on the CM contentDOM
    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // Assert live buffer content was saved, NOT the stale store snapshot
    expect(saveSpy).toHaveBeenCalledWith(fileA.path, 'XINITIAL');
  });
});

describe('Editor liveContentRef prop', () => {
  it('liveContentRef receives a getter that returns the live CM view document', () => {
    // When App passes liveContentRef, Editor should call it in onMount with a
    // getter () => view.state.doc.toString() | null so App can read the live
    // buffer at save/re-evaluate time without per-keystroke store writes.
    const fileA: FileData = { path: '/a.ri', content: 'INITIAL' };
    const store = setupStore([fileA]);
    vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    let captured: (() => string | null) | undefined;
    render(() => (
      <Editor
        store={store}
        liveContentRef={(getter) => {
          captured = getter;
        }}
      />
    ));
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // After mount, the getter must be wired and return the initial doc
    expect(captured).toBeDefined();
    expect(captured!()).toBe('INITIAL');

    // Type 'X' at position 0 — view.doc becomes 'XINITIAL', store stays 'INITIAL'
    view.dispatch({ changes: { from: 0, insert: 'X' } });

    // Getter must reflect the live doc, not the stale store snapshot
    expect(captured!()).toBe('XINITIAL');
    const storeFile = store.state.openFiles.find((f) => f.path === fileA.path);
    expect(storeFile!.content).toBe('INITIAL'); // confirm store unchanged
  });
});

describe('Editor cursor tracking', () => {
  it('dispatching selection update sets cursor position in store', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Move cursor to offset 25 within the editor document.
    // file1 content: 'structure Bracket {\n  param width = 80mm\n}'
    //  line 1: 'structure Bracket {' (19 chars) + '\n' → line 2 starts at offset 20
    //  offset 25 = pos - line.from + 1 = (25 - 20) + 1 = 6 (1-based column)
    //  The 6th character of line 2 is 'a' in '  param width = 80mm'.
    const offset = 25;
    view.dispatch({ selection: { anchor: offset } });

    expect(store.state.cursorPosition).not.toBeNull();
    expect(store.state.cursorPosition!.line).toBe(2);
    // 1-based column to match the backend convention used by
    // getEntityAtSourceLocation / getContainingDefinition.
    expect(store.state.cursorPosition!.column).toBe(6);
  });
});

describe('Editor active file switching', () => {
  it('changing activeFile updates editor document content', () => {
    // Open both files, explicitly set activeFile to file1
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Initially shows file1 content
    expect(view.state.doc.toString()).toContain('structure Bracket');

    // Switch to file2
    store.setActiveFile(file2.path);

    // Editor should now show file2 content
    const updatedView = getEditorView(container);
    expect(updatedView.state.doc.toString()).toContain('structure Mount');
    expect(updatedView.state.doc.toString()).not.toContain('structure Bracket');
  });

  it('switching back restores original content', () => {
    // Open both files, explicitly set activeFile to file1
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');

    // Initially shows file1 content
    let view = getEditorView(container);
    expect(view.state.doc.toString()).toContain('structure Bracket');

    // Switch to file2
    store.setActiveFile(file2.path);
    view = getEditorView(container);
    expect(view.state.doc.toString()).toContain('structure Mount');

    // Switch back to file1
    store.setActiveFile(file1.path);
    view = getEditorView(container);
    expect(view.state.doc.toString()).toContain('structure Bracket');
    expect(view.state.doc.toString()).not.toContain('structure Mount');
  });
});

// task-5359: switching back to a file whose store content was refreshed while it
// was inactive (debug open_file / reload of an already-open path) must show the
// fresh content — not the stale per-URI cached EditorState — while still
// preserving a dirty buffer's unsaved edits.
describe('switching back to an already-open file refreshed while inactive (task-5359)', () => {
  it('Case 1 (clean refresh): switch-back shows the refreshed store content, not the stale cached buffer', () => {
    const fileA: FileData = { path: '/project/src/refresh_a.ri', content: 'A0' };
    const fileB: FileData = { path: '/project/src/refresh_b.ri', content: 'B0' };
    // Both files already open (switch via the tab bar) so the switch-away does not
    // append a tab — isolating this test to the file-switch cache-vs-refresh policy.
    const store = setupStore([fileA, fileB]);
    store.setActiveFile(fileA.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    expect(getEditorView(container).state.doc.toString()).toBe('A0');

    // Switch away — the file-switch effect caches fileA's EditorState (doc 'A0').
    store.setActiveFile(fileB.path);
    expect(getEditorView(container).state.doc.toString()).toBe('B0');

    // Disk changed under the inactive CLEAN tab (e.g. debug open_file / reload).
    store.updateFileContent(fileA.path, 'A1');

    // Switch back to fileA — the CM view must show the refreshed content, not the
    // stale cached 'A0' buffer.
    store.setActiveFile(fileA.path);
    expect(getEditorView(container).state.doc.toString()).toBe('A1');
  });

  it('Case 2 (dirty preservation): switch-back keeps the unsaved edited buffer, not the store content', () => {
    const fileA: FileData = { path: '/project/src/dirty_a.ri', content: 'A0' };
    const fileB: FileData = { path: '/project/src/dirty_b.ri', content: 'B0' };
    const store = setupStore([fileA, fileB]);
    store.setActiveFile(fileA.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // User edits fileA (marks it dirty); the store's fileA.content stays 'A0'.
    view.dispatch({ changes: { from: 0, insert: 'X' } });
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
    expect(store.state.dirtyFiles).toContain(fileA.path);

    // Switch away and back via the tab bar (both files already open).
    store.setActiveFile(fileB.path);
    store.setActiveFile(fileA.path);

    // The dirty buffer (with the unsaved 'X') must be preserved — NOT rebuilt from
    // the store's clean 'A0' content.
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
  });

  it('Case 3 (dirty + disk diverged while inactive): switch-back keeps the unsaved buffer; the conflict flag surfaces the divergence instead of clobbering', () => {
    const fileA: FileData = { path: '/project/src/conflict_a.ri', content: 'A0' };
    const fileB: FileData = { path: '/project/src/conflict_b.ri', content: 'B0' };
    const store = setupStore([fileA, fileB]);
    store.setActiveFile(fileA.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // User edits fileA → buffer 'XA0' (dirty); the store snapshot stays 'A0'.
    view.dispatch({ changes: { from: 0, insert: 'X' } });
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
    expect(store.state.dirtyFiles).toContain(fileA.path);

    // Switch away — fileA's EditorState (doc 'XA0') is cached while it is inactive.
    store.setActiveFile(fileB.path);

    // A concurrent disk refresh lands 'A1' under the inactive DIRTY tab. markExternallyChanged
    // is exactly what App.onFileChanged / openFile's dirty branch raise for a dirty external
    // change, routing a later save to the conflict prompt; updateFileContent forces the store
    // to the fresh disk content 'A1' so the switch-back must choose between the dirty buffer
    // ('XA0') and diverged store/disk content ('A1') — a genuine three-way divergence.
    store.updateFileContent(fileA.path, 'A1');
    store.markExternallyChanged(fileA.path);
    expect(store.state.externallyChanged).toContain(fileA.path);

    // Switch back — the isDirty guard (Editor.tsx:666) must restore the cached dirty buffer
    // 'XA0' rather than rebuilding from the store's 'A1'. Unsaved edits win over the concurrent
    // disk refresh; the conflict is surfaced by the still-set externallyChanged flag (which the
    // switch-back must not clear), not by silently clobbering the edit.
    store.setActiveFile(fileA.path);
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
    expect(store.state.externallyChanged).toContain(fileA.path);
    expect(store.state.dirtyFiles).toContain(fileA.path);
  });
});

// task-5359 capstone: faithfully mirror the dogfood repro (printer_v01, 2026-07-22/23).
// Reopening an already-open file via the debug bridge (open printer, open a second
// file, reopen printer, disk changes, reopen printer) must keep exactly one printer
// tab AND show the fresh disk content in the active CM view — not a stale first-load
// buffer.  Passes only with BOTH fix A (clean-refresh in the store) and fix B (rebuild
// the EditorState from fresh store content on a clean diverged switch-back).
describe('reopen of an already-open file via the debug bridge shows fresh content in one tab (task-5359 capstone)', () => {
  it('one printer tab and the active view reflects disk after a reopen with new content', () => {
    const printer: FileData = { path: '/project/src/printer_v01.ri', content: 'V0' };
    const devCapstan: FileData = { path: '/project/src/dev_capstan.ri', content: 'D' };
    const store = setupStore([printer]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    expect(getEditorView(container).state.doc.toString()).toBe('V0');

    // Open a second file, then reopen the printer (still V0 on disk) — back to printer.
    store.openFile({ path: devCapstan.path, content: 'D' });
    store.openFile({ path: printer.path, content: 'V0' });
    expect(getEditorView(container).state.doc.toString()).toBe('V0');

    // Disk edit to the printer → 'V1' happens while it is inactive: switch to the
    // second file, then reopen the printer with the fresh disk content.
    store.openFile({ path: devCapstan.path, content: 'D' });
    store.openFile({ path: printer.path, content: 'V1' });

    // Exactly one printer tab (dedup), two tabs total — no duplicate spawned.
    expect(store.state.openFiles.filter((f) => f.path === printer.path)).toHaveLength(1);
    expect(store.state.openFiles).toHaveLength(2);
    // Printer is focused and the CM view shows disk == what the engine evaluates.
    expect(store.state.activeFile).toBe(printer.path);
    expect(getEditorView(container).state.doc.toString()).toBe('V1');
  });
});

// task-5366: the store→view content-sync effect reads openFiles.find(...), which
// subscribes it to STRUCTURAL changes of openFiles (append/removal) — not merely to
// the active file's content signal. editorStore.openFile/closeFile issue un-batched
// setState calls, so a structural mutation re-runs the effect while activeFile is
// unchanged; without content-level tracking it dispatches the (unchanged) store
// snapshot over a dirty view buffer, silently clobbering unsaved edits.
describe('openFile of a not-yet-open file must not clobber a dirty active buffer (task-5366)', () => {
  it('Case 1 (openFile-append): opening a new file does not clobber the dirty active buffer, and switch-back keeps the edit', () => {
    const fileA: FileData = { path: '/project/src/sync_a.ri', content: 'A0' };
    const store = setupStore([fileA]);
    store.setActiveFile(fileA.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Dirty the active buffer: view holds 'XA0', store snapshot stays 'A0'.
    view.dispatch({ changes: { from: 0, insert: 'X' } });
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
    expect(store.state.dirtyFiles).toContain(fileA.path);

    // Open a BRAND-NEW file — a structural openFiles append while fileA is still
    // dirty. This must not clobber fileA's cached buffer.
    const fileB: FileData = { path: '/project/src/sync_b.ri', content: 'B0' };
    store.openFile(fileB);
    expect(getEditorView(container).state.doc.toString()).toBe('B0');

    // Switch back to fileA — must show the preserved unsaved edit, not the
    // store's clean 'A0' snapshot.
    store.setActiveFile(fileA.path);
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
    expect(store.state.dirtyFiles).toContain(fileA.path);
  });

  it('Case 2 (closeFile of a non-active tab): closing an unrelated tab does not clobber the dirty active buffer', () => {
    const fileA: FileData = { path: '/project/src/close_a.ri', content: 'A0' };
    const fileC: FileData = { path: '/project/src/close_c.ri', content: 'C0' };
    const store = setupStore([fileA, fileC]);
    store.setActiveFile(fileA.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Dirty the active buffer: view holds 'XA0', store snapshot stays 'A0'.
    view.dispatch({ changes: { from: 0, insert: 'X' } });
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
    expect(store.state.dirtyFiles).toContain(fileA.path);

    // Close a DIFFERENT, non-active tab — a structural openFiles removal with no
    // tab switch. This must not clobber fileA's cached buffer either.
    store.closeFile(fileC.path);
    expect(getEditorView(container).state.doc.toString()).toBe('XA0');
  });

  it('Case 3 (regression guard): a genuine external content change to the active file still auto-reloads', () => {
    const fileA: FileData = { path: '/project/src/reload_a.ri', content: 'A0' };
    const store = setupStore([fileA]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    expect(getEditorView(container).state.doc.toString()).toBe('A0');

    // Genuine external content change to the ACTIVE file (e.g. auto-reload) must
    // still flow through the content-sync effect's dispatch.
    store.updateFileContent(fileA.path, 'A1');
    expect(getEditorView(container).state.doc.toString()).toBe('A1');
  });
});

describe('Editor scrollToLocation', () => {
  const BASELINE_HEAD = 9; // file2 'structure Mount {}': end_column 10 -> 0-indexed offset 9

  function setupScrollToWithFile2Active() {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file2.path);
    const [scrollTo, setScrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);
    return { view, setScrollTo };
  }

  it('setting scrollToLocation signal moves cursor to target line/column', () => {
    const store = setupStore();
    const [scrollTo, setScrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // file1 content: 'structure Bracket {\n  param width = 80mm\n}'
    // line 2, column 3 -> offset = 20 (line 1 + \n) + 2 (0-based col 3 -> index 2) = 22
    // line 2, column 8 -> offset = 20 + 7 = 27
    const location: SourceLocation = {
      file_path: file1.path,
      line: 2,
      column: 3,
      end_line: 2,
      end_column: 8,
    };

    setScrollTo(location);

    // After the effect runs, cursor should be at line 2
    const sel = view.state.selection.main;
    // anchor should be at start of span, head at end
    const line2 = view.state.doc.line(2);
    const expectedAnchor = line2.from + 2; // column 3, 0-indexed = 2
    const expectedHead = line2.from + 7; // column 8, 0-indexed = 7
    expect(sel.anchor).toBe(expectedAnchor);
    expect(sel.head).toBe(expectedHead);
  });

  it('scrollToLocation null is a no-op', () => {
    const store = setupStore();
    const [scrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Cursor should be at position 0 (default)
    expect(view.state.selection.main.head).toBe(0);
  });

  it('scrollToLocation targets active file with deterministic selection', () => {
    const { view, setScrollTo } = setupScrollToWithFile2Active();

    // file2 content: 'structure Mount {}' (single line, starts at offset 0)
    // end_column 10 -> head = 9 (0-indexed), column 5 -> anchor = 4 (0-indexed)
    setScrollTo({ file_path: file2.path, line: 1, column: 5, end_line: 1, end_column: 10 });
    expect(view.state.selection.main.anchor).toBe(4);
    expect(view.state.selection.main.head).toBe(BASELINE_HEAD);
  });

  it('scrollToLocation with mismatched file does not move cursor', () => {
    const { view, setScrollTo } = setupScrollToWithFile2Active();

    // Establish baseline: target active file2 and confirm cursor moved to head=BASELINE_HEAD
    setScrollTo({ file_path: file2.path, line: 1, column: 5, end_line: 1, end_column: 10 });
    expect(view.state.selection.main.head).toBe(BASELINE_HEAD);

    // Now target mismatched file1 — effect must not move cursor
    setScrollTo({ file_path: file1.path, line: 1, column: 5, end_line: 1, end_column: 10 });
    expect(view.state.selection.main.head).toBe(BASELINE_HEAD);
  });

  it('scrollToLocation with no active file does not crash', () => {
    // setupStore([]) leaves activeFile as null — tests the null guard
    const store = setupStore([]);
    const [scrollTo, setScrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Targeting any file when activeFile is null: string !== null, effect returns early
    setScrollTo({ file_path: file1.path, line: 1, column: 1, end_line: 1, end_column: 5 });

    // Cursor unmoved, no crash
    expect(view.state.selection.main.head).toBe(0);
  });

  it('scrollToLocation with file://-prefixed path matching active file succeeds', () => {
    // file1 is active; location uses the file:// URI form of the same path
    const store = setupStore();
    const [scrollTo, setScrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // file1.path = '/project/src/bracket.ri'
    // file:// URI form  = 'file:///project/src/bracket.ri'
    const location: SourceLocation = {
      file_path: 'file:///project/src/bracket.ri',
      line: 2,
      column: 3,
      end_line: 2,
      end_column: 8,
    };

    setScrollTo(location);

    // Cursor should have moved to line 2 (same as the bare-path test)
    const sel = view.state.selection.main;
    const line2 = view.state.doc.line(2);
    const expectedAnchor = line2.from + 2; // column 3, 0-indexed = 2
    const expectedHead = line2.from + 7;   // column 8, 0-indexed = 7
    expect(sel.anchor).toBe(expectedAnchor);
    expect(sel.head).toBe(expectedHead);
  });

  // task-4403 γ sequencing lock: proves the file-switch effect (created first at Editor.tsx:617)
  // runs before the scroll effect (created second at Editor.tsx:757) so that setActiveFile +
  // setScrollToLocation → cursor lands in the swapped-in doc.  Expected GREEN with no Editor.tsx
  // change — #3358 regressed in App.tsx (missing setActiveFile call), not here.
  it('activate-then-scroll: setActiveFile before setScrollToLocation scrolls in the swapped-in document (task-4403 γ sequencing lock)', () => {
    // Start with file1 active; file2 also open but not active.
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const [scrollTo, setScrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Sanity: cursor is at 0 in file1's doc.
    expect(view.state.selection.main.head).toBe(0);

    // Step 1: switch active file to file2.
    // The file-switch effect (Editor.tsx:617) fires synchronously, swapping the CodeMirror
    // document to file2's content ('structure Mount {}').
    store.setActiveFile(file2.path);

    // Step 2: set scroll target to a span inside file2.
    // The scroll effect (Editor.tsx:757) re-fires on the new signal identity; it reads
    // activeFile (now file2.path), passes isSameFile, and dispatches the selection.
    // file2 content: 'structure Mount {}' — offset 10 = 'M', offset 15 = ' ' after 'Mount'.
    // column 11 (1-indexed) → anchor = 10; end_column 16 (1-indexed) → head = 15.
    setScrollTo({ file_path: file2.path, line: 1, column: 11, end_line: 1, end_column: 16 });

    const sel = view.state.selection.main;
    // If the file-switch ran FIRST (correct): isSameFile(file2, file2) → cursor moves to 10/15.
    // If it hadn't (regression): isSameFile(file2, file1) → cursor stays at 0.
    expect(sel.anchor).toBe(10);
    expect(sel.head).toBe(15);
  });
});

describe('Editor save error callback', () => {
  it('calls onError when saveFile rejects', async () => {
    const store = setupStore();
    store.markDirty(file1.path);
    const onError = vi.fn();
    vi.spyOn(bridge, 'saveFile').mockRejectedValue(new Error('disk full'));
    render(() => <Editor store={store} onError={onError} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Simulate Ctrl+S
    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // Wait for the rejected promise to settle
    await vi.waitFor(() => {
      expect(onError).toHaveBeenCalledWith(expect.stringContaining('Failed to save file'));
        expect(onError).toHaveBeenCalledWith(expect.stringContaining('disk full'));
    });
  });
});

describe('Editor LSP init error callback', () => {
  it('calls onError when lspClient.initialize rejects', async () => {
    const store = setupStore();
    const onError = vi.fn();

    // Mock lspRequest to reject (lspClient.initialize calls bridge.lspRequest)
    vi.spyOn(bridge, 'lspRequest').mockRejectedValue(new Error('LSP unavailable'));

    render(() => <Editor store={store} onError={onError} />);

    // Wait for LSP init chain to settle (runs in onMount)
    await vi.waitFor(() => {
      expect(onError).toHaveBeenCalledWith(
        expect.stringContaining('LSP initialization failed'),
      );
    });
  });
});

describe('Editor diagnostics URI filtering', () => {
  const sampleDiagnostic = {
    range: {
      start: { line: 0, character: 0 },
      end: { line: 0, character: 9 },
    },
    severity: 1,
    message: 'test error',
  };

  it('diagnostics from non-active URI are NOT applied to editor', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([file1]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Verify handler was captured
    const handler = getHandler();
    expect(handler).toBeDefined();

    // Fire diagnostics for a DIFFERENT URI than the active file
    handler!({
      payload: {
        uri: 'file:///project/src/other.ri',
        diagnostics: [sampleDiagnostic],
      },
    });

    // Diagnostics should NOT have been applied to the editor
    expect(diagnosticCount(view.state)).toBe(0);
  });

  it('diagnostics from active file URI ARE applied to editor', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([file1]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const handler = getHandler();
    expect(handler).toBeDefined();

    // Fire diagnostics for the ACTIVE file's URI
    handler!({
      payload: {
        uri: 'file:///project/src/bracket.ri',
        diagnostics: [sampleDiagnostic],
      },
    });

    // Diagnostics SHOULD have been applied
    expect(diagnosticCount(view.state)).toBe(1);
  });

  it('diagnostics published under the percent-encoded spelling of the active file ARE applied', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([fileSpaced]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const handler = getHandler();
    expect(handler).toBeDefined();

    handler!({
      payload: {
        uri: SPACED_URI_ENCODED,
        diagnostics: [sampleDiagnostic],
      },
    });

    expect(diagnosticCount(view.state)).toBe(1);
  });
});

describe('Editor per-file undo history (E-04)', () => {
  it('undo in file1 after switch round-trip restores file1 pre-edit content', () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    let view = getEditorView(container);

    // (1) file1 is shown
    expect(view.state.doc.toString()).toContain('structure Bracket');

    // (2) Edit file1: insert '// edit\n' at position 0
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    expect(view.state.doc.toString()).toContain('// edit');

    // (3) Switch to file2
    store.setActiveFile(file2.path);
    view = getEditorView(container);
    expect(view.state.doc.toString()).toContain('structure Mount');

    // (4) Switch back to file1
    store.setActiveFile(file1.path);
    view = getEditorView(container);
    // file1 should still contain the edit
    expect(view.state.doc.toString()).toContain('// edit');

    // (5) Undo — should revert file1's edit, not produce file2 content
    undo(view);

    view = getEditorView(container);
    // After undo, file1 should be back to original content
    expect(view.state.doc.toString()).toBe(file1.content);
    // And NOT contain file2's content (undo history must not be polluted)
    expect(view.state.doc.toString()).not.toContain('structure Mount');
  });

  it('undo in file2 does NOT produce file1 content', () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');

    // Switch to file2
    store.setActiveFile(file2.path);
    let view = getEditorView(container);

    // Attempt undo in file2 — should be a no-op (no edits made in file2)
    undo(view);

    view = getEditorView(container);
    // file2 should still show file2 content, NOT file1's content
    expect(view.state.doc.toString()).toContain('structure Mount');
    expect(view.state.doc.toString()).not.toContain('structure Bracket');
  });
});

describe('Editor debounce timer cancellation on file switch (RC-04)', () => {
  it('debounced updateSource does NOT fire after file switch', () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Edit file1 (triggers debounce timer)
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });

    // Immediately switch to file2 (before 300ms elapses)
    store.setActiveFile(file2.path);

    // Advance timers past the debounce period
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);

    // The debounced updateSource should NOT have fired for the stale edit
    expect(updateSpy).not.toHaveBeenCalled();
  });
});

describe('Editor LSP file switch serialization (RC-02)', () => {
  it('rapid file switches serialize didClose/didOpen in correct order', async () => {
    const store = setupStore([file1, file2, file3]);
    store.setActiveFile(file1.path);

    // Track LSP method calls via the invoke mock
    const lspCalls: { method: string; uri?: string }[] = [];
    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method) {
        const params = JSON.parse((args as any)?.params ?? '{}');
        const uri = params?.textDocument?.uri;
        lspCalls.push({ method, uri });
      }
      // Return valid JSON for initialize (needs to be parsed)
      if ((args as any)?.method === 'initialize') {
        return JSON.stringify({ capabilities: {} });
      }
      return undefined as any;
    });

    render(() => <Editor store={store} />);

    // Wait for initial LSP calls (initialize, initialized, didOpen for file1)
    await vi.waitFor(() => {
      expect(lspCalls.some(c => c.method === 'textDocument/didOpen')).toBe(true);
    });
    lspCalls.length = 0;

    // Rapidly switch file1 -> file2 -> file3
    store.setActiveFile(file2.path);
    store.setActiveFile(file3.path);

    // Flush all microtasks — wait for all 4 LSP file-switch calls
    await vi.waitFor(() => {
      const switchCalls = lspCalls.filter(c => c.method.startsWith('textDocument/did'));
      expect(switchCalls).toHaveLength(4);
    });

    const fileSwitchCalls = lspCalls
      .filter(c => c.method.startsWith('textDocument/did'))
      .map(c => ({ method: c.method, uri: c.uri }));

    // Expected serialized order:
    // didClose(file1) -> didOpen(file2) -> didClose(file2) -> didOpen(file3)
    expect(fileSwitchCalls).toEqual([
      { method: 'textDocument/didClose', uri: 'file:///project/src/bracket.ri' },
      { method: 'textDocument/didOpen',  uri: 'file:///project/src/mount.ri' },
      { method: 'textDocument/didClose', uri: 'file:///project/src/mount.ri' },
      { method: 'textDocument/didOpen',  uri: 'file:///project/src/plate.ri' },
    ]);
  });
});

describe('Editor integration: rapid file switch with diagnostics mid-switch', () => {
  it('diagnostics, debounce, and LSP serialization all behave correctly on rapid switch', async () => {
    // Setup: capture diagnostics handler
    let diagnosticsHandler: ((event: { payload: any }) => void) | undefined;
    mockListen.mockImplementation(async (_event: any, handler: any) => {
      diagnosticsHandler = handler;
      return vi.fn();
    });

    // Track LSP calls
    const lspCalls: { method: string; uri?: string }[] = [];
    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method) {
        const params = JSON.parse((args as any)?.params ?? '{}');
        const uri = params?.textDocument?.uri;
        lspCalls.push({ method, uri });
      }
      if ((args as any)?.method === 'initialize') {
        return JSON.stringify({ capabilities: {} });
      }
      return undefined as any;
    });

    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');

    // Wait for initial LSP setup
    await vi.waitFor(() => {
      expect(lspCalls.some(c => c.method === 'textDocument/didOpen')).toBe(true);
    });
    lspCalls.length = 0;

    // (1) Edit file A — triggers debounce timer
    const view = getEditorView(container);
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });

    // (2) Switch A -> B before debounce fires
    store.setActiveFile(file2.path);

    // (3) Fire diagnostics for file A's URI mid-switch
    expect(diagnosticsHandler).toBeDefined();
    diagnosticsHandler!({
      payload: {
        uri: 'file:///project/src/bracket.ri',
        diagnostics: [{
          range: { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } },
          severity: 1,
          message: 'stale diagnostic from file A',
        }],
      },
    });

    // (4) Advance timers past debounce period
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);

    // Verify: diagnostics NOT applied to B's editor (E-05 fix)
    const viewB = getEditorView(container);
    expect(diagnosticCount(viewB.state)).toBe(0);

    // Verify: debounced updateSource NOT called (RC-04 fix)
    expect(updateSpy).not.toHaveBeenCalled();

    // Verify: undo in file B does NOT produce file A content (E-04 fix)
    undo(viewB);
    expect(getEditorView(container).state.doc.toString()).toContain('structure Mount');
    expect(getEditorView(container).state.doc.toString()).not.toContain('structure Bracket');

    // Verify: LSP calls correctly ordered (RC-02 fix)
    await vi.waitFor(() => {
      const switchCalls = lspCalls.filter(c => c.method.startsWith('textDocument/did'));
      expect(switchCalls).toHaveLength(2);
    });

    const fileSwitchCalls = lspCalls
      .filter(c => c.method.startsWith('textDocument/did'))
      .map(c => ({ method: c.method, uri: c.uri }));

    expect(fileSwitchCalls).toEqual([
      { method: 'textDocument/didClose', uri: 'file:///project/src/bracket.ri' },
      { method: 'textDocument/didOpen',  uri: 'file:///project/src/mount.ri' },
    ]);
  });
});

describe('Editor cross-file goto-definition (E-12)', () => {
  it('Ctrl+Click on cross-file definition navigates via bridge.openFile and store.openFile', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);

    // Mock invoke to:
    // 1. Handle LSP init normally
    // 2. Return a cross-file definition location for textDocument/definition
    const crossFileLocation = {
      uri: 'file:///project/src/mount.ri',
      range: { start: { line: 5, character: 2 }, end: { line: 5, character: 10 } },
    };

    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') {
        return JSON.stringify({ capabilities: {} });
      }
      if (method === 'textDocument/definition') {
        return JSON.stringify(crossFileLocation);
      }
      return undefined as any;
    });

    // Spy on bridge.openFile to return file2's data when called
    const openFileSpy = vi.spyOn(bridge, 'openFile').mockResolvedValue(file2);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // JSDOM has no layout, so posAtCoords returns null. Mock it to return a valid position.
    vi.spyOn(view, 'posAtCoords').mockReturnValue(5);

    // Simulate Ctrl+Click on contentDOM
    const mouseEvent = new MouseEvent('mousedown', {
      ctrlKey: true,
      clientX: 100,
      clientY: 50,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(mouseEvent);

    // Wait for async goto-definition chain: requestDefinition -> onNavigate -> bridge.openFile -> store.openFile
    await vi.waitFor(() => {
      expect(openFileSpy).toHaveBeenCalledWith('/project/src/mount.ri');
    });

    // After the bridge call resolves, the store should have switched to the target file
    await vi.waitFor(() => {
      expect(store.state.activeFile).toBe(file2.path);
    });
  });
});

describe('Editor cross-file goto-definition cleanup (B1)', () => {
  it('unmount during in-flight bridgeOpenFile does not dispatch to destroyed view', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);

    const crossFileLocation = {
      uri: 'file:///project/src/mount.ri',
      range: { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } },
    };

    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });
      if (method === 'textDocument/definition') return JSON.stringify(crossFileLocation);
      return undefined as any;
    });

    // Return a deferred promise so we can unmount while it's in-flight
    const deferredOpen = deferred<FileData>();
    vi.spyOn(bridge, 'openFile').mockReturnValue(deferredOpen.promise);

    const { unmount } = render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    vi.spyOn(view, 'posAtCoords').mockReturnValue(5);
    const dispatchSpy = vi.spyOn(view, 'dispatch');

    // Trigger Ctrl+Click → goto-definition → bridgeOpenFile (now pending)
    view.contentDOM.dispatchEvent(
      new MouseEvent('mousedown', { ctrlKey: true, clientX: 100, clientY: 50, bubbles: true }),
    );

    // Wait for bridgeOpenFile to be called
    await vi.waitFor(() => {
      expect(bridge.openFile).toHaveBeenCalled();
    });

    // Unmount component — sets destroyed=true, calls view.destroy()
    unmount();

    // Now resolve the in-flight bridgeOpenFile
    deferredOpen.resolve(file2);
    await vi.advanceTimersByTimeAsync(10);

    // view.dispatch should NOT have been called after unmount
    // (the destroyed guard prevents dispatch to the destroyed view)
    expect(dispatchSpy).not.toHaveBeenCalled();
  });
});

describe('Editor extensions', () => {
  it('renders line numbers gutter (.cm-lineNumbers)', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const lineNumbers = container.querySelector('.cm-lineNumbers');
    expect(lineNumbers).not.toBeNull();
  });

  it('closeBrackets extension is loaded (inputHandler registered)', () => {
    const store = setupStore([{ path: '/test.ri', content: '' }]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // closeBrackets registers an EditorView.inputHandler facet entry.
    // In JSDOM, the native input pipeline (beforeinput) doesn't work,
    // so we verify the extension is loaded by checking the facet.
    const handlers = view.state.facet(EditorView.inputHandler);
    expect(handlers.length).toBeGreaterThan(0);
  });

  it('Ctrl+F opens search panel (.cm-search)', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Dispatch Ctrl+F to open search panel
    const event = new KeyboardEvent('keydown', {
      key: 'f',
      code: 'KeyF',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // CodeMirror search panel should now be rendered
    const searchPanel = container.querySelector('.cm-search');
    expect(searchPanel).not.toBeNull();
  });
});

describe('Editor cleanup race condition (RC-05)', () => {
  it('cleanup during in-flight file switch prevents phantom didOpen', async () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);

    const lspCalls: string[] = [];
    const deferredClose = deferred<void>();
    let closeCaptured = false;

    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });

      const params = JSON.parse((args as any)?.params ?? '{}');
      const uri = params?.textDocument?.uri ?? '';

      if (method?.startsWith('textDocument/did')) {
        lspCalls.push(`${method}|${uri}`);
      }

      // Return a controllable promise for the file-switch's didClose(bracket)
      // so we can interleave unmount while the chain is mid-flight
      if (
        method === 'textDocument/didClose' &&
        uri.includes('bracket') &&
        !closeCaptured
      ) {
        closeCaptured = true;
        return deferredClose.promise as any;
      }

      return undefined as any;
    });

    const { unmount } = render(() => <Editor store={store} />);

    // Wait for initial LSP setup (initialize → initialized → didOpen)
    await vi.waitFor(() => {
      expect(lspCalls.some((c) => c.includes('didOpen'))).toBe(true);
    });
    lspCalls.length = 0;

    // Trigger file switch file1 → file2
    store.setActiveFile(file2.path);

    // Wait for didClose(bracket) to be called — it's now pending via deferred
    await vi.waitFor(() => {
      expect(closeCaptured).toBe(true);
    });

    // Resolve didClose(bracket) and IMMEDIATELY unmount before the chain's
    // didOpen microtask gets a chance to run — this creates the race condition
    deferredClose.resolve();
    unmount();

    // Flush all microtasks to let pending promise chains settle
    for (let i = 0; i < 20; i++) await Promise.resolve();

    // With the fix (destroyed flag + chained cleanup):
    //   The chain's didOpen is SKIPPED (destroyed=true), then cleanup's
    //   chained didClose(mount) fires.
    //   Result: [didClose(bracket), didClose(mount)]
    //
    // BUG (no destroyed flag):
    //   Cleanup fires didClose(mount) directly, then the chain's didOpen(mount)
    //   fires afterward — leaving a phantom open document in the LSP server.
    //   Result: [didClose(bracket), didClose(mount), didOpen(mount)]

    // No phantom didOpen should be present
    const didOpenCalls = lspCalls.filter((c) => c.includes('didOpen'));
    expect(didOpenCalls).toHaveLength(0);

    // Last call should be didClose for the file active at cleanup time
    const lastCall = lspCalls[lspCalls.length - 1];
    expect(lastCall).toContain('textDocument/didClose');
    expect(lastCall).toContain('mount.ri');
  });

  it('cleanup fires didClose for current URI when no file switch is in flight', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);

    const lspCalls: string[] = [];
    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });

      const params = JSON.parse((args as any)?.params ?? '{}');
      const uri = params?.textDocument?.uri ?? '';

      if (method?.startsWith('textDocument/did')) {
        lspCalls.push(`${method}|${uri}`);
      }

      return undefined as any;
    });

    const { unmount } = render(() => <Editor store={store} />);

    // Wait for initial LSP setup
    await vi.waitFor(() => {
      expect(lspCalls.some((c) => c.includes('didOpen'))).toBe(true);
    });
    lspCalls.length = 0;

    // Unmount with no file switch in progress
    unmount();

    // Flush microtasks (cleanup's chained didClose)
    for (let i = 0; i < 10; i++) await Promise.resolve();

    // Should have exactly one didClose for the active file
    const closeCalls = lspCalls.filter((c) => c.includes('didClose'));
    expect(closeCalls).toHaveLength(1);
    expect(closeCalls[0]).toContain('bracket.ri');
  });
});

describe('Editor open (Ctrl+O)', () => {
  it('Ctrl+O keydown dispatched on editor contentDOM calls props.onOpen', () => {
    const store = setupStore();
    const onOpen = vi.fn();
    render(() => <Editor store={store} onOpen={onOpen} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const event = new KeyboardEvent('keydown', {
      key: 'o',
      code: 'KeyO',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    expect(onOpen).toHaveBeenCalledTimes(1);
  });
});

describe('Editor Mod-s aborts when file is externally changed', () => {
  it('(a) Mod-s routes to onSaveConflict (NOT onError) when active file is externally changed', () => {
    const store = setupStore();
    const onError = vi.fn();
    const onSaveConflict = vi.fn();
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    store.markExternallyChanged(file1.path);
    render(() => <Editor store={store} onError={onError} onSaveConflict={onSaveConflict} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // saveFile must NOT be called
    expect(saveSpy).not.toHaveBeenCalled();
    // onSaveConflict must be called exactly once with the matching FileData
    expect(onSaveConflict).toHaveBeenCalledOnce();
    expect(onSaveConflict).toHaveBeenCalledWith(file1);
    // onError must NOT be called — the externally-changed branch no longer
    // delegates to onError; it delegates to onSaveConflict instead.
    expect(onError).not.toHaveBeenCalled();
  });

  it('(b) after clearExternallyChanged, Mod-s DOES call saveFile', async () => {
    const store = setupStore();
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    store.markExternallyChanged(file1.path);
    store.clearExternallyChanged(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    expect(saveSpy).toHaveBeenCalledWith(file1.path, file1.content);
  });

  it('(c) regression: for a non-externally-changed file, Mod-s still saves normally (onSaveConflict is NOT called)', async () => {
    const store = setupStore();
    store.markDirty(file1.path);
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    const onSaveConflict = vi.fn();
    render(() => <Editor store={store} onSaveConflict={onSaveConflict} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // saveFile IS called — happy path unchanged by adding onSaveConflict prop
    expect(saveSpy).toHaveBeenCalledWith(file1.path, file1.content);
    // onSaveConflict is NOT called for a clean save
    expect(onSaveConflict).not.toHaveBeenCalled();
  });
});

describe('Editor Mod-s when file is not in store', () => {
  let consoleErrorSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    consoleErrorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
  });

  afterEach(() => {
    consoleErrorSpy.mockRestore();
  });

  it('does NOT call saveFile, does NOT call onError, but DOES emit console.error when activeFile is not in openFiles', () => {
    const store = setupStore([file1]);
    // Set activeFile to a path that is NOT in openFiles
    store.setActiveFile('/project/src/missing.ri');
    const onError = vi.fn();
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    render(() => <Editor store={store} onError={onError} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const event = new KeyboardEvent('keydown', {
      key: 's',
      code: 'KeyS',
      ctrlKey: true,
      bubbles: true,
    });
    view.contentDOM.dispatchEvent(event);

    // saveFile should NOT be called — the file isn't in the store
    expect(saveSpy).not.toHaveBeenCalled();
    // onError must NOT be called — not-found is a silent invariant breach, not user-actionable
    expect(onError).not.toHaveBeenCalled();
    // The diagnostic breadcrumb must still be emitted for debugging
    expect(consoleErrorSpy).toHaveBeenCalledWith(
      'Save aborted: file not in store',
      '/project/src/missing.ri',
    );
  });
});

describe('Editor theme integration', () => {
  it('mounts .cm-editor element successfully with reify theme', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    expect(container.querySelector('.cm-editor')).not.toBeNull();
  });

  it('Editor.tsx imports reifyEditorTheme and reifyHighlightStyle from editorTheme', async () => {
    // Verify the module source uses editorTheme imports, not defaultHighlightStyle
    const editorSrc = await import('../editor/Editor?raw');
    expect(editorSrc.default).toContain('editorTheme');
    expect(editorSrc.default).not.toContain('defaultHighlightStyle');
  }, 60_000); // 60s: dynamic ?raw import routes via fork-worker IPC, which can
  // exceed the 15s global testTimeout under verify-lane starvation (FM2, esc-4853-42).
});

describe('Editor view stays in sync with store content', () => {
  it('updateFileContent for active file propagates to CodeMirror view', async () => {
    const fileA: FileData = { path: '/a.ri', content: 'OLD' };
    const store = setupStore([fileA]);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Verify initial content is rendered correctly
    expect(view.state.doc.toString()).toBe('OLD');
    expect(container.querySelector('.cm-content')!.textContent).toContain('OLD');

    // External store update — simulates auto-reload or handleReload writing to the store
    store.updateFileContent('/a.ri', 'NEW');

    // The content-sync createEffect should fire and dispatch the new content into the view
    await vi.waitFor(() => {
      expect(view.state.doc.toString()).toBe('NEW');
    });

    expect(container.querySelector('.cm-content')!.textContent).toContain('NEW');
  });

  it('user typing does NOT cause the sync effect to overwrite the typed content', () => {
    const fileA: FileData = { path: '/a.ri', content: 'INITIAL' };
    const store = setupStore([fileA]);
    vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // User inserts 'X' at position 0 — changes the view but NOT the store's file.content
    view.dispatch({ changes: { from: 0, insert: 'X' } });

    // Advance past the debounce — triggers updateSource (backend), not store updateFileContent
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);

    // The view's typed edit must survive — sync effect must NOT have overwritten it
    // (effect only re-runs when store's file.content changes, not when the view changes)
    expect(view.state.doc.toString()).toBe('XINITIAL');

    // Store content is unchanged — typing never calls updateFileContent
    const openFile = store.state.openFiles.find((f) => f.path === '/a.ri');
    expect(openFile!.content).toBe('INITIAL');
  });

  it('sync dispatch does NOT call markDirty or updateSource (non-user origin)', async () => {
    // Regression guard: the sync createEffect's dispatch must be annotated as
    // 'sync.external' so the updateListener bails before calling markDirty +
    // updateSource. Without the annotation the auto-reload echoes back to the
    // backend as a phantom user edit and immediately re-marks the file dirty.
    const fileA: FileData = { path: '/a.ri', content: 'OLD' };
    const store = setupStore([fileA]);

    const markDirtySpy = vi.spyOn(store, 'markDirty');
    const updateSourceSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Verify initial state — file is NOT dirty
    expect(store.state.dirtyFiles).not.toContain('/a.ri');

    // External store update — simulates auto-reload writing to the store
    store.updateFileContent('/a.ri', 'NEW');

    // Wait for the sync effect to dispatch the new content into the view
    await vi.waitFor(() => {
      expect(view.state.doc.toString()).toBe('NEW');
    });

    // Advance past the debounce to catch any delayed updateSource calls
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS + 100);

    // (a) dirtyFiles must NOT contain '/a.ri' — the sync dispatch must not mark the file dirty
    expect(store.state.dirtyFiles).not.toContain('/a.ri');

    // (b) markDirty was NOT called as a result of the sync transaction
    expect(markDirtySpy).not.toHaveBeenCalled();

    // (c) updateSource bridge call was NOT made — the auto-reload must not echo back to backend
    expect(updateSourceSpy).not.toHaveBeenCalled();
  });
});

describe('Editor sync dispatch excluded from undo history', () => {
  it('external auto-reload is excluded from CodeMirror undo history (Ctrl+Z cannot revive stale buffer)', async () => {
    // Regression guard: the sync dispatch must include Transaction.addToHistory.of(false)
    // so that undo after a silent auto-reload cannot revert the buffer to the
    // pre-reload (stale) content.
    //
    // Failure mode (without addToHistory.of(false)):
    //   1. user types 'X' → doc = 'XOLD'  (enters undo history)
    //   2. external reload → doc = 'RELOADED' (also enters undo history — BUG)
    //   3. undo → doc = 'XOLD'  ← user accidentally restores stale pre-reload state
    //
    // Expected (with addToHistory.of(false)):
    //   Steps 1-2 same, but reload does NOT enter history.
    //   3. undo → NOT 'XOLD' (the sync entry is skipped)
    const fileA: FileData = { path: '/a.ri', content: 'OLD' };
    const store = setupStore([fileA]);
    vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    expect(view.state.doc.toString()).toBe('OLD');

    // Step 1: user types 'X' — this IS added to undo history
    view.dispatch({ changes: { from: 0, insert: 'X' } });
    expect(view.state.doc.toString()).toBe('XOLD');

    // Step 2: external auto-reload sets content to 'RELOADED' — must NOT enter undo history
    store.updateFileContent('/a.ri', 'RELOADED');
    await vi.waitFor(() => {
      expect(view.state.doc.toString()).toBe('RELOADED');
    });

    // Step 3: Undo via the imported `undo` command (same as what historyKeymap binds to Mod-z).
    // Without addToHistory.of(false), the sync transaction IS in the undo stack, so
    // undo would yield 'XOLD'. With it excluded, undo is at most a no-op or reverts 'X'.
    // The critical invariant: NEVER 'XOLD'.
    undo(view);

    // After undo, doc must not be the intermediate 'XOLD' state (which would
    // mean the sync transaction was undoable and the user just reverted the reload).
    expect(view.state.doc.toString()).not.toBe('XOLD');
  });
});

describe('Editor structural folding', () => {
  const foldFile: FileData = {
    path: '/fold.ri',
    content: 'structure S {\n  param a = 1\n  param b = 2\n}',
  };

  it('foldGutter is wired (.cm-foldGutter present in DOM)', () => {
    const store = setupStore([foldFile]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const foldGutter = container.querySelector('.cm-foldGutter');
    expect(foldGutter).not.toBeNull();
  });

  it('foldAll produces non-empty foldedRanges; unfoldAll clears them', () => {
    const store = setupStore([foldFile]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Initially no folded ranges
    let count = 0;
    foldedRanges(view.state).between(0, view.state.doc.length, () => { count++; });
    expect(count).toBe(0);

    // After foldAll, at least one range should be folded
    foldAll(view);
    count = 0;
    foldedRanges(view.state).between(0, view.state.doc.length, () => { count++; });
    expect(count).toBeGreaterThan(0);

    // After unfoldAll, no folded ranges remain
    unfoldAll(view);
    count = 0;
    foldedRanges(view.state).between(0, view.state.doc.length, () => { count++; });
    expect(count).toBe(0);
  });

  it('foldKeymap bindings Ctrl-Shift-[ and Ctrl-Alt-[ are registered in keymap facet', () => {
    const store = setupStore([foldFile]);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const bindings = view.state.facet(keymap).flat();
    expect(bindings.some((b) => b.key === 'Ctrl-Shift-[')).toBe(true);
    expect(bindings.some((b) => b.key === 'Ctrl-Alt-[')).toBe(true);
  });
});

describe('Editor Mod-s exhaustiveness for SaveBlockedReason', () => {
  it('default arm logs to console.error (and does NOT fall through to saveFile) when canSave returns an unhandled reason', () => {
    const store = setupStore();
    vi.spyOn(store, 'canSave').mockReturnValue({ ok: false, reason: 'phantom-future-reason' } as any);
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    const consoleSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const onError = vi.fn();
    try {
      render(() => <Editor store={store} onError={onError} />);
      const view = getEditorView(screen.getByTestId('editor-container'));
      view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 's', code: 'KeyS', ctrlKey: true, bubbles: true }));
      // Defense-in-depth: saveSpy is never called regardless (no `file` property on the mock result),
      // but it catches future regressions where the default arm falls through to saveFile.
      expect(saveSpy).not.toHaveBeenCalled();
      expect(consoleSpy).toHaveBeenCalledWith(
        expect.stringContaining('unhandled save-blocked reason'),
        'phantom-future-reason',
      );
      expect(onError).toHaveBeenCalledWith(expect.stringContaining('Save failed'));
    } finally {
      consoleSpy.mockRestore();
    }
  });
});

describe('Editor navigation history', () => {
  // file1: 'structure Bracket {\n  param width = 80mm\n}'
  // Line 2 (1-based) starts at offset 20; char 8 → offset 28.
  const ORIGIN_OFFSET = 5;
  const DEF_OFFSET = 28; // line2.from(20) + lspChar(8) = 28

  const sameFileDefForNav = {
    uri: 'file:///project/src/bracket.ri',
    range: { start: { line: 1, character: 8 }, end: { line: 1, character: 13 } },
  };

  function setupNavStore() {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });
      if (method === 'textDocument/definition') return JSON.stringify(sameFileDefForNav);
      return undefined as any;
    });
    return store;
  }

  it('(a) Alt+ArrowLeft after F12 same-file jump returns cursor to pre-jump origin', async () => {
    const store = setupNavStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Place cursor at origin
    view.dispatch({ selection: { anchor: ORIGIN_OFFSET } });
    expect(view.state.selection.main.head).toBe(ORIGIN_OFFSET);

    // F12: jump to definition (async)
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F12', code: 'F12', bubbles: true }),
    );
    await vi.waitFor(() => expect(view.state.selection.main.head).toBe(DEF_OFFSET));

    // Alt+ArrowLeft: navigate back to origin
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowLeft', altKey: true, bubbles: true }),
    );
    await vi.waitFor(() => expect(view.state.selection.main.head).toBe(ORIGIN_OFFSET));
  });

  it('(b) Alt+ArrowRight after Alt+ArrowLeft re-advances cursor to definition offset', async () => {
    const store = setupNavStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    view.dispatch({ selection: { anchor: ORIGIN_OFFSET } });

    // F12: jump to definition
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F12', code: 'F12', bubbles: true }),
    );
    await vi.waitFor(() => expect(view.state.selection.main.head).toBe(DEF_OFFSET));

    // Alt+ArrowLeft: back to origin
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowLeft', altKey: true, bubbles: true }),
    );
    await vi.waitFor(() => expect(view.state.selection.main.head).toBe(ORIGIN_OFFSET));

    // Alt+ArrowRight: re-advance to definition
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowRight', altKey: true, bubbles: true }),
    );
    await vi.waitFor(() => expect(view.state.selection.main.head).toBe(DEF_OFFSET));
  });

  it('(c) scrollToLocation reveal pushes to nav history; Alt+ArrowLeft returns to origin', () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    const [scrollTo, setScrollTo] = createSignal<SourceLocation | null>(null);
    render(() => <Editor store={store} scrollToLocation={scrollTo} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Place cursor at origin
    view.dispatch({ selection: { anchor: ORIGIN_OFFSET } });
    expect(view.state.selection.main.head).toBe(ORIGIN_OFFSET);

    // Cross-pane reveal: line 2, column 9 (1-based) → anchor = 20 + 8 = 28
    setScrollTo({ file_path: file1.path, line: 2, column: 9, end_line: 2, end_column: 9 });
    expect(view.state.selection.main.head).toBe(DEF_OFFSET);

    // Alt+ArrowLeft: nav back to origin
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'ArrowLeft', altKey: true, bubbles: true }),
    );
    expect(view.state.selection.main.head).toBe(ORIGIN_OFFSET);
  });
});

describe('Editor F12 go-to-definition', () => {
  it('F12 on cursor position dispatches cursor to same-file definition offset', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);

    // file1: 'structure Bracket {\n  param width = 80mm\n}'
    // Same-file def at LSP line 1 (0-based = CM line 2), char 8 → CM offset 28
    // Line 2 starts at offset 20 (line 1 = 19 chars + '\n'); 20 + 8 = 28
    const sameFileDef = {
      uri: 'file:///project/src/bracket.ri',
      range: { start: { line: 1, character: 8 }, end: { line: 1, character: 13 } },
    };
    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });
      if (method === 'textDocument/definition') return JSON.stringify(sameFileDef);
      return undefined as any;
    });

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Place cursor at origin offset 5 (within "structure")
    view.dispatch({ selection: { anchor: 5 } });
    expect(view.state.selection.main.head).toBe(5);

    // Dispatch F12 keydown on contentDOM
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F12', code: 'F12', bubbles: true }),
    );

    // Wait for async goto-definition to resolve and cursor to land at target offset 28
    await vi.waitFor(() => {
      expect(view.state.selection.main.head).toBe(28);
    });
  });
});

describe('Editor compile diagnostics', () => {
  // A compile Error diagnostic whose file_path matches file1
  const errorDiagForActiveFile: DiagnosticInfo = {
    file_path: file1.path,
    line: 1,
    column: 11,
    end_line: 1,
    end_column: 20,
    severity: 'Error',
    message: 'unresolved name: rot_to_z',
    code: null,
  };

  it('(a) rendering with an active-file compile diagnostic shows count === 1 with error severity', () => {
    setupListenCapture();
    const store = setupStore([file1]);
    render(() => (
      <Editor store={store} compileDiagnostics={[errorDiagForActiveFile]} />
    ));
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    expect(diagnosticCount(view.state)).toBe(1);

    const severities: string[] = [];
    forEachDiagnostic(view.state, (d) => severities.push(d.severity));
    expect(severities).toContain('error');
  });

  it('(b) a compile diagnostic for a DIFFERENT file is NOT applied (count stays 0)', () => {
    setupListenCapture();
    const store = setupStore([file1]);
    render(() => (
      <Editor
        store={store}
        compileDiagnostics={[{ ...errorDiagForActiveFile, file_path: '/project/src/other.ri' }]}
      />
    ));
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    expect(diagnosticCount(view.state)).toBe(0);
  });

  it('(c) compile diagnostic + LSP diagnostic coexist (count === 2, neither clobbers the other)', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([file1]);
    render(() => (
      <Editor store={store} compileDiagnostics={[errorDiagForActiveFile]} />
    ));
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Compile diagnostic should already be applied (1)
    expect(diagnosticCount(view.state)).toBe(1);

    // Fire an LSP diagnostics event for the active file
    const handler = getHandler();
    expect(handler).toBeDefined();
    handler!({
      payload: {
        uri: 'file:///project/src/bracket.ri',
        diagnostics: [
          {
            range: { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } },
            severity: 2,
            message: 'lsp warning',
          },
        ],
      },
    });

    // Both should coexist: count === 2
    expect(diagnosticCount(view.state)).toBe(2);
  });

  it('(d) clearing compileDiagnostics prop removes the compile squiggle', () => {
    setupListenCapture();
    const store = setupStore([file1]);
    const [diags, setDiags] = createSignal<DiagnosticInfo[]>([errorDiagForActiveFile]);
    render(() => <Editor store={store} compileDiagnostics={diags()} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    expect(diagnosticCount(view.state)).toBe(1);

    // Clear the compile diagnostics
    setDiags([]);

    expect(diagnosticCount(view.state)).toBe(0);
  });

  it('(e) CRASH (same-file) — stale LSP offset beyond a shrunk doc must not throw when the compile effect re-dispatches', () => {
    // Regression for esc-4252-74: applyMergedDiagnostics filtered only
    // compileCmDiagnostics against the live doc length and spread lspCmDiagnostics
    // unguarded. Same-file race: the LSP listener stores offsets against the long
    // doc → the user types/deletes so the view doc shrinks (typing mutates the view
    // directly; neither diagnostic effect re-runs on keystrokes) → a compileDiagnostics
    // update fires the compile effect → applyMergedDiagnostics re-dispatches the now
    // out-of-range lspCmDiagnostics into the shrunk doc → CodeMirror RangeSet build
    // throws. The fix filters the merged union, so neither channel can dispatch stale
    // ranges.
    const getHandler = setupListenCapture();
    const store = setupStore([file1]);
    const [diags, setDiags] = createSignal<DiagnosticInfo[]>([]);
    render(() => <Editor store={store} compileDiagnostics={diags()} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const handler = getHandler();
    expect(handler).toBeDefined();

    // LSP diagnostic for file1 at LSP line 1 (0-based) chars 0-5 → CM offsets [20, 25],
    // valid in file1's 42-char doc.
    handler!({
      payload: {
        uri: 'file:///project/src/bracket.ri',
        diagnostics: [{
          range: { start: { line: 1, character: 0 }, end: { line: 1, character: 5 } },
          severity: 1,
          message: 'file1 deep error',
        }],
      },
    });
    expect(diagnosticCount(view.state)).toBe(1);

    // Shrink the doc directly (simulates the user deleting text). The diagnostic
    // effects do NOT re-run, so lspCmDiagnostics still holds the stale [20, 25].
    view.dispatch({ changes: { from: 5, to: view.state.doc.length } });
    expect(view.state.doc.length).toBe(5);

    // A compileDiagnostics update (fresh empty array → new reference) re-runs the
    // compile effect → applyMergedDiagnostics. Under the bug the stale LSP [20, 25] is
    // dispatched into the 5-char doc and throws. After the fix the merged union is
    // filtered, so this is a no-op (no crash) and the stale LSP squiggle is dropped.
    expect(() => setDiags([])).not.toThrow();
    expect(diagnosticCount(getEditorView(container).state)).toBe(0);
  });
});

describe('Editor compile diagnostics: stale LSP cleared on file switch', () => {
  it('(a) FLASH — file2 LSP squiggle does NOT leak into file1 after switch', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([file2, file1]);
    store.setActiveFile(file2.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const handler = getHandler();
    expect(handler).toBeDefined();

    // Fire LSP diagnostics for file2 URI at range [0, 5]
    handler!({
      payload: {
        uri: 'file:///project/src/mount.ri',
        diagnostics: [{
          range: { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } },
          severity: 1,
          message: 'stale diagnostic from file2',
        }],
      },
    });
    expect(diagnosticCount(view.state)).toBe(1);

    // Switch to file1 — stale lspCmDiagnostics [0,5] must NOT be re-dispatched.
    // Under the bug the compile effect calls applyMergedDiagnostics() with the un-cleared
    // lspCmDiagnostics, so count stays 1 instead of going to 0.
    store.setActiveFile(file1.path);

    expect(diagnosticCount(getEditorView(container).state)).toBe(0);
  });

  it('(b) CRASH — stale LSP offset beyond new doc length must not throw or leave squiggle', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    const handler = getHandler();
    expect(handler).toBeDefined();

    // LSP diagnostic for file1 at LSP line 1 (0-based), chars 0-5.
    // lspDiagnosticToCodeMirror maps this to CM offsets from=20, to=25
    // (file1 line-2 starts at offset 20 in the 42-char doc).
    // [20, 25] is valid in file1 but exceeds file2's 18-char doc.
    handler!({
      payload: {
        uri: 'file:///project/src/bracket.ri',
        diagnostics: [{
          range: { start: { line: 1, character: 0 }, end: { line: 1, character: 5 } },
          severity: 1,
          message: 'file1 deep error',
        }],
      },
    });
    expect(diagnosticCount(view.state)).toBe(1);

    // Under the bug: the compile effect re-dispatches the stale [20, 25] into file2's
    // 18-char doc → CodeMirror RangeSet build throws a RangeError.
    // After the fix: lspCmDiagnostics is cleared in the file-switch effect before the
    // compile effect runs, so applyMergedDiagnostics dispatches [] — no crash.
    expect(() => store.setActiveFile(file2.path)).not.toThrow();

    // Stale squiggle must be absent in file2 view
    expect(diagnosticCount(getEditorView(container).state)).toBe(0);
  });

  it('(c) ROBUSTNESS — after file switch the LSP channel still applies new-file diagnostics', () => {
    const getHandler = setupListenCapture();
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');

    // Switch to file2 (lspCmDiagnostics must be cleared, not permanently disabled)
    store.setActiveFile(file2.path);

    const handler = getHandler();
    expect(handler).toBeDefined();

    // Fire LSP event for file2 at a valid range [0, 5] (file2 is 18 chars)
    handler!({
      payload: {
        uri: 'file:///project/src/mount.ri',
        diagnostics: [{
          range: { start: { line: 0, character: 0 }, end: { line: 0, character: 5 } },
          severity: 2,
          message: 'file2 warning',
        }],
      },
    });

    // The LSP slot was cleared (not disabled) so the new-file event produces exactly 1 squiggle.
    expect(diagnosticCount(getEditorView(container).state)).toBe(1);
  });
});

describe('Editor F2 inline rename', () => {
  /** Flush the async prepareRename → UI chain (microtasks only; no fake-timer advance). */
  async function flushRenameChain() {
    for (let i = 0; i < 10; i++) await Promise.resolve();
  }

  it('renameable position: F2 opens the inline rename field pre-filled with the placeholder', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);

    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });
      if (method === 'textDocument/prepareRename') {
        // file1 line 2 `  param width = 80mm` — `width` spans 0-based chars 8..13.
        return JSON.stringify({
          range: { start: { line: 1, character: 8 }, end: { line: 1, character: 13 } },
          placeholder: 'width',
        });
      }
      return undefined as any;
    });

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Place the cursor on the `width` token before pressing F2.
    const line2 = view.state.doc.line(2);
    view.dispatch({ selection: { anchor: line2.from + 8 } });

    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F2', code: 'F2', bubbles: true }),
    );
    await flushRenameChain();

    // The inline field appears, pre-filled with the current name.
    const field = container.querySelector('[data-testid="rename-field"]') as HTMLInputElement | null;
    expect(field).not.toBeNull();
    expect(field!.value).toBe('width');
  });

  it('renameable position: accepting a new name mutates the buffer in one undo-able transaction', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);

    const uri = 'file:///project/src/bracket.ri';
    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });
      if (method === 'textDocument/prepareRename') {
        // file1 line 2 `  param width = 80mm` — `width` spans 0-based chars 8..13.
        return JSON.stringify({
          range: { start: { line: 1, character: 8 }, end: { line: 1, character: 13 } },
          placeholder: 'width',
        });
      }
      if (method === 'textDocument/rename') {
        // compute_rename's WorkspaceEdit renaming the `width` param → `girth`.
        return JSON.stringify({
          changes: {
            [uri]: [
              {
                range: { start: { line: 1, character: 8 }, end: { line: 1, character: 13 } },
                newText: 'girth',
              },
            ],
          },
        });
      }
      return undefined as any;
    });

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);
    const docBefore = view.state.doc.toString();
    expect(docBefore).toContain('param width');

    // Place the cursor on `width`, then F2 to open the inline field.
    const line2 = view.state.doc.line(2);
    view.dispatch({ selection: { anchor: line2.from + 8 } });
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F2', code: 'F2', bubbles: true }),
    );
    await flushRenameChain();

    const field = container.querySelector('[data-testid="rename-field"]') as HTMLInputElement | null;
    expect(field).not.toBeNull();

    // Type the new name and submit with Enter → rename → applyWorkspaceEdit.
    field!.value = 'girth';
    field!.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', bubbles: true }),
    );
    await flushRenameChain();

    // The active buffer reflects the rename.
    expect(view.state.doc.toString()).toContain('param girth');
    expect(view.state.doc.toString()).not.toContain('param width');

    // It applied as a SINGLE undo-able transaction: one undo restores the original.
    undo(view);
    expect(view.state.doc.toString()).toBe(docBefore);
  });

  it('non-renameable position: F2 shows the refusal message and makes NO document change', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    const updateSpy = vi.spyOn(bridge, 'updateSource').mockResolvedValue(undefined as any);

    mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
      const method = (args as any)?.method as string;
      if (method === 'initialize') return JSON.stringify({ capabilities: {} });
      // Invariant-4 refusal: prepareRename returns null for a non-renameable position.
      if (method === 'textDocument/prepareRename') return JSON.stringify(null);
      return undefined as any;
    });

    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);
    const docBefore = view.state.doc.toString();

    // Cursor at offset 0 (on the `structure` keyword) — refused.
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F2', code: 'F2', bubbles: true }),
    );
    await flushRenameChain();

    // The transient "can't rename here" message appears…
    expect(container.querySelector('[data-testid="rename-message"]')).not.toBeNull();
    // …no inline field opened, and the document is byte-for-byte unchanged.
    expect(container.querySelector('[data-testid="rename-field"]')).toBeNull();
    expect(view.state.doc.toString()).toBe(docBefore);

    // The refusal path performs zero edits → no debounced backend source update.
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS + 100);
    expect(updateSpy).not.toHaveBeenCalled();
  });
});

describe('PRIMARY-selection guard integration (task #5361)', () => {
  it('mounts drawSelection (.cm-selectionLayer present) and blur preserves the logical selection', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // drawSelection — wired via reifyPrimarySelectionGuard — renders its own
    // selection layer. This is absent until the guard is added to the
    // extensions array (step-10), so this assertion is the RED signal.
    expect(container.querySelector('.cm-selectionLayer')).not.toBeNull();

    // Give the editor a non-empty selection, then blur the content DOM. The
    // guard collapses ONLY the native DOM selection; it must never throw and
    // must never mutate view.state.selection (the logical selection is the
    // source of truth). We deliberately do NOT assert on jsdom's native
    // getSelection contents — jsdom has no real Selection semantics.
    view.dispatch({ selection: { anchor: 0, head: 5 } });
    expect(() => view.contentDOM.dispatchEvent(new Event('blur'))).not.toThrow();
    expect(view.state.selection.main.empty).toBe(false);
  });

  it('blur→focus round-trip leaves view.state.selection.main {from,to,anchor,head} byte-for-byte unchanged', () => {
    const store = setupStore();
    render(() => <Editor store={store} />);
    const container = screen.getByTestId('editor-container');
    const view = getEditorView(container);

    // Establish a REVERSED (leftward) non-empty selection: anchor=6 > head=1,
    // so main.from=1, main.to=6 while anchor/head keep the direction. This
    // exercises two invariants at once against a real CM mount:
    //   (1) neither handler ever dispatches, so a future CM DOMObserver syncing
    //       the transiently-collapsed native selection back into state on blur
    //       cannot corrupt the logical selection (the guard's core promise);
    //   (2) the focus handler rebuilds a FORWARD native range from from/to, but
    //       because view.state is never mutated the reversed anchor/head survive.
    view.dispatch({ selection: { anchor: 6, head: 1 } });
    const before = view.state.selection.main;
    const snapshot = { from: before.from, to: before.to, anchor: before.anchor, head: before.head };
    // Sanity: this really is a reversed selection (head < anchor).
    expect(snapshot).toEqual({ from: 1, to: 6, anchor: 6, head: 1 });

    // Full round-trip: blur (collapses only the native selection) then focus
    // (rebuilds it). Must never throw and must never touch view.state.
    expect(() => {
      view.contentDOM.dispatchEvent(new Event('blur'));
      view.contentDOM.dispatchEvent(new Event('focus'));
    }).not.toThrow();

    const after = view.state.selection.main;
    expect({ from: after.from, to: after.to, anchor: after.anchor, head: after.head }).toEqual(
      snapshot,
    );
  });
});

// ---------------------------------------------------------------------------
// Per-document LSP versions (task 7118)
// ---------------------------------------------------------------------------
//
// Asserted through the wire — the didOpen/didChange payloads on the invoke mock
// — rather than any Editor internal, so the tests pin the contract the server
// (and the rename version-skew guard) actually sees.

const FILE1_URI = 'file:///project/src/bracket.ri';
const FILE2_URI = 'file:///project/src/mount.ri';

type LspVersionCall = { method: string; uri?: string; version?: number; text?: string };

/**
 * Record every LSP notification's method/uri/version/text off the invoke mock.
 * `responses` supplies canned JSON payloads for request methods (initialize is
 * always answered, since Editor parses its result).
 */
function captureLspVersionCalls(responses: Record<string, unknown> = {}): LspVersionCall[] {
  const calls: LspVersionCall[] = [];
  mockInvoke.mockImplementation(async (_cmd: string, args: any) => {
    const method = (args as any)?.method as string;
    if (!method) return undefined as any;
    const params = JSON.parse((args as any)?.params ?? '{}');
    calls.push({
      method,
      uri: params?.textDocument?.uri,
      version: params?.textDocument?.version,
      text: params?.textDocument?.text,
    });
    if (method === 'initialize') return JSON.stringify({ capabilities: {} });
    if (method in responses) return JSON.stringify(responses[method]);
    return undefined as any;
  });
  return calls;
}

/** The most recent call of `method` for `uri` (versions are per document). */
function lastCallFor(calls: LspVersionCall[], method: string, uri: string): LspVersionCall | undefined {
  return [...calls].reverse().find((c) => c.method === method && c.uri === uri);
}

/**
 * Hold every answer to `method` until the returned release is called. Each call
 * is still recorded the moment it is made. Wraps the recorder installed by
 * captureLspVersionCalls, so call it AFTER that.
 */
function holdAnswersTo(method: string): () => void {
  const recordAndAnswer = mockInvoke.getMockImplementation()!;
  const held = deferred<void>();
  mockInvoke.mockImplementation(async (cmd: string, args: any) => {
    const answer = recordAndAnswer(cmd, args);
    if ((args as any)?.method === method) await held.promise;
    return answer;
  });
  return held.resolve;
}

/** Replay didOpen/didClose in wire order: the documents the server is left holding. */
function documentsLeftOpen(calls: LspVersionCall[]): string[] {
  const open = new Set<string>();
  for (const { method, uri } of calls) {
    if (uri === undefined) continue;
    if (method === 'textDocument/didOpen') open.add(uri);
    if (method === 'textDocument/didClose') open.delete(uri);
  }
  return [...open];
}

describe('Editor LSP per-document versions (task 7118)', () => {
  it('each document carries its own version sequence across didOpen/didChange', async () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls();

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));

    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)!.version).toBe(1);

    // Edit the active file and let the debounce fire → file1 advances to 2.
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)!.version).toBe(2);

    // Switch to file2: its didOpen opens ITS OWN sequence at 1. The single
    // shared counter this replaces would have sent 3 here.
    store.setActiveFile(file2.path);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE2_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didOpen', FILE2_URI)!.version).toBe(1);
  });

  it('a rename into an open-but-inactive buffer bumps only that buffer version', async () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls({
      'textDocument/prepareRename': {
        range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
        placeholder: 'Mount',
      },
      // The server's edit lands entirely in the INACTIVE open buffer. version is
      // null because the server never had that document opened (disk is master).
      'textDocument/rename': {
        documentChanges: [
          {
            textDocument: { uri: FILE2_URI, version: null },
            edits: [
              {
                range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
                newText: 'Mounting',
              },
            ],
          },
        ],
      },
    });

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));

    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });

    view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 'F2', bubbles: true }));
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="rename-field"]')).not.toBeNull();
    });
    const renameField = document.querySelector('[data-testid="rename-field"]') as HTMLInputElement;
    renameField.value = 'Mounting';
    renameField.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));

    // The inactive buffer's didChange opens ITS sequence at 1 — the server has
    // never seen a didOpen for it, so nothing earlier can be claimed.
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', FILE2_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE2_URI)!.version).toBe(1);

    // The active document is untouched by that bump: its next didChange is 2,
    // the successor of its own didOpen — not a continuation of a shared counter.
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)!.version).toBe(2);
  });

  it('a percent-encoded server URI resolves to the same counter the client wrote', async () => {
    const store = setupStore([fileSpaced]);
    store.setActiveFile(SPACED_PATH);
    const calls = captureLspVersionCalls({
      'textDocument/prepareRename': {
        range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
        placeholder: 'Hello',
      },
      // Stamped against version 1 — and, like every URI the backend mints, in
      // its percent-encoded spelling.
      'textDocument/rename': {
        documentChanges: [
          {
            textDocument: { uri: SPACED_URI_ENCODED, version: 1 },
            edits: [
              {
                range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
                newText: 'Howdy',
              },
            ],
          },
        ],
      },
    });

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));

    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', SPACED_URI)).toBeDefined();
    });

    // The client moves to version 2; the canned answer stays stamped at 1.
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', SPACED_URI)!.version).toBe(2);
    });

    view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 'F2', bubbles: true }));
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="rename-field"]')).not.toBeNull();
    });
    const renameField = document.querySelector('[data-testid="rename-field"]') as HTMLInputElement;
    renameField.value = 'Howdy';
    renameField.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));

    // The guard must SEE the skew across the two spellings: one re-issue, then
    // a refusal, and the stale edit never reaches the buffer. Reading the
    // encoded URI against a decoded-only counter would find nothing, judge the
    // edit fresh and apply it — the guard silently off for this file.
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="rename-failed-message"]')).not.toBeNull();
    });
    expect(calls.filter((c) => c.method === 'textDocument/rename')).toHaveLength(2);
    expect(view.state.doc.toString()).not.toContain('Howdy');
  });

  it('a fresh rename on the active spaced-path file lands on the live buffer, keeping unsaved typing', async () => {
    const store = setupStore([fileSpaced]);
    store.setActiveFile(SPACED_PATH);
    const saveSpy = vi.spyOn(bridge, 'saveFile').mockResolvedValue(undefined);
    const calls = captureLspVersionCalls({
      // Line 1: the typed '// edit\n' pushes 'structure Hello {}' down a line.
      'textDocument/prepareRename': {
        range: { start: { line: 1, character: 10 }, end: { line: 1, character: 15 } },
        placeholder: 'Hello',
      },
      // Stamped against version 2 — the didChange the typing sends — so the
      // version-skew guard judges it fresh. Encoded, as the backend mints it.
      'textDocument/rename': {
        documentChanges: [
          {
            textDocument: { uri: SPACED_URI_ENCODED, version: 2 },
            edits: [
              {
                range: { start: { line: 1, character: 10 }, end: { line: 1, character: 15 } },
                newText: 'Howdy',
              },
            ],
          },
        ],
      },
    });

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));

    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', SPACED_URI)).toBeDefined();
    });

    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    vi.advanceTimersByTime(EDITOR_DEBOUNCE_MS);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', SPACED_URI)!.version).toBe(2);
    });

    view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 'F2', bubbles: true }));
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="rename-field"]')).not.toBeNull();
    });
    const renameField = document.querySelector('[data-testid="rename-field"]') as HTMLInputElement;
    renameField.value = 'Howdy';
    renameField.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));

    await vi.waitFor(() => {
      expect(view.state.doc.toString()).toBe('// edit\nstructure Howdy {}');
    });
    expect(saveSpy).not.toHaveBeenCalled();
    expect(store.state.dirtyFiles).toContain(SPACED_PATH);
  });

  it("a rename into a spaced-path buffer shares that file's own didOpen counter", async () => {
    const store = setupStore([file1, fileSpaced]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls({
      'textDocument/prepareRename': {
        range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
        placeholder: 'Bracket',
      },
      'textDocument/rename': {
        documentChanges: [
          {
            textDocument: { uri: SPACED_URI_ENCODED, version: null },
            edits: [
              {
                range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
                newText: 'Howdy',
              },
            ],
          },
        ],
      },
    });

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });

    view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 'F2', bubbles: true }));
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="rename-field"]')).not.toBeNull();
    });
    const renameField = document.querySelector('[data-testid="rename-field"]') as HTMLInputElement;
    renameField.value = 'Howdy';
    renameField.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));

    // The inactive-buffer sink opens the spaced file's sequence at 1 …
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', SPACED_URI_ENCODED)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didChange', SPACED_URI_ENCODED)!.version).toBe(1);

    // … and switching to it CONTINUES that sequence rather than restarting it,
    // which is the whole proof that both spellings hit one counter. A second
    // counter under the encoded key would send 1 again here — and would also
    // outlive the forget() on file switch, leaking for the session.
    store.setActiveFile(SPACED_PATH);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', SPACED_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didOpen', SPACED_URI)!.version).toBe(2);
  });

  it('F2 flushes the pending didChange before asking the server about the text', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls({
      'textDocument/prepareRename': {
        range: { start: { line: 0, character: 10 }, end: { line: 0, character: 15 } },
        placeholder: 'Bracket',
      },
    });

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });

    // Type, then hit F2 INSIDE the debounce window — the interval in which the
    // server's text is stale while both sides still agree on the version, so
    // nothing downstream could detect the skew.
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeUndefined();

    view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 'F2', bubbles: true }));

    // The didChange goes out on the keypress, with no timer advanced at all …
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)!.version).toBe(2);

    // … and BEFORE the request it exists to inform.
    await vi.waitFor(() => {
      expect(calls.some((c) => c.method === 'textDocument/prepareRename')).toBe(true);
    });
    expect(calls.findIndex((c) => c.method === 'textDocument/didChange')).toBeLessThan(
      calls.findIndex((c) => c.method === 'textDocument/prepareRename'),
    );
  });

  it('Shift+F12 flushes the pending didChange before asking the server for references', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls({ 'textDocument/references': [] });

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });

    // A Location carries no version, so the flush is what keeps the FIRST
    // answer about the text on screen; the skew guard only catches edits made
    // after the request went out.
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeUndefined();

    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F12', shiftKey: true, bubbles: true }),
    );

    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeDefined();
    });
    expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)!.version).toBe(2);

    await vi.waitFor(() => {
      expect(calls.some((c) => c.method === 'textDocument/references')).toBe(true);
    });
    expect(calls.findIndex((c) => c.method === 'textDocument/didChange')).toBeLessThan(
      calls.findIndex((c) => c.method === 'textDocument/references'),
    );
  });

  it('Shift+F12 re-asks for references, where the symbol now is, when the text changes under an in-flight answer', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    // `width` sits at (1, 8); the edit below moves it to (2, 8). Distinct lines,
    // so the stale answer can never pass for the fresh one.
    const STALE = [
      { uri: FILE1_URI, range: { start: { line: 1, character: 8 }, end: { line: 1, character: 13 } } },
    ];
    const FRESH = [
      { uri: FILE1_URI, range: { start: { line: 2, character: 8 }, end: { line: 2, character: 13 } } },
    ];
    const calls = captureLspVersionCalls();
    // Hold the FIRST references answer so a keystroke lands while it is in flight.
    const recordAndAnswer = mockInvoke.getMockImplementation()!;
    let answerFirst!: () => void;
    const firstHeld = new Promise<void>((resolve) => {
      answerFirst = resolve;
    });
    const askedAt: Array<{ line: number; character: number }> = [];
    mockInvoke.mockImplementation(async (cmd: string, args: any) => {
      const answer = recordAndAnswer(cmd, args);
      if ((args as any)?.method !== 'textDocument/references') return answer;
      askedAt.push(JSON.parse((args as any).params).position);
      if (askedAt.length === 1) {
        await firstHeld;
        return JSON.stringify(STALE) as any;
      }
      return JSON.stringify(FRESH) as any;
    });
    const onShowReferences = vi.fn();

    render(() => <Editor store={store} onShowReferences={onShowReferences} />);
    const view = getEditorView(screen.getByTestId('editor-container'));
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });

    // Nothing pending, so the question goes out at once, about version 1.
    view.dispatch({ selection: { anchor: file1.content.indexOf('width') } });
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F12', shiftKey: true, bubbles: true }),
    );
    await vi.waitFor(() => expect(askedAt).toHaveLength(1));

    // Typed above the cursor while the answer is in flight; its debounced
    // didChange has NOT gone out.
    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    answerFirst();
    await vi.waitFor(() => expect(onShowReferences).toHaveBeenCalled());

    expect(askedAt).toEqual([
      { line: 1, character: 8 },
      { line: 2, character: 8 },
    ]);
    expect(onShowReferences).toHaveBeenCalledTimes(1);
    expect(onShowReferences.mock.calls[0][0]).toEqual([
      expect.objectContaining({ uri: FILE1_URI, line: 2, character: 8 }),
    ]);

    // The mid-flight edit reached the server as version 2 before it was re-asked.
    const editSent = lastCallFor(calls, 'textDocument/didChange', FILE1_URI);
    expect(editSent?.version).toBe(2);
    const referencesAt = calls.flatMap((c, i) => (c.method === 'textDocument/references' ? [i] : []));
    expect(calls.indexOf(editSent!)).toBeLessThan(referencesAt[1]);
  });

  it('a key held behind its flush does not run against a file switched to meanwhile', async () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls({ 'textDocument/references': [] });
    // Hold the flushed didChange unanswered so a file switch lands inside its window.
    const answerDidChange = holdAnswersTo('textDocument/didChange');

    render(() => <Editor store={store} />);
    const view = getEditorView(screen.getByTestId('editor-container'));
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE1_URI)).toBeDefined();
    });

    view.dispatch({ changes: { from: 0, insert: '// edit\n' } });
    view.contentDOM.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'F12', shiftKey: true, bubbles: true }),
    );
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didChange', FILE1_URI)).toBeDefined();
    });

    store.setActiveFile(file2.path);
    await vi.waitFor(() => {
      expect(lastCallFor(calls, 'textDocument/didOpen', FILE2_URI)).toBeDefined();
    });
    answerDidChange();
    for (let i = 0; i < 10; i++) await Promise.resolve();

    // The key asked about file1's text; the view now shows file2, whose cursor
    // and URI the command would read instead.
    expect(calls.some((c) => c.method === 'textDocument/references')).toBe(false);
  });
});

// ---------------------------------------------------------------------------
// LSP bootstrap racing a file switch or an unmount (task 7512)
// ---------------------------------------------------------------------------
//
// Same wire-level stance as the 7118 block. `initialize` is held unanswered so
// the user acts inside the bootstrap window.

describe('Editor LSP bootstrap racing a file switch or unmount (task 7512)', () => {
  const docCalls = (calls: LspVersionCall[]) =>
    calls.filter((c) => c.method === 'textDocument/didOpen' || c.method === 'textDocument/didClose');

  /** The LSP lifecycle: `initialized` goes out before any document notification. */
  const expectInitializedBeforeDocuments = (calls: LspVersionCall[]) => {
    const initializedAt = calls.findIndex((c) => c.method === 'initialized');
    expect(initializedAt).toBeGreaterThan(-1);
    const early = calls.slice(0, initializedAt).filter((c) => c.method.startsWith('textDocument/'));
    expect(early).toEqual([]);
  };

  it('a file switch before initialize resolves opens each document with its own text and its own version sequence', async () => {
    const store = setupStore([file1, file2]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls();
    const answerInitialize = holdAnswersTo('initialize');

    // The user switches file while initialize is unanswered.
    render(() => <Editor store={store} />);
    store.setActiveFile(file2.path);
    answerInitialize();
    await vi.waitFor(() => expect(docCalls(calls)).toHaveLength(3));
    for (let i = 0; i < 10; i++) await Promise.resolve();

    // The bootstrap opens file1 as mounted; the switch then closes it and opens file2.
    expect(docCalls(calls)).toEqual([
      { method: 'textDocument/didOpen', uri: FILE1_URI, version: 1, text: file1.content },
      { method: 'textDocument/didClose', uri: FILE1_URI },
      { method: 'textDocument/didOpen', uri: FILE2_URI, version: 1, text: file2.content },
    ]);
    expectInitializedBeforeDocuments(calls);

    // Switching back reopens file1 as a fresh sequence, not a continuation.
    store.setActiveFile(file1.path);
    await vi.waitFor(() => expect(docCalls(calls)).toHaveLength(5));
    expect(docCalls(calls)[4]).toEqual({
      method: 'textDocument/didOpen',
      uri: FILE1_URI,
      version: 1,
      text: file1.content,
    });
  });

  it('unmount before initialize resolves leaves no document open on the server', async () => {
    const store = setupStore([file1]);
    store.setActiveFile(file1.path);
    const calls = captureLspVersionCalls();
    const answerInitialize = holdAnswersTo('initialize');

    // The editor goes away while initialize is unanswered.
    const { unmount } = render(() => <Editor store={store} />);
    unmount();
    answerInitialize();
    // Cleanup's close is the queue's tail, so once it is out every earlier notification is too.
    await vi.waitFor(() => expect(lastCallFor(calls, 'textDocument/didClose', FILE1_URI)).toBeDefined());

    // Whatever the bootstrap sent, the server is left holding nothing.
    expect(documentsLeftOpen(calls)).toEqual([]);
    expectInitializedBeforeDocuments(calls);
  });
});
