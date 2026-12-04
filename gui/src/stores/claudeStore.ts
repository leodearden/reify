import { batch } from 'solid-js';
import { createStore, produce } from 'solid-js/store';
import type { OutboundMessage } from '../../sidecar/src/types';
import { classifyError } from '../utils/errorClassifier';

// --- Domain types for UI consumption ---

export type SessionStatus = 'idle' | 'thinking' | 'responding' | 'tool-calling';

export interface ToolCallInfo {
  id: string;
  toolName: string;
  toolInput: Record<string, unknown>;
  status: 'pending' | 'complete' | 'error';
  result?: unknown;
}

export interface AssistantMessage {
  role: 'assistant';
  id: string;
  thinkingText: string;
  thinkingComplete: boolean;
  responseText: string;
  toolCalls: ToolCallInfo[];
  complete: boolean;
  error?: string;
}

export interface UserMessage {
  role: 'user';
  id: string;
  text: string;
}

export interface SystemMessage {
  role: 'system';
  id: string;
  errorType: string;
  text: string;
}

export interface MessageContext {
  selectedEntity?: string;
  diagnostics?: string[];
  constraints?: string[];
  currentFile?: string;
  attachedContexts?: string[];
}

export type ChatMessage = UserMessage | AssistantMessage | SystemMessage;

export interface PendingPermissionRequest {
  requestId: string;
  toolName: string;
  toolInput: Record<string, unknown>;
  messageId: string;
}

export interface ClaudeState {
  messages: ChatMessage[];
  sessionStatus: SessionStatus;
  currentMessageId: string | null;
  /**
   * The turn the sidecar may still be running. Set by sendMessage; cleared only when that turn
   * settles: its own done/error, failTurn, a sidecar crash, or clearSession. claudeAbort leaves it set,
   * because the sidecar's invocation runs on until its terminal done/error arrives.
   */
  inFlightTurnId: string | null;
  pendingPermissionRequests: PendingPermissionRequest[];
}

export interface PermissionDecision {
  behavior: 'allow' | 'deny';
  message?: string;
  updatedInput?: Record<string, unknown>;
  remember?: boolean;
}

export interface ClaudeStoreOptions {
  onSend: (id: string, text: string, context: MessageContext) => void;
  onAbort: () => void;
  onPermissionDecision: (decision: { requestId: string } & PermissionDecision) => void;
  onClearSession: () => void;
}

// The sidecar decides how often a notice fires; this table decides which notice codes reach the transcript, and with which SystemMessage errorType.
const USER_FACING_NOTICE_TYPES: ReadonlyMap<string, string> = new Map([['sandbox_unavailable', 'sandbox']]);

let messageCounter = 0;
function generateId(): string {
  return `msg-${Date.now()}-${++messageCounter}`;
}

