import { Icon, type IconName } from '../ui/Icon';

/** The parts of the app the bar switches between. */
export type AppArea = 'mail' | 'calendar' | 'contacts' | 'tasks' | 'settings';

interface Props {
  /** The part on screen, marked in the bar; null while none of them is (adding an account). */
  current: AppArea | null;
  /** Phones: a row of tabs along the bottom, with their names. */
  phone?: boolean;
  onOpen: (area: AppArea) => void;
}

const AREAS: readonly [AppArea, string, IconName][] = [
  ['mail', 'Mail', 'mail'],
  ['calendar', 'Calendar', 'calendar'],
  ['contacts', 'Contacts', 'people'],
  ['tasks', 'Tasks', 'check'],
  ['settings', 'Settings', 'settings'],
];

/**
 * Mail, Calendar, Contacts, Tasks and Settings: a slim bar of icons down the
 * left edge on computers, a row of tabs along the bottom on phones.
 */
export function AppRail({ current, phone = false, onOpen }: Props) {
  return (
    <nav className={phone ? 'app-rail app-rail--tabs' : 'app-rail'} aria-label="Mocky Mail">
      {AREAS.map(([area, label, icon]) => (
        <button
          key={area}
          type="button"
          className={area === 'settings' ? 'app-rail__item app-rail__item--last' : 'app-rail__item'}
          aria-current={current === area ? 'page' : undefined}
          title={phone ? undefined : label}
          onClick={() => {
            onOpen(area);
          }}
        >
          <Icon name={icon} size={phone ? 22 : 20} />
          <span className={phone ? 'app-rail__label' : 'visually-hidden'}>{label}</span>
        </button>
      ))}
    </nav>
  );
}
