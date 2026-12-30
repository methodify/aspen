// The console's line icons (PROPOSALS-2026-12-D, W3): one 24-unit grid,
// a 1.6 stroke, round caps. The rail, the column and the phone bar draw
// from this set; a page that needs an icon adds it here.
const PATHS = {
  now: <><circle cx="12" cy="12" r="8.5" /><circle cx="12" cy="12" r="3" /></>,
  projects: <><rect x="3.5" y="3.5" width="7" height="7" rx="1.2" /><rect x="13.5" y="3.5" width="7" height="7" rx="1.2" /><rect x="3.5" y="13.5" width="7" height="7" rx="1.2" /><rect x="13.5" y="13.5" width="7" height="7" rx="1.2" /></>,
  flow: <path d="M20 14.5a2 2 0 0 1-2 2H8l-4 3.5V6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2z" />,
  search: <><circle cx="11" cy="11" r="6.5" /><path d="m20 20-4.2-4.2" /></>,
  history: <><circle cx="12" cy="12" r="8.5" /><path d="M12 7.5V12l3 2" /></>,
  mesh: <><circle cx="12" cy="5" r="2.3" /><circle cx="5" cy="18.5" r="2.3" /><circle cx="19" cy="18.5" r="2.3" /><path d="M10.9 7.1 6.1 16.4M13.1 7.1l4.8 9.3M7.4 18.5h9.2" /></>,
  plugins: <path d="M9 3v5M15 3v5M6 8h12v3.5a6 6 0 0 1-12 0zM12 17.5V21" />,
  work: <><path d="M10 6.5h10M10 12h10M10 17.5h10" /><path d="m3.5 6.5 1.3 1.3L7.2 5.2M3.5 12l1.3 1.3 2.4-2.6" /><circle cx="5.3" cy="17.5" r="1.4" /></>,
  library: <path d="M5 4v16M9 4v16M13 4v16M16.5 4.5l3.5 15" />,
  org: <><path d="M5 20.5V5a1.5 1.5 0 0 1 1.5-1.5h7A1.5 1.5 0 0 1 15 5v15.5M15 10h3a1.5 1.5 0 0 1 1.5 1.5v9M3.5 20.5h17" /><path d="M8.5 7.5h3M8.5 11h3M8.5 14.5h3" /></>,
  usage: <path d="M5 20v-8M11 20V5M17 20v-5M3 20h18" />,
  settings: <><path d="M4 7h8M17 7h3M4 17h3M12 17h8" /><circle cx="14.5" cy="7" r="2.5" /><circle cx="9.5" cy="17" r="2.5" /></>,
  bell: <><path d="M6.5 9a5.5 5.5 0 0 1 11 0c0 6 2.5 8 2.5 8H4s2.5-2 2.5-8" /><path d="M10.3 20.5a1.9 1.9 0 0 0 3.4 0" /></>,
  plus: <path d="M12 5v14M5 12h14" />,
  down: <path d="m7 10 5 5 5-5" />,
  right: <path d="m10 7 5 5-5 5" />,
  more: <><circle cx="5.5" cy="12" r="1.2" fill="currentColor" /><circle cx="12" cy="12" r="1.2" fill="currentColor" /><circle cx="18.5" cy="12" r="1.2" fill="currentColor" /></>,
  colopen: <><rect x="3.5" y="4.5" width="17" height="15" rx="1.5" /><path d="M9 4.5v15M12.5 10l2 2-2 2" /></>,
  colclose: <><rect x="3.5" y="4.5" width="17" height="15" rx="1.5" /><path d="M9 4.5v15M14.5 10l-2 2 2 2" /></>,
  focus: <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />,
  unfocus: <path d="M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5" />,
  palette: <path d="M9 6.5a2.5 2.5 0 1 0-2.5 2.5H17.5A2.5 2.5 0 1 0 15 6.5v11a2.5 2.5 0 1 0 2.5-2.5h-11A2.5 2.5 0 1 0 9 17.5z" />,
  theme: <><circle cx="12" cy="12" r="8.5" /><path d="M12 3.5v17a8.5 8.5 0 0 0 0-17z" fill="currentColor" /></>,
  install: <path d="M12 4v11M7.5 10.5 12 15l4.5-4.5M5 19.5h14" />,
  refresh: <path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4.5v4h-4" />,
  link: <path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" />,
  pin: <path d="M9 4h6l-1 6 3 3H7l3-3zM12 13v7" />,
  mic: <><rect x="9" y="3.5" width="6" height="11" rx="3" /><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3" /></>,
  stop: <rect x="6.5" y="6.5" width="11" height="11" rx="2" />,
  x: <path d="M6.5 6.5l11 11M17.5 6.5l-11 11" />,
  split: <><rect x="3.5" y="4.5" width="17" height="15" rx="1.5" /><path d="M12 4.5v15" /></>,
  splitdown: <><rect x="3.5" y="4.5" width="17" height="15" rx="1.5" /><path d="M3.5 12h17" /></>,
  tabs: <><rect x="3.5" y="4.5" width="17" height="15" rx="1.5" /><path d="M3.5 9h17M9.5 4.5V9M15 4.5V9" /></>,
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 18, className }: { name: IconName; size?: number; className?: string }) {
  return (
    <svg className={`icon${className ? ` ${className}` : ""}`} width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {PATHS[name]}
    </svg>
  );
}
