import { describe, it, expect } from 'vitest';
import {
  isPersistentViewState,
  PERSISTENT_VIEW_STATE_VERSION,
} from '../stores/persistentViewState';

const base = {
  version: PERSISTENT_VIEW_STATE_VERSION,
  activeViewId: 'auto:default',
  userViews: [],
  explicit: {},
  viewportCameras: {},
  timestamp: '2026-01-01T00:00:00.000Z',
};

function without(key: keyof typeof base): Record<string, unknown> {
  const payload: Record<string, unknown> = { ...base };
  delete payload[key];
  return payload;
}

interface GuardCase {
  name: string;
  payload: unknown;
}

const accepted: readonly GuardCase[] = [
  { name: 'a payload without viewportLayout and splitRatio (missing-field tolerance)', payload: base },
  {
    name: 'a payload with viewportLayout and splitRatio',
    payload: {
      ...base,
      viewportLayout: { 'design-main': { sizeWeight: 1, forceExpanded: false } },
      splitRatio: 0.5,
    },
  },
  { name: 'version written as the on-disk literal "2"', payload: { ...base, version: '2' } },
];

const rejected: readonly GuardCase[] = [
  { name: 'null', payload: null },
  { name: 'a string', payload: 'persisted' },
  { name: 'a number', payload: 2 },
  { name: 'an array', payload: [] },
  { name: 'version missing', payload: without('version') },
  { name: 'legacy version "1"', payload: { ...base, version: '1' } },
  { name: 'version as the number 2 (strict equality, no coercion)', payload: { ...base, version: 2 } },
  { name: 'activeViewId missing', payload: without('activeViewId') },
  { name: 'activeViewId as a number', payload: { ...base, activeViewId: 7 } },
  { name: 'userViews missing', payload: without('userViews') },
  { name: 'userViews as a string', payload: { ...base, userViews: 'wrong' } },
  { name: 'explicit null', payload: { ...base, explicit: null } },
  { name: 'explicit as an array', payload: { ...base, explicit: [] } },
  { name: 'explicit missing', payload: without('explicit') },
  { name: 'viewportCameras null', payload: { ...base, viewportCameras: null } },
  { name: 'viewportCameras as an array', payload: { ...base, viewportCameras: [] } },
  { name: 'viewportCameras missing', payload: without('viewportCameras') },
  { name: 'timestamp missing', payload: without('timestamp') },
  { name: 'timestamp as a number', payload: { ...base, timestamp: 1767225600000 } },
  { name: 'viewportLayout as an array', payload: { ...base, viewportLayout: [] } },
  { name: 'viewportLayout null', payload: { ...base, viewportLayout: null } },
  { name: 'viewportLayout as a string', payload: { ...base, viewportLayout: 'x' } },
  { name: 'splitRatio as a string', payload: { ...base, splitRatio: '0.5' } },
];

describe('isPersistentViewState', () => {
  it.each(accepted)('accepts $name', ({ payload }) => {
    expect(isPersistentViewState(payload)).toBe(true);
  });

  it.each(rejected)('rejects $name', ({ payload }) => {
    expect(isPersistentViewState(payload)).toBe(false);
  });
});
