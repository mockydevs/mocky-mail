import type { SavedReply } from '../types';

/** As saved_replies.rs fills them in. */
export interface PlaceholderValues {
  first_name: string;
  last_name: string;
  name: string;
  email: string;
  my_name: string;
  my_first_name: string;
  my_email: string;
  date: string;
  day: string;
}

/** "Peter Mwangi" and "Mwangi, Peter" are both Peter (first) Mwangi (last). */
export function splitName(name: string): [string, string] {
  const comma = name.indexOf(',');
  if (comma >= 0) {
    return [name.slice(comma + 1).trim().split(/\s+/)[0] ?? '', name.slice(0, comma).trim()];
  }
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return ['', ''];
  if (words.length === 1) return [words[0] ?? '', ''];
  return [words[0] ?? '', words[words.length - 1] ?? ''];
}

const escape = (text: string) =>
  text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');

/** Fill `{key}` and `{key|fallback}`; other braces are left as they are. */
export function fillPlaceholders(template: string, values: PlaceholderValues, html: boolean): string {
  return template.replace(/\{([^{}|]*)(?:\|([^{}]{0,60}))?\}/g, (whole, key: string, fallback: string | undefined) => {
    const name = key.trim();
    if (!(name in values)) return whole;
    const value = values[name as keyof PlaceholderValues];
    if (value === '') return fallback ?? '';
    return html ? escape(value) : value;
  });
}

/** What the demo starts with. */
export const MOCK_SAVED_REPLIES: SavedReply[] = [
  {
    id: 'r-directions',
    name: 'Office directions',
    subject: 'Directions to our office',
    html: '<p>Hi {first_name|there},</p><p>We are on the 4th floor of Westside Towers, Lower Kabete Road. Parking is in the basement.</p><p>{my_first_name}</p>',
    text: 'Hi {first_name|there},\n\nWe are on the 4th floor of Westside Towers, Lower Kabete Road. Parking is in the basement.\n\n{my_first_name}',
    updatedAt: 1_794_000_000,
  },
  {
    id: 'r-received',
    name: 'Received, thank you',
    subject: null,
    html: '<p>Hi {first_name|there},</p><p>Received with thanks. I will get back to you by end of day.</p>',
    text: 'Hi {first_name|there},\n\nReceived with thanks. I will get back to you by end of day.',
    updatedAt: 1_794_000_000,
  },
];
