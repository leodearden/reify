import { describe, it, expect } from 'vitest';
import {
  countErrorNodes,
  countNodesNamed,
  nodeNamesSpanning,
  sourceOfNodeNamed,
} from './lezerProbeHelpers';

/**
 * The member line `purpose Name(args)` on the GUI Lezer grammar, mirroring
 * grammar.js `purpose_application` (instances-on-the-core PRD, D2). Shapes are
 * pinned by node name, span and count, never by an error count alone.
 */

const LINE = 'purpose robust(self)';

describe('reify.grammar — the purpose application member', () => {
  it.each([
    ['a structure body', `structure def Rig {\n  ${LINE}\n}`],
    ['an occurrence body', `occurrence def Run {\n  ${LINE}\n}`],
    ['a where block', `structure def Rig {\n  where thick {\n    ${LINE}\n  }\n}`],
    [
      "a where block's else",
      `structure def Rig {\n  where thick {\n    param a : Real = 1\n  } else {\n    ${LINE}\n  }\n}`,
    ],
    ["a sub's braces", `structure def Rig {\n  sub b : Bracket { ${LINE} }\n}`],
    ['a purpose body', `purpose outer(subject : Structure) {\n  ${LINE}\n}`],
    ['a trait body', `trait T {\n  param t : Length\n  ${LINE}\n}`],
    [
      'a structure nested in a purpose',
      `purpose outer(subject : Structure) {\n  structure def Inner {\n    ${LINE}\n  }\n}`,
    ],
  ])('is one member of %s', (_where, src) => {
    expect(countErrorNodes(src)).toBe(0);
    expect(countNodesNamed(src, 'PurposeApplication')).toBe(1);
    expect(sourceOfNodeNamed(src, 'PurposeApplication')).toBe(LINE);
  });

  it.each([
    'purpose robust(self)',
    'purpose robust(self.bracket)',
    'purpose robust(self.vents[2])',
    'purpose thin_below(subject: self.b, limit: 6mm)',
    'purpose impossible()',
  ])('reads `%s` as a call-shaped application', (line) => {
    const src = `structure def Rig {\n  ${line}\n}`;
    expect(countErrorNodes(src)).toBe(0);
    expect(countNodesNamed(src, 'PurposeApplication')).toBe(1);
    expect(sourceOfNodeNamed(src, 'PurposeApplication')).toBe(line);
  });

  it('takes a trailing where as its guard', () => {
    const line = 'purpose quiet(self.fan) where needs_fan';
    const src = `structure def Rig {\n  ${line}\n}`;
    expect(countErrorNodes(src)).toBe(0);
    expect(sourceOfNodeNamed(src, 'PurposeApplication')).toBe(line);
    expect(nodeNamesSpanning(src, 'where needs_fan')).toEqual(['WhereClause']);
    expect(countNodesNamed(src, 'GuardedBlock')).toBe(0);
  });

  it('leaves a where block on the next line as its own member', () => {
    const src = `structure def Rig {\n  ${LINE}\n  where thick { let x = 1mm }\n}`;
    expect(countErrorNodes(src)).toBe(0);
    expect(countNodesNamed(src, 'PurposeApplication')).toBe(1);
    expect(sourceOfNodeNamed(src, 'PurposeApplication')).toBe(LINE);
    expect(countNodesNamed(src, 'GuardedBlock')).toBe(1);
    expect(sourceOfNodeNamed(src, 'GuardedBlock')).toBe('where thick { let x = 1mm }');
    expect(countNodesNamed(src, 'WhereClause')).toBe(0);
  });

  it('keeps a top-level purpose with a body a declaration', () => {
    const src = 'purpose P(subject : Structure) { constraint subject.t > 1mm }';
    expect(countErrorNodes(src)).toBe(0);
    expect(countNodesNamed(src, 'PurposeDeclaration')).toBe(1);
    expect(countNodesNamed(src, 'PurposeApplication')).toBe(0);
  });
});
