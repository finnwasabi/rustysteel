// Our own icon set on a 24 by 24 grid: one line weight, round ends, class f for the filled parts.
const SHAPES = {
  down: '<path d="M6.5 9.5L12 15l5.5-5.5"/>',
  home: '<path d="M3.5 11.2L12 4l8.5 7.2M6 9.5V19a1.2 1.2 0 0 0 1.2 1.2h9.6A1.2 1.2 0 0 0 18 19V9.5M9.8 20v-5.5h4.4V20"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  filter: '<path d="M4 7h16M7 12h10M10 17h4"/>',
  sonar: '<circle class="f" cx="12" cy="12" r="2.2"/><path d="M7.9 7.9a5.8 5.8 0 0 0 0 8.2M16.1 7.9a5.8 5.8 0 0 1 0 8.2M4.9 4.9a10 10 0 0 0 0 14.2M19.1 4.9a10 10 0 0 1 0 14.2"/>',
  moments: '<path d="M12 2.9l7.9 4.55v9.1L12 21.1l-7.9-4.55v-9.1z"/><path class="f" d="M10.2 8.7v6.6l5.3-3.3z"/>',
  settings: '<path d="M10.1 5.2L10.4 2.7L13.6 2.7L13.9 5.2L15.5 5.8L17.4 4.3L19.7 6.6L18.2 8.5L18.8 10.1L21.3 10.4L21.3 13.6L18.8 13.9L18.2 15.5L19.7 17.4L17.4 19.7L15.5 18.2L13.9 18.8L13.6 21.3L10.4 21.3L10.1 18.8L8.5 18.2L6.6 19.7L4.3 17.4L5.8 15.5L5.2 13.9L2.7 13.6L2.7 10.4L5.2 10.1L5.8 8.5L4.3 6.6L6.6 4.3L8.5 5.8z"/><circle cx="12" cy="12" r="2.9"/>',
  master: '<path d="M5 3.5v5M5 14.5v6M12 3.5v8.5M12 18v2.5M19 3.5v2M19 11.5v9M2.7 11.5h4.6M9.7 15h4.6M16.7 8.5h4.6"/>',
  game: '<path d="M7.5 6.5h9a5 5 0 0 1 4.9 4l.9 4.7a2.6 2.6 0 0 1-4.5 2.2L15.7 15H8.3l-2.1 2.4a2.6 2.6 0 0 1-4.5-2.2l.9-4.7a5 5 0 0 1 4.9-4zM8.2 9v3.2M6.6 10.6h3.2"/><circle class="f" cx="15.2" cy="12" r="1"/><circle class="f" cx="17.5" cy="9.7" r="1"/>',
  chat: '<path d="M5 4h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-7.5L7 20.8V17H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM8 9.3v2.4M12 7.7v5.6M16 9.3v2.4"/>',
  media: '<rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path class="f" d="M10.2 8.7v6.6l5.3-3.3z"/>',
  aux: '<path d="M12 2.8v2.4M9.8 5.2h4.4v5H9.8zM8.3 10.2h7.4v5.6a2 2 0 0 1-2 2h-3.4a2 2 0 0 1-2-2zM12 17.8v3.4"/>',
  mic: '<path d="M12 3a3 3 0 0 1 3 3v5.5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3zM5.8 11.2a6.2 6.2 0 0 0 12.4 0M12 17.4v3.4M8.8 20.8h6.4"/>',
  stop: '<rect class="f" x="6.5" y="6.5" width="11" height="11" rx="1.5"/>',
  sound: '<path d="M4 9.5v5h3.5l4.5 4v-13l-4.5 4zM15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.8 7.8 0 0 1 0 11"/>',
  muted: '<path d="M4 9.5v5h3.5l4.5 4v-13l-4.5 4zM16 9.5l5 5M21 9.5l-5 5"/>',
  device: '<rect x="6" y="3" width="12" height="18" rx="2.5"/><circle cx="12" cy="14.5" r="3.2"/><circle class="f" cx="12" cy="7.3" r="1"/>',
  menu: '<path d="M4 7h16M4 12h16M4 17h16"/>',
  more: '<circle class="f" cx="5.5" cy="12" r="1.6"/><circle class="f" cx="12" cy="12" r="1.6"/><circle class="f" cx="18.5" cy="12" r="1.6"/>',
  close: '<path d="M6 6l12 12M18 6L6 18"/>',
  search: '<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.4 15.4L21 21"/>',
  star: '<path d="M12.0 3.6L14.4 9.3L20.6 9.8L15.9 13.9L17.3 19.9L12.0 16.7L6.7 19.9L8.1 13.9L3.4 9.8L9.6 9.3z"/>',
  power: '<path d="M12 3v8.5M7 6.2a8 8 0 1 0 10 0"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4.2l2.3 2.5H19a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  bring: '<path d="M12 3.5v11M7.5 10.2l4.5 4.5 4.5-4.5M4 16v2.5a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V16"/>',
  rename: '<path d="M4 20l1-4.3L16.3 4.4a2 2 0 0 1 2.8 0l.5.5a2 2 0 0 1 0 2.8L8.3 19zM14 6.7L17.3 10"/>',
  copy: '<rect x="8.5" y="8.5" width="12" height="12" rx="2"/><path d="M15.5 5.5a2 2 0 0 0-2-2h-8a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2"/>',
  reset: '<path d="M4 4.5v5h5M4.6 9.5A8 8 0 1 1 4 12.5"/>',
  bin: '<path d="M4 6.5h16M9 6.5V4h6v2.5M6 6.5l.9 13a1.5 1.5 0 0 0 1.5 1.4h7.2a1.5 1.5 0 0 0 1.5-1.4l.9-13M10 10.5V17M14 10.5V17"/>',
  grid: '<rect x="4" y="4" width="6.5" height="6.5" rx="1.2"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.2"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.2"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.2"/>',
  list: '<path d="M9.5 6.5H20M9.5 12H20M9.5 17.5H20"/><circle class="f" cx="5" cy="6.5" r="1.2"/><circle class="f" cx="5" cy="12" r="1.2"/><circle class="f" cx="5" cy="17.5" r="1.2"/>',
  screen: '<rect x="3" y="4" width="18" height="12.5" rx="2"/><path d="M8.5 20.5h7M12 16.5v4"/>',
  clip: '<circle cx="12" cy="12" r="8.5"/><circle class="f" cx="12" cy="12" r="3.6"/>',
  play: '<path class="f" d="M7.5 4.8v14.4L19 12z"/>',
  pause: '<path class="f" d="M7 5h3.2v14H7zM13.8 5H17v14h-3.2z"/>',
  previous: '<path d="M14.5 5.5L8 12l6.5 6.5"/>',
  next: '<path d="M9.5 5.5L16 12l-6.5 6.5"/>',
  back: '<path d="M7 5.5v13"/><path class="f" d="M18 6v12l-8-6z"/>',
  forward: '<path d="M17 5.5v13"/><path class="f" d="M6 6v12l8-6z"/>',
  full: '<path d="M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15"/>',
  light: '<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.5 1.5M17.2 17.2l1.5 1.5M18.7 5.3l-1.5 1.5M6.8 17.2l-1.5 1.5"/>',
  dark: '<path d="M20 14.3A8.3 8.3 0 0 1 9.7 4 8.3 8.3 0 1 0 20 14.3z"/>',
  system: '<circle cx="12" cy="12" r="8.5"/><path class="f" d="M12 3.5a8.5 8.5 0 0 1 0 17z"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3.1-3.1a4 4 0 0 0-5.7-5.7L12 6.3M14 10a4 4 0 0 0-5.7 0l-3.1 3.1a4 4 0 0 0 5.7 5.7l1.1-1.1"/>',
  up: '<path d="M6.5 14.5L12 9l5.5 5.5"/>',
  check: '<path d="M5 12.5L9.5 17 19 7.5"/>',
  alert: '<path d="M12 4L2.8 20h18.4zM12 10v4.5"/><circle class="f" cx="12" cy="17" r="1"/>',
  camera: '<path d="M4 8a2 2 0 0 1 2-2h2l1.5-2h5L16 6h2a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z"/><circle cx="12" cy="12.5" r="3.4"/>',
  cut: '<circle cx="6.5" cy="7" r="2.6"/><circle cx="6.5" cy="17" r="2.6"/><path d="M8.7 8.5L20 16.5M8.7 15.5L20 7.5"/>',
  share: '<circle cx="6.5" cy="12" r="2.6"/><circle cx="17" cy="6" r="2.6"/><circle cx="17" cy="18" r="2.6"/><path d="M8.8 10.7l5.9-3.4M8.8 13.3l5.9 3.4"/>',
  text: '<path d="M5 7.5V5h14v2.5M12 5v14M9.5 19h5"/>',
  picture: '<rect x="3.5" y="4.5" width="17" height="15" rx="2"/><circle class="f" cx="8.7" cy="9.5" r="1.6"/><path d="M4 17l5-4.5 3.5 3 3-2.7 4.5 4"/>',
  step: '<path d="M7 5.5v13"/><path class="f" d="M10.5 6v12l8-6z"/>',
  stepback: '<path d="M17 5.5v13"/><path class="f" d="M13.5 6v12l-8-6z"/>',
  leave: '<path d="M13.5 4.5h6v6M19.5 4.5l-8.5 8.5M17.5 14v3.5a2 2 0 0 1-2 2h-9a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2H10"/>',
  minimize: '<path d="M6.5 12h11"/>',
  maximize: '<rect x="6.5" y="6.5" width="11" height="11" rx="1.5"/>',
};

export function icon(name) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('class', 'icon');
  s.setAttribute('aria-hidden', 'true');
  if (!SHAPES[name]) throw new Error(`no icon ${name}`);
  s.innerHTML = SHAPES[name];
  return s;
}
for (const e of document.querySelectorAll('[data-icon]')) e.prepend(icon(e.dataset.icon));
