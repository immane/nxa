// Run with: node --test crates/nxa-server/tests/web_*.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

function fixture() {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const context = vm.createContext({ state: { lastUsage: null } });
  vm.runInContext(source.slice(
    source.indexOf('function formatTokenCount('),
    source.indexOf('function updateUsage('),
  ), context);
  return { run: (code) => vm.runInContext(code, context) };
}

test('usage counts render in thousands with at most two decimals', () => {
  const { run } = fixture();
  for (const [input, expected] of [
    [0, '0k'],
    [7, '0.01k'],
    [191, '0.19k'],
    [1000, '1k'],
    [1200, '1.2k'],
    [1234, '1.23k'],
    [12345, '12.35k'],
    [123456, '123.46k'],
  ]) {
    assert.equal(run(`formatTokenCount(${input})`), expected);
  }
});

test('usage line formats input, output, and cache counters consistently', () => {
  const { run } = fixture();
  const line = run(`state.lastUsage = {
    input: 12345,
    output: 678,
    cacheRead: 1200,
    cacheWrite: 0,
  }; usageParts().join(' / ')`);
  assert.equal(line, '12.35k in / 0.68k out / 1.2k cache read / 0k cache write');
});

test('missing usage fields are omitted', () => {
  const { run } = fixture();
  const line = run(`state.lastUsage = { input: null, output: 2000 }; usageParts().join(' / ')`);
  assert.equal(line, '2k out');
});

function composerFixture() {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const context = vm.createContext({});
  vm.runInContext(source.slice(source.indexOf('function formatCompactTokens('), source.indexOf('function icon(')), context);
  vm.runInContext(source.slice(source.indexOf('function usageBreakdown('), source.indexOf('function usageChip(')), context);
  return (code) => vm.runInContext(code, context);
}

test('compact token counts match chip labels', () => {
  const run = composerFixture();
  assert.equal(run('formatCompactTokens(656)'), '656');
  assert.equal(run('formatCompactTokens(57285)'), '57.3K');
  assert.equal(run('formatCompactTokens(1000000)'), '1M');
  assert.equal(run('formatCompactTokens(null)'), '—');
});

test('usage breakdown follows each protocol cache convention and keeps unknowns unknown', () => {
  const run = composerFixture();
  const chat = run(`usageBreakdown({ input: 56629, output: 656, cacheRead: 54528, cacheWrite: null }, 'chat_completions')`);
  assert.equal(chat.total, 57285);
  assert.equal(chat.uncached, 2101);
  assert.equal(Math.round(chat.hitRate * 1000) / 10, 96.3);
  const anthropic = run(`usageBreakdown({ input: 100, output: 10, cacheRead: 900, cacheWrite: 0 }, 'anthropic_messages')`);
  assert.equal(anthropic.total, 1010);
  assert.equal(anthropic.uncached, 100);
  assert.equal(anthropic.hitRate, 0.9);
  assert.equal(run(`usageBreakdown({ input: null, output: null }, 'chat_completions')`), null);
  assert.equal(run(`usageBreakdown({ input: 10, output: 2, cacheRead: null }, 'chat_completions')`).hitRate, null);
});

test('finished runs cache their footer usage and helper totals', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const summaries = [];
  const saved = [];
  const state = {
    session: 'sess-1', run: 'run-1', lastSeq: 4, runTerminal: false, active: true,
    approvals: new Map(), delegateJobs: new Map(), tools: new Map(),
    lastUsage: { input: 130000, output: 1300, cacheRead: 120000, cacheWrite: null, finality: 'Final' },
    replayingSession: false, sessionProvider: 'acme', sessionModel: 'fast', savedPersistence: true,
  };
  const context = vm.createContext({
    state,
    flushText() {}, markStreamingDone() {}, markUnfinishedTools() {}, removeNotice() {},
    outcomeTone() { return 'ok'; }, selectedOutcome() { return 'Completed'; },
    setRunStatus() {}, renderHelperStatus() {}, updateSessionDisplay() {}, updateControls() {},
    scrollToBottomSoon() {}, updateJumpLatest() {},
    verifyTerminalSnapshot: async () => {}, refreshSavedSessions: async () => {},
    refreshPromptInbox: async () => {},
    appendRunSummary(detail, fromSnapshot) { summaries.push({ detail, fromSnapshot }); },
    rememberSession(session, changes) { saved.push({ session, summary: changes.lastRun }); },
  });
  vm.runInContext(source.slice(
    source.indexOf('function finishRun('),
    source.indexOf('function persistenceLabel('),
  ), context);
  vm.runInContext("finishRun({ outcome: 'completed', persistence: 'Saved', session_size_warning: true }, false)", context);
  assert.equal(state.runTerminal, true);
  assert.equal(summaries.length, 1);
  assert.equal(saved.length, 1);
  assert.equal(saved[0].session, 'sess-1');
  assert.equal(saved[0].summary.run, 'run-1');
  assert.equal(saved[0].summary.usage.input, 130000);
  assert.equal(saved[0].summary.outcome, 'completed');
  assert.equal(saved[0].summary.persistence, 'Saved');
  assert.equal(saved[0].summary.session_size_warning, true);
  assert.ok(Number.isFinite(saved[0].summary.finishedAt));
});

test('latest task context estimate is cached for saved-session restoration', () => {
  const source = readFileSync(new URL('../web/app.js', import.meta.url), 'utf8');
  const remembered = [];
  let renders = 0;
  const state = { session: 'sess-1', context: null, replayingSession: false };
  const context = vm.createContext({
    state,
    rememberSession(id, changes) { remembered.push({ id, changes }); },
    renderContextMeter() { renders += 1; },
  });
  vm.runInContext(source.slice(
    source.indexOf('function updateContextEstimate('),
    source.indexOf('const popoverSupported ='),
  ), context);
  vm.runInContext(`updateContextEstimate({
    estimated_input_tokens: 1234,
    context_window_tokens: 10000,
    context_trigger_percent: 80,
    context_target_percent: 20,
    max_output_tokens: 1000,
    compaction_strategy: 'summarize',
  })`, context);
  assert.equal(remembered.length, 1);
  assert.equal(remembered[0].id, 'sess-1');
  assert.deepEqual(JSON.parse(JSON.stringify(state.context)), {
    estimated: 1234, window: 10000, trigger: 80, target: 20, maxOutput: 1000, strategy: 'summarize',
  });
  assert.deepEqual(
    JSON.parse(JSON.stringify(remembered[0].changes.context)),
    JSON.parse(JSON.stringify(state.context)),
  );
  assert.equal(renders, 1);
  state.replayingSession = true;
  vm.runInContext(`updateContextEstimate({
    estimated_input_tokens: 999, context_window_tokens: 10000,
  })`, context);
  assert.equal(remembered.length, 1);
  assert.equal(state.context.estimated, 999);
});