export function createClaudeStore(options: ClaudeStoreOptions) {
  const [state, setState] = createStore<ClaudeState>({
    messages: [],
    sessionStatus: 'idle',
    currentMessageId: null,
    inFlightTurnId: null,
    pendingPermissionRequests: [],
  });

  // --- Delta batching for 60fps rendering ---
  let textBuffer: string[] = [];
  let thinkingBuffer: string[] = [];
  let rafHandle: number | null = null;

  function flushBuffers() {
    rafHandle = null;
    const textChunk = textBuffer.join('');
    const thinkingChunk = thinkingBuffer.join('');
    textBuffer = [];
    thinkingBuffer = [];

    const currentId = state.currentMessageId;
    if (!currentId || (!textChunk && !thinkingChunk)) return;

    setState(
      'messages',
      (m: ChatMessage) => m.id === currentId && m.role === 'assistant',
      produce((msg: ChatMessage) => {
        if (msg.role !== 'assistant') return;
        if (textChunk) msg.responseText += textChunk;
        if (thinkingChunk) msg.thinkingText += thinkingChunk;
      }),
    );
  }

  function scheduleFlush() {
    if (rafHandle === null) {
      rafHandle = requestAnimationFrame(flushBuffers);
    }
  }

  function cancelAndFlush() {
    if (rafHandle !== null) {
      cancelAnimationFrame(rafHandle);
      rafHandle = null;
    }
    flushBuffers();
  }

  function cancelAndClear() {
    if (rafHandle !== null) {
      cancelAnimationFrame(rafHandle);
      rafHandle = null;
    }
    textBuffer = [];
    thinkingBuffer = [];
  }

  // --- Find the assistant message index for a given id ---
  function findAssistantIdx(id: string): number {
    return state.messages.findIndex(
      (m) => m.id === id && m.role === 'assistant',
    );
  }

  function settleTurn(id: string): void {
    if (state.inFlightTurnId === id) setState('inFlightTurnId', null);
  }

  // --- Actions ---

  function handleOutboundMessage(msg: OutboundMessage): void {
    switch (msg.type) {
      case 'ready':
        // No state change needed
        break;

      case 'text_delta': {
        textBuffer.push(msg.content);
        setState('sessionStatus', 'responding');
        scheduleFlush();
        break;
      }

      case 'thinking_delta': {
        thinkingBuffer.push(msg.content);
        setState('sessionStatus', 'thinking');
        scheduleFlush();
        break;
      }

      case 'tool_call': {
        const idx = findAssistantIdx(msg.id);
        if (idx === -1) break;
        batch(() => {
          setState('sessionStatus', 'tool-calling');
          setState(
            'messages',
            idx,
            produce((m: ChatMessage) => {
              if (m.role !== 'assistant') return;
              m.toolCalls.push({
                id: `${msg.id}-tc-${m.toolCalls.length}`,
                toolName: msg.tool_name,
                toolInput: msg.tool_input,
                status: 'pending',
              });
            }),
          );
        });
        break;
      }

      case 'tool_result': {
        const idx = findAssistantIdx(msg.id);
        if (idx === -1) break;
        setState(
          'messages',
          idx,
          produce((m: ChatMessage) => {
            if (m.role !== 'assistant') return;
            const tc = m.toolCalls.find((t) => t.toolName === msg.tool_name && t.status === 'pending');
            if (tc) {
              tc.status = 'complete';
              tc.result = msg.result;
            }
          }),
        );
        break;
      }

      case 'done': {
        cancelAndFlush();
        setState('sessionStatus', 'idle');
        settleTurn(msg.id);
        // Clear any permission prompts that were outstanding during this turn —
        // their request_ids are now stale and showing them would be misleading.
        setState('pendingPermissionRequests', []);
        const idx = findAssistantIdx(msg.id);
        if (idx === -1) break;
        setState(
          'messages',
          idx,
          produce((m: ChatMessage) => {
            if (m.role !== 'assistant') return;
            m.complete = true;
            m.thinkingComplete = true;
          }),
        );
        break;
      }

      case 'notice': {
        // Every notice is non-terminal: it logs to console.warn and leaves the
        // in-flight turn (RAF buffers, sessionStatus, assistant message) alone.
        // Codes listed in USER_FACING_NOTICE_TYPES also append a SystemMessage.
        // eslint-disable-next-line no-console
        console.warn(`[claudeStore] sidecar notice: code=${msg.code} id=${msg.id} message=${msg.message}`);
        const errorType = USER_FACING_NOTICE_TYPES.get(msg.code);
        if (errorType !== undefined) addSystemMessage(errorType, msg.message);
        break;
      }

      case 'error': {
        cancelAndFlush();
        setState('sessionStatus', 'idle');
        settleTurn(msg.id);
        // Clear any permission prompts that were outstanding during this turn —
        // their request_ids are now stale and showing them would be misleading.
        setState('pendingPermissionRequests', []);
        // Auto-classify error and add system message
        const classified = classifyError(msg.message);
        addSystemMessage(classified.type, classified.userMessage);
        const idx = findAssistantIdx(msg.id);
        if (idx === -1) break;
        setState(
          'messages',
          idx,
          produce((m: ChatMessage) => {
            if (m.role !== 'assistant') return;
            m.error = msg.message;
            m.complete = true;
            m.thinkingComplete = true;
          }),
        );
        break;
      }

      case 'permission_request': {
        // Deduplicate by requestId
        const alreadyPending = state.pendingPermissionRequests.some(
          (r) => r.requestId === msg.request_id,
        );
        if (alreadyPending) break;
        setState('pendingPermissionRequests', (reqs) => [
          ...reqs,
          {
            requestId: msg.request_id,
            toolName: msg.tool_name,
            toolInput: msg.tool_input,
            messageId: msg.id,
          },
        ]);
        break;
      }
    }
  }

  function addSystemMessage(errorType: string, text: string): void {
    const id = generateId();
    const sysMsg: SystemMessage = { role: 'system', id, errorType, text };
    setState('messages', (msgs) => [...msgs, sysMsg]);
  }

  function sendMessage(text: string, context: MessageContext): void {
    const id = generateId();
    const userMsg: UserMessage = { role: 'user', id, text };
    const assistantMsg: AssistantMessage = {
      role: 'assistant',
      id,
      thinkingText: '',
      thinkingComplete: false,
      responseText: '',
      toolCalls: [],
      complete: false,
    };

    batch(() => {
      setState('messages', (msgs) => [...msgs, userMsg, assistantMsg]);
      setState('currentMessageId', id);
      setState('inFlightTurnId', id);
    });

    options.onSend(id, text, context);
  }

  /** Settle a turn whose send was refused, so the sidecar will never end it: seal its reply with `error`. */
  function failTurn(id: string, error: string): void {
    batch(() => {
      settleTurn(id);
      const idx = findAssistantIdx(id);
      if (idx === -1) return;
      setState(
        'messages',
        idx,
        produce((m: ChatMessage) => {
          if (m.role !== 'assistant') return;
          m.error = error;
          m.complete = true;
          m.thinkingComplete = true;
        }),
      );
    });
  }

  function claudeAbort(): void {
    cancelAndClear();
    setState('sessionStatus', 'idle');
    // Clear any pending permission prompts — after abort they are stale (the
    // underlying request_ids are gone) and the UI would show non-functional controls.
    setState('pendingPermissionRequests', []);
    // Optimistically mark the in-flight message complete so the throbber/cursor
    // disappear immediately. The sidecar's eventual done/error is idempotent.
    const currentId = state.currentMessageId;
    if (currentId !== null) {
      const idx = findAssistantIdx(currentId);
      if (idx !== -1) {
        setState(
          'messages',
          idx,
          produce((m: ChatMessage) => {
            if (m.role !== 'assistant') return;
            m.complete = true;
            m.thinkingComplete = true;
          }),
        );
      }
    }
    options.onAbort();
  }

  function decidePermission(requestId: string, decision: PermissionDecision): void {
    const exists = state.pendingPermissionRequests.some((r) => r.requestId === requestId);
    if (!exists) return;
    options.onPermissionDecision({ requestId, ...decision });
    setState('pendingPermissionRequests', (reqs) => reqs.filter((r) => r.requestId !== requestId));
  }

  function clearSession(): void {
    cancelAndClear();
    batch(() => {
      setState('messages', []);
      setState('sessionStatus', 'idle');
      setState('currentMessageId', null);
      setState('inFlightTurnId', null);
      setState('pendingPermissionRequests', []);
    });
    options.onClearSession();
  }

  /**
   * Whether a new conversation may start now: the transcript is non-empty and the sidecar is
   * neither streaming nor still running a turn. A clear that lands mid-invocation is undone
   * when that invocation finishes, because the sidecar then re-adopts the old session id.
   */
  function canClearSession(): boolean {
    return state.messages.length > 0 && state.sessionStatus === 'idle' && state.inFlightTurnId === null;
  }

  /**
   * Called by the Tauri bridge when the Claude sidecar process exits unexpectedly.
   * The `reason` string is interpolated directly into the SystemMessage shown in the
   * chat transcript (`Claude assistant disconnected (${reason}) — restart in progress`),
   * so callers MUST pass a user-friendly phrase suitable for end-user consumption.
   * An empty string is handled safely (no parenthetical is appended), but callers
   * should always supply a meaningful reason rather than relying on this fallback.
   * The sole current call site is the Rust `on_exit` hook in `claude_bridge.rs`,
   * which passes `"sidecar exited unexpectedly"`.
   */
  function handleSidecarCrashed(reason: string): void {
    // Mark every incomplete assistant message complete so throbbers/cursors disappear.
    // Walk all messages rather than only currentMessageId — prior turns can also leak
    // incomplete state (e.g. pre-fix error-without-thinkingComplete commits).
    batch(() => {
      // cancelAndFlush MUST run first (and share this batch) so any pending thinking/text
      // deltas land on the assistant message BEFORE the predicate-updater setState below
      // seals it with error='sidecar disconnected'. Without this ordering, buffered
      // content would be lost as the batch closes.
      cancelAndFlush();
      setState('sessionStatus', 'idle');
      setState('inFlightTurnId', null);
      setState(
        'messages',
        (m: ChatMessage) => m.role === 'assistant' && !(m as AssistantMessage).complete,
        produce((msg: ChatMessage) => {
          if (msg.role !== 'assistant') return;
          msg.complete = true;
          msg.thinkingComplete = true;
          msg.error = 'sidecar disconnected';
        }),
      );
      const tail = reason ? ` (${reason})` : '';
      addSystemMessage('sidecar', `Claude assistant disconnected${tail} — restart in progress`);
    });
  }

  return {
    state,
    handleOutboundMessage,
    sendMessage,
    failTurn,
    addSystemMessage,
    claudeAbort,
    clearSession,
    canClearSession,
    decidePermission,
    handleSidecarCrashed,
  };
}
