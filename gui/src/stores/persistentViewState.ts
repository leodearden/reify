/**
 * Runtime schema guard for `PersistentViewState`, shared by the localStorage
 * layer (viewPersistence.ts) and the sidecar layer (sidecarPersistence.ts).
 */

import type { PersistentViewState } from '../types';

/** The schema version every persisted view state must carry. */
export const PERSISTENT_VIEW_STATE_VERSION: PersistentViewState['version'] = '2';

/**
 * Runtime type-guard for a `PersistentViewState` read from persistence.
 * Checks required fields and their types; returns false on any mismatch.
 */
export function isPersistentViewState(value: unknown): value is PersistentViewState {
  if (typeof value !== 'object' || value === null) return false;
  const v = value as Record<string, unknown>;

  if (v['version'] !== PERSISTENT_VIEW_STATE_VERSION) return false;
  if (typeof v['activeViewId'] !== 'string') return false;
  if (!Array.isArray(v['userViews'])) return false;
  if (typeof v['explicit'] !== 'object' || v['explicit'] === null || Array.isArray(v['explicit']))
    return false;
  if (
    typeof v['viewportCameras'] !== 'object' ||
    v['viewportCameras'] === null ||
    Array.isArray(v['viewportCameras'])
  )
    return false;
  if (typeof v['timestamp'] !== 'string') return false;
  // viewportLayout and splitRatio are optional — validate WHEN PRESENT only
  // (missing-field tolerance keeps old v2 layouts valid).
  if ('viewportLayout' in v) {
    if (
      typeof v['viewportLayout'] !== 'object' ||
      v['viewportLayout'] === null ||
      Array.isArray(v['viewportLayout'])
    )
      return false;
  }
  if ('splitRatio' in v) {
    if (typeof v['splitRatio'] !== 'number') return false;
  }

  return true;
}
