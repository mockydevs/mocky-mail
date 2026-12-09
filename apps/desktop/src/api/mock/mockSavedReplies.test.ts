import { fillPlaceholders, splitName, type PlaceholderValues } from './mockSavedReplies';

// The same cases as saved_replies.rs, so the demo behaves like the app.
const values = (name: string, email = 'peter@client.example'): PlaceholderValues => ({
  first_name: splitName(name)[0],
  last_name: splitName(name)[1],
  name,
  email,
  my_name: 'Don Omondi',
  my_first_name: 'Don',
  my_email: 'don@mocky.co.ke',
  date: '9 December 2026',
  day: 'Wednesday',
});

describe('saved reply placeholders (demo)', () => {
  it('fills in names, with fallbacks for unknown ones', () => {
    expect(fillPlaceholders('Hi {first_name} {last_name}, {my_first_name}, {day} {date}', values('Peter Mwangi'), false)).toBe(
      'Hi Peter Mwangi, Don, Wednesday 9 December 2026',
    );
    expect(fillPlaceholders('Hi {first_name|there},', values(''), false)).toBe('Hi there,');
    expect(fillPlaceholders('Hi {first_name},', values(''), false)).toBe('Hi ,');
    expect(fillPlaceholders('{ first_name }', values('Ann'), false)).toBe('Ann');
  });

  it('leaves other braces alone and escapes values in HTML', () => {
    for (const text of ['Price {in KES}', '{unknown}', '{}', 'trailing {', '{first_name|a {nested} fallback}']) {
      expect(fillPlaceholders(text, values('Ann'), false)).toBe(text);
    }
    expect(fillPlaceholders('<p>{name}</p>', values('Tom <b>&'), true)).toBe('<p>Tom &lt;b&gt;&amp;</p>');
    expect(fillPlaceholders('{name}', values('Tom <b>&'), false)).toBe('Tom <b>&');
  });

  it('splits names like the app', () => {
    expect(splitName('Mwangi, Peter K.')).toEqual(['Peter', 'Mwangi']);
    expect(splitName('Amina Wanjiru Hassan')).toEqual(['Amina', 'Hassan']);
    expect(splitName('Cher')).toEqual(['Cher', '']);
    expect(splitName('  ')).toEqual(['', '']);
  });
});
