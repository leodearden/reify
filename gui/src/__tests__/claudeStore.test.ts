import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { createClaudeStore } from '../stores/claudeStore';
import type { AssistantMessage, ChatMessage, SystemMessage } from '../stores/claudeStore';
import type { OutboundMessage } from '../../sidecar/src/types';

describe('claudeStore', () => {
  function makeStore(overrides?: {
    onSend?: ReturnType<typeof vi.fn>;
    onAbort?: ReturnType<typeof vi.fn>;
    onPermissionDecision?: ReturnType<typeof vi.fn>;
    onClearSession?: ReturnType<typeof vi.fn>;
  }) {
    const onSend = overrides?.onSend ?? vi.fn();
    const onAbort = overrides?.onAbort ?? vi.fn();
    const onPermissionDecision = overrides?.onPermissionDecision ?? vi.fn();
    const onClearSession = overrides?.onClearSession ?? vi.fn();
    return {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      ...createClaudeStore({ onSend, onAbort, onPermissionDecision, onClearSession } as any),
      onSend,
      onAbort,
      onPermissionDecision,
      onClearSession,
    };
  }

  // ─── rAF mock helpers ──────────────────────────────────────────────────────
  // Shared lifecycle: capture originals, install `impl` as the rAF mock with
  // a no-op cancelAnimationFrame stub, and restore both in afterEach.
  function installRAFMock(impl: (cb: FrameRequestCallback) => number): void {
    let origRAF: typeof globalThis.requestAnimationFrame;
    let origCancelRAF: typeof globalThis.cancelAnimationFrame;

    beforeEach(() => {
      origRAF = globalThis.requestAnimationFrame;
      origCancelRAF = globalThis.cancelAnimationFrame;
      globalThis.requestAnimationFrame = impl;
      globalThis.cancelAnimationFrame = () => {};
    });

    afterEach(() => {
      globalThis.requestAnimationFrame = origRAF;
      globalThis.cancelAnimationFrame = origCancelRAF;
    });
  }

  // Install a synchronous rAF mock for the enclosing describe block.
  // Each requestAnimationFrame call fires its callback immediately, then
  // returns null so rafHandle stays null — allowing multiple consecutive
  // scheduleFlush calls within the same test to each flush synchronously.
  function withSynchronousRAF(): void {
    installRAFMock((cb: FrameRequestCallback) => {
      cb(performance.now());
      return null as unknown as number;
    });
  }

  // Install a queued rAF mock for the enclosing describe block.
  // Callbacks are stored; tests fire them manually via `raf.callbacks[i]()`.
  function withQueuedRAF(): { readonly callbacks: Array<() => void> } {
    let rafCallbacks: Array<() => void> = [];

    beforeEach(() => {
      rafCallbacks = [];
    });

    installRAFMock((cb: FrameRequestCallback) => {
      const id = rafCallbacks.length + 1;
      rafCallbacks.push(() => cb(performance.now()));
      return id;
    });

    return { get callbacks() { return rafCallbacks; } };
  }
  // ──────────────────────────────────────────────────────────────────────────

  describe('initial state', () => {
    it('has sessionStatus="idle"', () => {
      const { state } = makeStore();
      expect(state.sessionStatus).toBe('idle');
    });

    it('has empty messages array', () => {
      const { state } = makeStore();
      expect(state.messages).toEqual([]);
    });

    it('has currentMessageId=null', () => {
      const { state } = makeStore();
      expect(state.currentMessageId).toBeNull();
    });
  });

  describe('handleOutboundMessage', () => {
    it('Ready event keeps idle state', () => {
      const { state, handleOutboundMessage } = makeStore();
      handleOutboundMessage({ type: 'ready' } as OutboundMessage);
      expect(state.sessionStatus).toBe('idle');
    });

    it('TextDelta accumulates responseText on current assistant message', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      handleOutboundMessage({ type: 'text_delta', id: state.currentMessageId!, content: 'Hello' } as OutboundMessage);
      // Flush rAF
      handleOutboundMessage({ type: 'done', id: state.currentMessageId! } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant');
      expect(assistantMsg).toBeTruthy();
      expect(assistantMsg!.responseText).toBe('Hello');
    });

    it('TextDelta sets sessionStatus to "responding"', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      handleOutboundMessage({ type: 'text_delta', id: state.currentMessageId!, content: 'Hi' } as OutboundMessage);
      expect(state.sessionStatus).toBe('responding');
    });

    it('ThinkingDelta accumulates thinkingText', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      handleOutboundMessage({ type: 'thinking_delta', id: state.currentMessageId!, content: 'Let me think...' } as OutboundMessage);
      // Flush via done
      handleOutboundMessage({ type: 'done', id: state.currentMessageId! } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant');
      expect(assistantMsg!.thinkingText).toBe('Let me think...');
    });

    it('ThinkingDelta sets sessionStatus to "thinking"', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      handleOutboundMessage({ type: 'thinking_delta', id: state.currentMessageId!, content: 'hmm' } as OutboundMessage);
      expect(state.sessionStatus).toBe('thinking');
    });

    it('ToolCall adds ToolCallInfo with status="pending"', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: { entity: 'box1' },
      } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant');
      expect(assistantMsg!.toolCalls).toHaveLength(1);
      expect(assistantMsg!.toolCalls[0].toolName).toBe('reify_get_parameters');
      expect(assistantMsg!.toolCalls[0].status).toBe('pending');
    });

    it('ToolCall sets sessionStatus to "tool-calling"', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      handleOutboundMessage({
        type: 'tool_call',
        id: state.currentMessageId!,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: {},
      } as OutboundMessage);
      expect(state.sessionStatus).toBe('tool-calling');
    });

    it('ToolResult updates matching tool call status to "complete" and stores result', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: {},
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: [{ name: 'width', value: 10 }],
      } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant');
      expect(assistantMsg!.toolCalls[0].status).toBe('complete');
      expect(assistantMsg!.toolCalls[0].result).toEqual([{ name: 'width', value: 10 }]);
    });

    it('Done marks assistant message complete and sets sessionStatus="idle"', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'Hi' } as OutboundMessage);
      handleOutboundMessage({ type: 'done', id: msgId } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant');
      expect(assistantMsg!.complete).toBe(true);
      expect(state.sessionStatus).toBe('idle');
    });

    it('ErrorMessage sets error on assistant message and sets sessionStatus="idle"', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({
        type: 'error',
        id: msgId,
        message: 'Rate limit exceeded',
      } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant');
      expect(assistantMsg!.error).toBe('Rate limit exceeded');
      expect(state.sessionStatus).toBe('idle');
    });

    it('error while mid-thinking sets BOTH complete and thinkingComplete to true (regression: stuck throbber)', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      // Simulate being mid-thinking when error fires
      handleOutboundMessage({ type: 'thinking_delta', id: msgId, content: 'Let me think...' } as OutboundMessage);
      handleOutboundMessage({
        type: 'error',
        id: msgId,
        message: 'Something went wrong',
      } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      expect(assistantMsg.complete).toBe(true);
      expect(assistantMsg.thinkingComplete).toBe(true);
    });
  });

  describe('sendMessage', () => {
    it('adds a user ChatMessage to messages', () => {
      const { state, sendMessage } = makeStore();
      sendMessage('hello world', {});
      const userMsg = state.messages.find((m) => m.role === 'user');
      expect(userMsg).toBeTruthy();
      expect(userMsg!.text).toBe('hello world');
    });

    it('sets currentMessageId', () => {
      const { state, sendMessage } = makeStore();
      sendMessage('hello', {});
      expect(state.currentMessageId).not.toBeNull();
    });

    it('calls onSend callback with message text and context', () => {
      const onSend = vi.fn();
      const { sendMessage } = makeStore({ onSend });
      const ctx = { selectedEntity: 'box1' };
      sendMessage('hello', ctx);
      expect(onSend).toHaveBeenCalledTimes(1);
      expect(onSend).toHaveBeenCalledWith(expect.any(String), 'hello', ctx);
    });

    it('hands onSend a distinct turn id per send, each the id its assistant message is filed under', () => {
      const onSend = vi.fn();
      const { state, sendMessage } = makeStore({ onSend });
      sendMessage('first', {});
      sendMessage('second', {});
      const sentIds = onSend.mock.calls.map(([id]) => id as string);
      expect(sentIds).toHaveLength(2);
      expect(sentIds[0]).not.toBe(sentIds[1]);
      const assistantIds = state.messages.filter((m) => m.role === 'assistant').map((m) => m.id);
      expect(assistantIds).toEqual(sentIds);
    });

    it('creates an assistant message shell after user message', () => {
      const { state, sendMessage } = makeStore();
      sendMessage('hello', {});
      expect(state.messages).toHaveLength(2);
      expect(state.messages[0].role).toBe('user');
      expect(state.messages[1].role).toBe('assistant');
    });
  });

  describe('claudeAbort', () => {
    it('calls onAbort callback', () => {
      const onAbort = vi.fn();
      const { claudeAbort } = makeStore({ onAbort });
      claudeAbort();
      expect(onAbort).toHaveBeenCalledTimes(1);
    });

    it('sets sessionStatus to "idle"', () => {
      const { state, sendMessage, claudeAbort } = makeStore();
      sendMessage('hello', {});
      claudeAbort();
      expect(state.sessionStatus).toBe('idle');
    });

    it('marks in-flight assistant message complete and thinkingComplete on abort (regression: stuck throbber/cursor)', () => {
      const { state, sendMessage, handleOutboundMessage, claudeAbort } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      // Simulate mid-thinking when abort fires
      handleOutboundMessage({ type: 'thinking_delta', id: msgId, content: 'thinking...' } as OutboundMessage);
      claudeAbort();
      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      expect(assistantMsg.complete).toBe(true);
      expect(assistantMsg.thinkingComplete).toBe(true);
    });

    it('claudeAbort with no in-flight message is a safe no-op (does not throw, leaves messages unchanged)', () => {
      const { state, claudeAbort } = makeStore();
      // No sendMessage called — currentMessageId is null
      expect(() => claudeAbort()).not.toThrow();
      expect(state.messages).toHaveLength(0);
    });
  });

  describe('clearSession', () => {
    it('resets messages to empty array', () => {
      const { state, sendMessage, clearSession } = makeStore();
      sendMessage('hello', {});
      expect(state.messages.length).toBeGreaterThan(0);
      clearSession();
      expect(state.messages).toEqual([]);
    });

    it('calls onClearSession once, with no arguments, after the local reset', () => {
      let messagesWhenCalled: number | undefined;
      const onClearSession = vi.fn(() => {
        messagesWhenCalled = store.state.messages.length;
      });
      const store = makeStore({ onClearSession });
      store.sendMessage('hello', {});
      store.clearSession();
      expect(onClearSession).toHaveBeenCalledTimes(1);
      expect(onClearSession).toHaveBeenCalledWith();
      expect(messagesWhenCalled).toBe(0);
    });
  });

  describe('canClearSession', () => {
    function send(store: ReturnType<typeof makeStore>, text: string): string {
      store.sendMessage(text, {});
      return store.state.currentMessageId!;
    }

    it('is false on an empty transcript', () => {
      expect(makeStore().canClearSession()).toBe(false);
    });

    it('is false from sendMessage until that turn’s done, then true', () => {
      const store = makeStore();
      const id = send(store, 'hi');
      expect(store.canClearSession()).toBe(false);
      store.handleOutboundMessage({ type: 'done', id } as OutboundMessage);
      expect(store.canClearSession()).toBe(true);
    });

    it('a terminal error for the turn settles it too', () => {
      const store = makeStore();
      const id = send(store, 'hi');
      store.handleOutboundMessage({ type: 'error', id, message: 'boom' } as OutboundMessage);
      expect(store.canClearSession()).toBe(true);
    });

    it('stays false after claudeAbort until the aborted turn’s terminal arrives', () => {
      const store = makeStore();
      const id = send(store, 'hi');
      store.claudeAbort();
      expect(store.canClearSession()).toBe(false);
      store.handleOutboundMessage({ type: 'done', id } as OutboundMessage);
      expect(store.canClearSession()).toBe(true);
    });

    it('the aborted turn’s late done does not settle the turn sent after it', () => {
      const store = makeStore();
      const abortedId = send(store, 'first');
      store.claudeAbort();
      const nextId = send(store, 'second');
      store.handleOutboundMessage({ type: 'done', id: abortedId } as OutboundMessage);
      expect(store.canClearSession()).toBe(false);
      store.handleOutboundMessage({ type: 'done', id: nextId } as OutboundMessage);
      expect(store.canClearSession()).toBe(true);
    });

    it('a sidecar crash settles the in-flight turn', () => {
      const store = makeStore();
      send(store, 'hi');
      store.handleSidecarCrashed('sidecar exited unexpectedly');
      expect(store.canClearSession()).toBe(true);
    });

    it('clearSession settles the turn it discards', () => {
      const store = makeStore();
      send(store, 'hi');
      store.clearSession();
      store.addSystemMessage('auth', 'Authentication required.');
      expect(store.canClearSession()).toBe(true);
    });
  });

  describe('failTurn', () => {
    it('seals the turn’s assistant message with the error and settles the turn', () => {
      const store = makeStore();
      store.sendMessage('hi', {});
      const id = store.state.currentMessageId!;
      store.failTurn(id, 'sidecar failed to spawn');
      const reply = store.state.messages.find((m) => m.role === 'assistant' && m.id === id) as AssistantMessage;
      expect(reply.complete).toBe(true);
      expect(reply.thinkingComplete).toBe(true);
      expect(reply.error).toBe('sidecar failed to spawn');
      expect(store.canClearSession()).toBe(true);
    });

    it('leaves a turn sent after the failed one in flight', () => {
      const store = makeStore();
      store.sendMessage('first', {});
      const failedId = store.state.currentMessageId!;
      store.sendMessage('second', {});
      store.failTurn(failedId, 'refused');
      expect(store.canClearSession()).toBe(false);
    });
  });

  describe('clearSession, then a late delta from the aborted turn', () => {
    withSynchronousRAF();

    it('drops the late delta instead of prepending it to the next reply', () => {
      const store = makeStore();
      store.sendMessage('first', {});
      const abortedId = store.state.currentMessageId!;
      store.handleOutboundMessage({ type: 'text_delta', id: abortedId, content: 'Hel' } as OutboundMessage);
      store.claudeAbort();
      store.clearSession();

      store.handleOutboundMessage({ type: 'text_delta', id: abortedId, content: 'STALE' } as OutboundMessage);
      store.handleOutboundMessage({ type: 'done', id: abortedId } as OutboundMessage);

      store.sendMessage('second', {});
      const freshId = store.state.currentMessageId!;
      store.handleOutboundMessage({ type: 'text_delta', id: freshId, content: 'fresh' } as OutboundMessage);

      const reply = store.state.messages.find((m) => m.role === 'assistant' && m.id === freshId) as AssistantMessage;
      expect(reply.responseText).toBe('fresh');
    });
  });

  describe('tool_result FIFO matching', () => {
    it('resolves sequential same-tool calls in order', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      // Two tool_call events with the same tool_name but distinct tool_use_ids
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: { entity: 'box1' },
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-2',
        tool_name: 'reify_get_parameters',
        tool_input: { entity: 'box2' },
      } as OutboundMessage);

      // Two tool_result events with the same tool_name but different results
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: [{ name: 'width', value: 10 }],
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: [{ name: 'height', value: 20 }],
      } as OutboundMessage);

      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      expect(assistantMsg.toolCalls[0].status).toBe('complete');
      expect(assistantMsg.toolCalls[0].result).toEqual([{ name: 'width', value: 10 }]);
      expect(assistantMsg.toolCalls[1].status).toBe('complete');
      expect(assistantMsg.toolCalls[1].result).toEqual([{ name: 'height', value: 20 }]);
    });

    it('does not re-update an already-completed tool call', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: { entity: 'box1' },
      } as OutboundMessage);

      // Complete it
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: 'first result',
      } as OutboundMessage);

      // Send another result with same tool_name — should not overwrite
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: 'second result',
      } as OutboundMessage);

      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      expect(assistantMsg.toolCalls[0].result).toBe('first result');
    });

    it('tool calls have locally-unique IDs', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: {},
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-2',
        tool_name: 'reify_get_parameters',
        tool_input: {},
      } as OutboundMessage);

      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      expect(assistantMsg.toolCalls[0].id).not.toBe(assistantMsg.toolCalls[1].id);
    });

    it('mixed tool names still match correctly', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      // Send: A, B, A — each with a unique tool_use_id
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-1',
        tool_name: 'reify_get_parameters',
        tool_input: { entity: 'box1' },
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-2',
        tool_name: 'reify_update_source',
        tool_input: { code: 'x' },
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_call',
        id: msgId,
        tool_use_id: 'tuid-3',
        tool_name: 'reify_get_parameters',
        tool_input: { entity: 'box2' },
      } as OutboundMessage);

      // Results: B, A, A
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_update_source',
        result: 'source updated',
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: 'params-box1',
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'tool_result',
        id: msgId,
        tool_name: 'reify_get_parameters',
        result: 'params-box2',
      } as OutboundMessage);

      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      // toolCalls[0] = get_parameters (box1) → params-box1
      expect(assistantMsg.toolCalls[0].result).toBe('params-box1');
      // toolCalls[1] = update_source → source updated
      expect(assistantMsg.toolCalls[1].result).toBe('source updated');
      // toolCalls[2] = get_parameters (box2) → params-box2
      expect(assistantMsg.toolCalls[2].result).toBe('params-box2');
      // All complete
      expect(assistantMsg.toolCalls.every((tc: any) => tc.status === 'complete')).toBe(true);
    });
  });

  describe('rAF delta batching', () => {
    const raf = withQueuedRAF();

    it('buffers multiple text_delta events and flushes on rAF', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      // Send 10 text deltas synchronously
      for (let i = 0; i < 10; i++) {
        handleOutboundMessage({ type: 'text_delta', id: msgId, content: `w${i}` } as OutboundMessage);
      }

      // Before rAF fires, responseText should still be empty
      const assistantBefore = state.messages.find((m) => m.role === 'assistant');
      expect(assistantBefore!.responseText).toBe('');

      // Fire the rAF callback
      raf.callbacks[0]();

      // Now all 10 deltas should be concatenated
      const assistantAfter = state.messages.find((m) => m.role === 'assistant');
      expect(assistantAfter!.responseText).toBe('w0w1w2w3w4w5w6w7w8w9');
    });

    it('flushes immediately on done event without waiting for rAF', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'partial' } as OutboundMessage);
      handleOutboundMessage({ type: 'done', id: msgId } as OutboundMessage);

      // Text should be flushed immediately despite rAF not having fired
      const assistant = state.messages.find((m) => m.role === 'assistant');
      expect(assistant!.responseText).toBe('partial');
      expect(assistant!.complete).toBe(true);
    });

    it('clears pending buffer on abort', () => {
      const { state, sendMessage, handleOutboundMessage, claudeAbort } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'partial' } as OutboundMessage);
      claudeAbort();

      // Fire rAF — should not flush anything since buffer was cleared
      if (raf.callbacks.length > 0) raf.callbacks[0]();

      const assistant = state.messages.find((m) => m.role === 'assistant');
      expect(assistant!.responseText).toBe('');
    });

    it('handles 200 text_delta events in rapid succession — single flush concatenates all', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      // Send 200 deltas synchronously (high token rate)
      const expected = Array.from({ length: 200 }, (_, i) => `t${i}`).join('');
      for (let i = 0; i < 200; i++) {
        handleOutboundMessage({ type: 'text_delta', id: msgId, content: `t${i}` } as OutboundMessage);
      }

      // Before rAF fires, responseText should still be empty (all buffered)
      const assistantBefore = state.messages.find((m) => m.role === 'assistant');
      expect(assistantBefore!.responseText).toBe('');

      // Fire a single rAF — all 200 deltas should be flushed in one update
      expect(raf.callbacks).toHaveLength(1);
      raf.callbacks[0]();

      const assistantAfter = state.messages.find((m) => m.role === 'assistant');
      expect(assistantAfter!.responseText).toBe(expected);
    });
  });

  describe('system messages', () => {
    it('addSystemMessage adds a message with role="system" to messages array', () => {
      const { state, addSystemMessage } = makeStore();
      addSystemMessage('network', 'Connection failed.');
      expect(state.messages).toHaveLength(1);
      expect(state.messages[0].role).toBe('system');
    });

    it('system message has errorType and text fields', () => {
      const { state, addSystemMessage } = makeStore();
      addSystemMessage('auth', 'Please authenticate.');
      const msg = state.messages[0] as any;
      expect(msg.errorType).toBe('auth');
      expect(msg.text).toBe('Please authenticate.');
    });

    it('system messages appear in correct position in timeline (after the last message)', () => {
      const { state, sendMessage, handleOutboundMessage, addSystemMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({ type: 'done', id: msgId } as OutboundMessage);
      addSystemMessage('network', 'Connection lost.');
      expect(state.messages).toHaveLength(3); // user + assistant + system
      expect(state.messages[2].role).toBe('system');
    });

    it('error OutboundMessage with auth-pattern text adds a classified system message automatically', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({
        type: 'error',
        id: msgId,
        message: 'Authentication failed: 401 Unauthorized',
      } as OutboundMessage);
      const systemMsgs = state.messages.filter((m) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
      expect((systemMsgs[0] as any).errorType).toBe('auth');
    });

    it('error OutboundMessage with rate-limit pattern adds rate-limit system message', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({
        type: 'error',
        id: msgId,
        message: 'Rate limit exceeded (429)',
      } as OutboundMessage);
      const systemMsgs = state.messages.filter((m) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
      expect((systemMsgs[0] as any).errorType).toBe('rate-limit');
    });

    it('first auth error includes first-run instructions in text', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({
        type: 'error',
        id: msgId,
        message: '401 Unauthorized',
      } as OutboundMessage);
      const systemMsg = state.messages.find((m) => m.role === 'system') as any;
      expect(systemMsg.text).toContain('claude login');
    });
  });

  describe('notice messages', () => {
    withSynchronousRAF();

    const NOTICE_TEXT = 'test-local notice text';

    function systemMessagesOf(messages: readonly ChatMessage[]): SystemMessage[] {
      return messages.filter((m): m is SystemMessage => m.role === 'system');
    }

    function assistantMessageOf(messages: readonly ChatMessage[], id: string): AssistantMessage | undefined {
      return messages.find((m): m is AssistantMessage => m.role === 'assistant' && m.id === id);
    }

    function notice(id: string, code: string): OutboundMessage {
      return { type: 'notice', id, code, message: NOTICE_TEXT };
    }

    it('sandbox_unavailable notice adds one system message carrying the notice text', () => {
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage(notice(msgId, 'sandbox_unavailable'));

      const systemMsgs = systemMessagesOf(state.messages);
      expect(systemMsgs).toHaveLength(1);
      expect(systemMsgs[0].errorType).toBe('sandbox');
      expect(systemMsgs[0].text).toBe(NOTICE_TEXT);
      expect(warn).toHaveBeenCalled();
    });

    it.each(['degraded_turn_boundary', 'permission_request_orphaned', 'toString'])(
      'diagnostic and unknown notice codes add no system message (%s)',
      (code) => {
        const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
        const { state, sendMessage, handleOutboundMessage } = makeStore();
        sendMessage('hello', {});

        handleOutboundMessage(notice(state.currentMessageId!, code));

        expect(systemMessagesOf(state.messages)).toHaveLength(0);
        expect(warn).toHaveBeenCalled();
      },
    );

    describe('with a pending rAF buffer', () => {
      const raf = withQueuedRAF();

      it('sandbox_unavailable notice leaves the in-flight turn running', () => {
        vi.spyOn(console, 'warn').mockImplementation(() => {});
        const { state, sendMessage, handleOutboundMessage } = makeStore();
        sendMessage('hello', {});
        const msgId = state.currentMessageId!;

        handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'partial ' });
        handleOutboundMessage(notice(msgId, 'sandbox_unavailable'));
        expect(assistantMessageOf(state.messages, msgId)?.responseText).toBe('');

        handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'more' });
        for (const flush of raf.callbacks) flush();

        const inFlight = assistantMessageOf(state.messages, msgId);
        expect(inFlight?.responseText).toBe('partial more');
        expect(inFlight?.complete).toBe(false);
        expect(inFlight?.error).toBeUndefined();
        expect(state.sessionStatus).toBe('responding');
        expect(state.currentMessageId).toBe(msgId);

        handleOutboundMessage({ type: 'done', id: msgId });

        expect(state.sessionStatus).toBe('idle');
        expect(assistantMessageOf(state.messages, msgId)?.complete).toBe(true);
      });
    });
  });

  describe('stuck state recovery on unmatched message id', () => {
    withSynchronousRAF();

    it('done with unmatched id still sets sessionStatus to idle', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      // Put store into responding state
      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'Hi' } as OutboundMessage);
      expect(state.sessionStatus).toBe('responding');
      // Dispatch done with a non-existent id
      handleOutboundMessage({ type: 'done', id: 'unknown-id-999' } as OutboundMessage);
      expect(state.sessionStatus).toBe('idle');
    });

    it('error with unmatched id still sets sessionStatus to idle', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      // Put store into responding state
      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'Hi' } as OutboundMessage);
      expect(state.sessionStatus).toBe('responding');
      // Dispatch error with a non-existent id
      handleOutboundMessage({
        type: 'error',
        id: 'unknown-id-999',
        message: 'Something went wrong',
      } as OutboundMessage);
      expect(state.sessionStatus).toBe('idle');
    });

    it('error with unmatched id still adds classified system message', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      // Put store into responding state
      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'Hi' } as OutboundMessage);
      // Dispatch error with unmatched id and rate-limit pattern
      handleOutboundMessage({
        type: 'error',
        id: 'unknown-id-999',
        message: 'Rate limit exceeded (429)',
      } as OutboundMessage);
      const systemMsgs = state.messages.filter((m) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
      expect((systemMsgs[0] as any).errorType).toBe('rate-limit');
    });

    it('done with valid id still works correctly after fix', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({ type: 'text_delta', id: msgId, content: 'Hello' } as OutboundMessage);
      handleOutboundMessage({ type: 'done', id: msgId } as OutboundMessage);
      const assistantMsg = state.messages.find((m) => m.role === 'assistant') as any;
      expect(assistantMsg.complete).toBe(true);
      expect(assistantMsg.thinkingComplete).toBe(true);
      expect(state.sessionStatus).toBe('idle');
    });
  });

  describe('pendingPermissionRequests', () => {
    it('initial state has empty pendingPermissionRequests array', () => {
      const { state } = makeStore();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((state as any).pendingPermissionRequests).toEqual([]);
    });

    it('permission_request outbound appends to pendingPermissionRequests', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage({
        type: 'permission_request',
        id: msgId,
        request_id: 'r1',
        tool_name: 'Write',
        tool_input: { path: '/tmp/x' },
      } as OutboundMessage);

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const pending = (state as any).pendingPermissionRequests as any[];
      expect(pending).toHaveLength(1);
      expect(pending[0]).toMatchObject({
        requestId: 'r1',
        toolName: 'Write',
        toolInput: { path: '/tmp/x' },
        messageId: msgId,
      });
    });

    it('duplicate request_id does not duplicate in pendingPermissionRequests', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      const pr = {
        type: 'permission_request' as const,
        id: msgId,
        request_id: 'r1',
        tool_name: 'Write',
        tool_input: { path: '/tmp/x' },
      };

      handleOutboundMessage(pr as OutboundMessage);
      handleOutboundMessage(pr as OutboundMessage);

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const pending = (state as any).pendingPermissionRequests as any[];
      expect(pending).toHaveLength(1);
    });

    it('multiple distinct requests are all queued', () => {
      const { state, sendMessage, handleOutboundMessage } = makeStore();
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      handleOutboundMessage({
        type: 'permission_request', id: msgId,
        request_id: 'r1', tool_name: 'Write', tool_input: { path: '/a' },
      } as OutboundMessage);
      handleOutboundMessage({
        type: 'permission_request', id: msgId,
        request_id: 'r2', tool_name: 'Bash', tool_input: { command: 'ls' },
      } as OutboundMessage);

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const pending = (state as any).pendingPermissionRequests as any[];
      expect(pending).toHaveLength(2);
      expect(pending.map((p: any) => p.requestId)).toEqual(['r1', 'r2']);
    });
  });

  describe('decidePermission', () => {
    function setupWithPermissionRequest() {
      const onPermissionDecision = vi.fn();
      const store = makeStore({ onPermissionDecision });
      store.sendMessage('hello', {});
      const msgId = store.state.currentMessageId!;
      store.handleOutboundMessage({
        type: 'permission_request', id: msgId,
        request_id: 'r1', tool_name: 'Write', tool_input: { path: '/tmp/x' },
      } as OutboundMessage);
      return { ...store, onPermissionDecision };
    }

    it('decidePermission(allow) calls onPermissionDecision with the decision', () => {
      const { decidePermission, onPermissionDecision } = setupWithPermissionRequest() as any;
      decidePermission('r1', { behavior: 'allow' });
      expect(onPermissionDecision).toHaveBeenCalledOnce();
      expect(onPermissionDecision).toHaveBeenCalledWith({ requestId: 'r1', behavior: 'allow' });
    });

    it('decidePermission(allow) removes the entry from pendingPermissionRequests', () => {
      const { state, decidePermission } = setupWithPermissionRequest() as any;
      decidePermission('r1', { behavior: 'allow' });
      expect(state.pendingPermissionRequests).toHaveLength(0);
    });

    it('decidePermission(allow, remember:true) forwards remember:true to callback', () => {
      const { decidePermission, onPermissionDecision } = setupWithPermissionRequest() as any;
      decidePermission('r1', { behavior: 'allow', remember: true });
      expect(onPermissionDecision).toHaveBeenCalledWith({ requestId: 'r1', behavior: 'allow', remember: true });
    });

    it('decidePermission(deny, message) forwards both fields to callback', () => {
      const { decidePermission, onPermissionDecision } = setupWithPermissionRequest() as any;
      decidePermission('r1', { behavior: 'deny', message: 'not allowed' });
      expect(onPermissionDecision).toHaveBeenCalledWith({
        requestId: 'r1', behavior: 'deny', message: 'not allowed',
      });
    });

    it('decidePermission for unknown requestId is a no-op', () => {
      const { state, decidePermission, onPermissionDecision } = setupWithPermissionRequest() as any;
      decidePermission('unknown-id', { behavior: 'allow' });
      expect(onPermissionDecision).not.toHaveBeenCalled();
      expect(state.pendingPermissionRequests).toHaveLength(1); // original request still there
    });

    it('clearSession clears pendingPermissionRequests', () => {
      const { state, clearSession } = setupWithPermissionRequest() as any;
      expect(state.pendingPermissionRequests).toHaveLength(1);
      clearSession();
      expect(state.pendingPermissionRequests).toHaveLength(0);
    });
  });

  describe('handleSidecarCrashed', () => {
    withSynchronousRAF();

    it('flips in-flight assistant message to complete=true, thinkingComplete=true, error="sidecar disconnected"', () => {
      const { state, sendMessage, handleOutboundMessage, handleSidecarCrashed } = makeStore() as any;
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({ type: 'thinking_delta', id: msgId, content: 'thinking...' } as OutboundMessage);
      handleSidecarCrashed('sidecar exited unexpectedly');
      const assistantMsg = state.messages.find((m: any) => m.role === 'assistant') as any;
      expect(assistantMsg.complete).toBe(true);
      expect(assistantMsg.thinkingComplete).toBe(true);
      expect(assistantMsg.error).toBe('sidecar disconnected');
    });

    it('adds a SystemMessage mentioning "Claude assistant disconnected"', () => {
      const { state, sendMessage, handleSidecarCrashed } = makeStore() as any;
      sendMessage('hello', {});
      handleSidecarCrashed('sidecar exited unexpectedly');
      const systemMsgs = state.messages.filter((m: any) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
      expect((systemMsgs[0] as any).text).toContain('Claude assistant disconnected');
    });

    it('includes the reason string in the SystemMessage text', () => {
      const { state, sendMessage, handleSidecarCrashed } = makeStore() as any;
      sendMessage('hello', {});
      handleSidecarCrashed('sidecar exited unexpectedly');
      const systemMsgs = state.messages.filter((m: any) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
      expect((systemMsgs[0] as any).text).toContain('Claude assistant disconnected');
      expect((systemMsgs[0] as any).text).toContain('sidecar exited unexpectedly');
    });

    it('sets sessionStatus to "idle"', () => {
      const { state, sendMessage, handleOutboundMessage, handleSidecarCrashed } = makeStore() as any;
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;
      handleOutboundMessage({ type: 'thinking_delta', id: msgId, content: 'hmm' } as OutboundMessage);
      handleSidecarCrashed('sidecar exited unexpectedly');
      expect(state.sessionStatus).toBe('idle');
    });

    it('marks ALL incomplete assistant messages complete (multi-stuck scenario)', () => {
      const { state, sendMessage, handleOutboundMessage, handleSidecarCrashed } = makeStore() as any;
      // First turn — leave message incomplete by NOT sending done
      sendMessage('first', {});
      const msgId1 = state.currentMessageId!;
      handleOutboundMessage({ type: 'thinking_delta', id: msgId1, content: 'a' } as OutboundMessage);
      // Synchronous rAF mock flushes the delta immediately to msg1
      expect(state.messages.find((m: any) => m.role === 'assistant' && m.id === msgId1).thinkingText).toBe('a');

      // Second turn — also left incomplete
      sendMessage('second', {});
      const msgId2 = state.currentMessageId!;
      handleOutboundMessage({ type: 'thinking_delta', id: msgId2, content: 'b' } as OutboundMessage);
      // Synchronous rAF mock flushes the delta immediately to msg2
      expect(state.messages.find((m: any) => m.role === 'assistant' && m.id === msgId2).thinkingText).toBe('b');

      handleSidecarCrashed('crash');

      const assistantMsgs = state.messages.filter((m: any) => m.role === 'assistant') as any[];
      expect(assistantMsgs).toHaveLength(2);
      for (const msg of assistantMsgs) {
        expect(msg.complete).toBe(true);
        expect(msg.thinkingComplete).toBe(true);
        expect(msg.error).toBe('sidecar disconnected');
      }
      // thinkingText is preserved through the crash handler (not wiped)
      expect(assistantMsgs.find((m: any) => m.id === msgId1).thinkingText).toBe('a');
      expect(assistantMsgs.find((m: any) => m.id === msgId2).thinkingText).toBe('b');
    });

    it('is a safe no-op (adds SystemMessage, does not throw) when no assistant message exists', () => {
      const { state, handleSidecarCrashed } = makeStore() as any;
      expect(() => handleSidecarCrashed('crash')).not.toThrow();
      const systemMsgs = state.messages.filter((m: any) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
    });
  });

  describe('handleSidecarCrashed (with pending rAF buffers)', () => {
    const raf = withQueuedRAF();

    it('flushes stale buffers via cancelAndFlush, does not throw, and leaves state consistent', () => {
      const { state, sendMessage, handleOutboundMessage, handleSidecarCrashed } = makeStore() as any;
      sendMessage('hello', {});
      const msgId = state.currentMessageId!;

      // Accumulate a thinking delta without firing rAF — buffer is now non-empty
      handleOutboundMessage({ type: 'thinking_delta', id: msgId, content: 'stale chunk' } as OutboundMessage);
      expect(raf.callbacks).toHaveLength(1); // rAF was scheduled but has not fired

      // handleSidecarCrashed calls cancelAndFlush (inside batch) which drains the buffer
      expect(() => handleSidecarCrashed('crash')).not.toThrow();

      const assistantMsg = state.messages.find((m: any) => m.role === 'assistant') as any;
      expect(assistantMsg.complete).toBe(true);
      expect(assistantMsg.thinkingComplete).toBe(true);
      expect(assistantMsg.error).toBe('sidecar disconnected');
      // cancelAndFlush flushed the buffer: stale chunk landed on the assistant message
      expect(assistantMsg.thinkingText).toBe('stale chunk');
      expect(state.sessionStatus).toBe('idle');

      const systemMsgs = state.messages.filter((m: any) => m.role === 'system');
      expect(systemMsgs).toHaveLength(1);
      expect((systemMsgs[0] as any).text).toContain('crash');
    });
  });
});
