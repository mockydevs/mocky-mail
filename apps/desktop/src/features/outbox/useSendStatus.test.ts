import type { OutboxEntry, OutboxState } from '../../api/types';
import { sendStatusOf } from './useSendStatus';

const NOW = 1_796_800_000;

function entry(status: OutboxState, extra: Partial<OutboxEntry> = {}): OutboxEntry {
  return {
    id: 'o1', accountId: 'work', to: [], subject: 's', preview: 'p', createdAt: NOW,
    attempts: 0, status, progress: null, ...extra,
  };
}

describe('sendStatusOf', () => {
  it('counts down the undo window of a message sent now', () => {
    expect(sendStatusOf(entry({ state: 'queued', next_attempt_at: NOW + 5, maybe_sent: false }))).toEqual({
      phase: 'scheduled',
      id: 'o1',
      secs: 5,
    });
  });

  it('says when a message sent later goes, instead of counting down hours', () => {
    const at = NOW + 86_400;
    expect(
      sendStatusOf(entry({ state: 'queued', next_attempt_at: at, maybe_sent: false }, { scheduledFor: at })),
    ).toEqual({ phase: 'later', id: 'o1', at });
  });

  it('falls back to the usual states once a scheduled message has been tried', () => {
    const tried = entry({ state: 'queued', next_attempt_at: NOW + 30, maybe_sent: false }, { scheduledFor: NOW, attempts: 1 });
    expect(sendStatusOf(tried)).toEqual({ phase: 'waiting' });
    const checking = entry({ state: 'queued', next_attempt_at: NOW, maybe_sent: true }, { scheduledFor: NOW });
    expect(sendStatusOf(checking)).toEqual({ phase: 'waiting' });
    expect(sendStatusOf(entry({ state: 'sending', started_at: NOW }, { scheduledFor: null }))).toEqual({ phase: 'sending' });
  });
});
