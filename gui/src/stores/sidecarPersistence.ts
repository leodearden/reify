/**
 * View state persistence via the sidecar file layer.
 *
 * Wraps the Tauri bridge's `readViewSidecar` / `writeViewSidecar` IPC commands
 * with an application-level type guard so callers receive a validated
 * `PersistentViewState` or `null` — not raw wire data.
 *
 * Load priority (per design decision):
 *   sidecar (.ri.views.json) > localStorage > defaults
 */

import { readViewSidecar, writeViewSidecar } from '../bridge';
import type { PersistentViewState } from '../types';
import { isPersistentViewState, PERSISTENT_VIEW_STATE_VERSION } from './persistentViewState';

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/**
 * Read the view sidecar file for `riPath` (`{riPath}.views.json`).
 *
 * Returns `null` when:
 * - The sidecar file does not exist (bridge returns null)
 * - The payload fails the type guard (wire-format drift, schema mismatch)
 *
 * Rejects when the bridge reports an I/O or parse error (e.g. malformed JSON).
 */
export async function loadSidecar(riPath: string): Promise<PersistentViewState | null> {
  const raw = await readViewSidecar(riPath);
  if (raw === null) return null;
  if (!isPersistentViewState(raw)) {
    // Emit a diagnostic when a version field is present but wrong — most
    // commonly a legacy v1 sidecar left over from before the schema bump.
    const maybeVersion = (raw as unknown as Record<string, unknown>)['version'];
    if (maybeVersion !== undefined) {
      console.warn(
        `[sidecarPersistence] Discarding sidecar for "${riPath}": ` +
          `legacy schema version ${JSON.stringify(maybeVersion)} (expected ${JSON.stringify(PERSISTENT_VIEW_STATE_VERSION)}). ` +
          `Falling back to defaults.`,
      );
    }
    return null;
  }
  return raw;
}

/**
 * Write the view sidecar file for `riPath` (`{riPath}.views.json`).
 *
 * Rejects when the bridge reports an error (e.g. disk full, I/O failure).
 */
export async function saveSidecar(riPath: string, state: PersistentViewState): Promise<void> {
  await writeViewSidecar(riPath, state);
}
