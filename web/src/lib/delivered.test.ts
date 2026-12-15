import { describe, expect, it } from 'vitest';
import { deliveredLabel, deliveredMeaning, handedOverBy, senderName } from './delivered';
import type { Facts } from './types';

describe('delivered prompts', () => {
  it('names the kind and the sender', () => {
    expect(deliveredLabel({ kind: 'handoff', name: 'coordinator' })).toBe('맡긴 일 · Claude 앱 대화');
    expect(deliveredLabel({ kind: 'report', name: '측정' })).toBe('세션 보고 · 측정');
    expect(deliveredLabel({ kind: 'task' })).toBe('작업 알림');
    expect(deliveredLabel({ kind: 'later-kind' })).toBe('전달됨');
    expect(deliveredMeaning({ kind: 'waiting' })).toContain('답을 기다리고');
    expect(senderName(undefined)).toBe('');
  });

  it('tells a session another one started by its first prompt', () => {
    const facts = (prompts: Facts['prompts']) => ({ prompts }) as Facts;
    expect(handedOverBy(facts([{ ts: 't', text: '일', from: { kind: 'handoff', name: 'x' } }]))).toEqual({ kind: 'handoff', name: 'x' });
    expect(handedOverBy(facts([{ ts: 't', text: '일' }, { ts: 't', text: '일', from: { kind: 'handoff' } }]))).toBeNull();
    expect(handedOverBy(facts([{ ts: 't', text: '끝', from: { kind: 'task' } }]))).toBeNull();
    expect(handedOverBy(null)).toBeNull();
  });
});
