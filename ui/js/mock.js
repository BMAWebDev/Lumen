// Mock data for developing the interface in a browser (no backend).
// The games and images are made up and generated as SVG.

const listeners = {};
export function listen(event, cb) {
  (listeners[event] ||= []).push(cb);
  return Promise.resolve(() => {});
}
function emit(event, payload) {
  (listeners[event] || []).forEach((cb) => cb(payload));
}

const x = (t) => t.replace(/&/g, '&amp;').replace(/</g, '&lt;');
const uri = (svg) => 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(svg);

function shapes(v, h1, h2, w, hgt) {
  const k = w / 600;
  switch (v % 4) {
    case 0: // mountain ridges
      return `<path d="M0 ${hgt * 0.72} L${w * 0.22} ${hgt * 0.42} L${w * 0.4} ${hgt * 0.6} L${w * 0.62} ${hgt * 0.3} L${w} ${hgt * 0.68} V${hgt} H0Z" fill="hsl(${h2} 60% 10%)" opacity=".85"/>
              <path d="M0 ${hgt * 0.82} L${w * 0.3} ${hgt * 0.62} L${w * 0.55} ${hgt * 0.78} L${w * 0.8} ${hgt * 0.58} L${w} ${hgt * 0.74} V${hgt} H0Z" fill="hsl(${h2} 70% 6%)"/>`;
    case 1: // rings
      return [1, 2, 3, 4].map((i) => `<circle cx="${w * 0.66}" cy="${hgt * 0.4}" r="${70 * i * k}" stroke="hsl(${h1} 90% 80%)" stroke-opacity="${0.5 - i * 0.1}" stroke-width="${6 * k}" fill="none"/>`).join('');
    case 2: // diagonal stripes
      return [0, 1, 2, 3, 4, 5].map((i) => `<rect x="${(i * 130 - 200) * k}" y="${-100 * k}" width="${46 * k}" height="${hgt * 1.6}" fill="hsl(${h1} 85% 70%)" opacity="${0.08 + i * 0.03}" transform="rotate(28 ${w / 2} ${hgt / 2})"/>`).join('');
    default: // sun on the horizon
      return `<circle cx="${w * 0.5}" cy="${hgt * 0.62}" r="${150 * k}" fill="hsl(${h1} 95% 70%)" opacity=".9"/>
              <rect y="${hgt * 0.62}" width="${w}" height="${hgt * 0.38}" fill="hsl(${h2} 70% 8%)"/>
              ${[0, 1, 2, 3].map((i) => `<rect x="0" y="${hgt * (0.66 + i * 0.07)}" width="${w}" height="${3 * k}" fill="hsl(${h1} 90% 70%)" opacity="${0.5 - i * 0.1}"/>`).join('')}`;
  }
}

function cover(name, h1, h2, v) {
  const size = name.length > 14 ? 44 : 56;
  return uri(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 600">
    <defs>
      <linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${h1} 70% 46%)"/><stop offset="1" stop-color="hsl(${h2} 75% 14%)"/></linearGradient>
      <radialGradient id="r" cx=".7" cy=".25" r=".7"><stop offset="0" stop-color="hsl(${h1} 95% 78%)" stop-opacity=".75"/><stop offset="1" stop-color="hsl(${h1} 95% 78%)" stop-opacity="0"/></radialGradient>
      <linearGradient id="f" x1="0" y1="0" x2="0" y2="1"><stop offset=".55" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".55"/></linearGradient>
    </defs>
    <rect width="600" height="600" fill="url(#g)"/><rect width="600" height="600" fill="url(#r)"/>
    ${shapes(v, h1, h2, 600, 600)}
    <rect width="600" height="600" fill="url(#f)"/>
    <text x="44" y="548" font-family="Segoe UI, Arial, sans-serif" font-size="${size}" font-weight="800" fill="#fff" letter-spacing="1">${x(name.toUpperCase())}</text>
  </svg>`);
}

function hero(h1, h2, v) {
  return uri(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1920 1080">
    <defs>
      <linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${h2} 70% 14%)"/><stop offset="1" stop-color="hsl(${h1} 65% 38%)"/></linearGradient>
      <radialGradient id="r" cx=".72" cy=".3" r=".55"><stop offset="0" stop-color="hsl(${h1} 95% 75%)" stop-opacity=".8"/><stop offset="1" stop-color="hsl(${h1} 95% 75%)" stop-opacity="0"/></radialGradient>
    </defs>
    <rect width="1920" height="1080" fill="url(#g)"/><rect width="1920" height="1080" fill="url(#r)"/>
    ${shapes(v, h1, h2, 1920, 1080)}
  </svg>`);
}

function logo(name) {
  return uri(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 300">
    <text x="0" y="200" font-family="Segoe UI, Arial, sans-serif" font-size="${Math.min(140, Math.round(1250 / name.length))}" font-weight="900" fill="#fff" letter-spacing="4">${x(name.toUpperCase())}</text>
    <rect x="4" y="232" width="220" height="10" fill="#fff" opacity=".8"/>
  </svg>`);
}

const DAY = 86400;
const now = Math.floor(Date.now() / 1000);
const DATA = [
  ['Ashfall Requiem', 'steam', 18, 250, 0, 2 * 3600, 54 * 3600, true],
  ['Neon Meridian', 'steam', 300, 240, 3, DAY * 1, 12 * 3600, true],
  ['Tidebound', 'xbox', 190, 215, 0, DAY * 3, 31 * 3600, false],
  ['Ironvale Tactics', 'steam', 32, 8, 2, DAY * 6, 140 * 3600, true],
  ['Starlight Courier', 'xbox', 265, 230, 1, DAY * 9, 7 * 3600, false],
  ['Hollow Crown', 'steam', 350, 280, 0, DAY * 15, 22 * 3600, true],
  ['Velocity Run', 'steam', 48, 20, 2, DAY * 40, 3 * 3600, false],
  ['Frostline', 'xbox', 200, 230, 0, DAY * 80, 9 * 3600, true],
  ['Kintsugi', 'steam', 42, 350, 3, 0, 0, false],
  ['Echo Protocol', 'steam', 170, 210, 1, 0, 0, true],
  ['Saltmarsh', 'xbox', 150, 190, 0, 0, 0, false],
  ['Orbital Gardens', 'steam', 120, 260, 1, 0, 0, true],
  ['Last Lantern', 'steam', 28, 280, 3, 0, 0, false],
  ['Cinder & Sage', 'xbox', 15, 340, 2, 0, 0, false],
  ['Paper Skies', 'steam', 205, 245, 3, 0, 0, true],
  ['Moth & Mirror', 'steam', 290, 330, 1, 0, 0, false],
  ['Driftwood Atlas', 'local', 35, 200, 0, 0, 0, false],
  ['Glass Harbor', 'steam', 160, 220, 2, 0, 0, false],
  ['Embers of Vael', 'steam', 8, 300, 0, 0, 0, false],
];
// Owned on Steam but not installed: shown greyed out.
const NOT_INSTALLED = new Set(['Glass Harbor', 'Embers of Vael']);

const games = DATA.map(([name, source, h1, h2, v, ago, play, hasLogo], i) => ({
  id: `${source}:${i}`,
  source,
  name,
  installed: !NOT_INSTALLED.has(name),
  installDir: NOT_INSTALLED.has(name) ? '' : `C:\\Games\\${name}`,
  launchUri: '',
  cover: [cover(name, h1, h2, v)],
  hero: i % 5 === 4 ? [] : [hero(h1, h2, v)],
  logo: hasLogo ? [logo(name)] : [],
  sizeBytes: (8 + i * 3.7) * 1e9,
}));
const stats = {};
DATA.forEach(([, , , , , ago, play], i) => {
  if (ago) stats[games[i].id] = { playtimeSec: play, lastPlayed: now - ago, launches: 3 + i };
});
const settings = { desktopControl: false, desktopAutoKeyboard: true, desktopMouseSpeed: 6, desktopScrollSpeed: 6, desktopMap: {}, minimizeOnLaunch: true, pauseGame: true, sounds: true, music: true, onlineArt: true, reduceMotion: false, autostart: false, startOnPad: false, checkUpdates: true, language: 'en', gameFolders: [] };
let running = null;
const installs = {};
const accounts = {}; // connected store accounts: id -> user name
let audioOut = 'a';
const AUDIO = [['a', 'Speakers (Realtek Audio)'], ['b', 'Headphones (Razer Kraken)'], ['c', 'LG TV (NVIDIA High Definition Audio)']];
let btPaired = [{ id: 'bt1', name: 'DualSense Wireless Controller', connected: true, paired: true, controller: true }, { id: 'bt2', name: 'Razer Kraken BT', connected: false, paired: true, controller: false }];
const btNearby = [{ id: 'bt3', name: 'Xbox Wireless Controller', connected: false, paired: false, controller: true }, { id: 'bt4', name: 'JBL Flip 6', connected: false, paired: false }];
let video = { mode: 'extend', displays: [{ id: '\\\\.\\DISPLAY1', name: 'DELL U2723QE', width: 3840, height: 2160, primary: true }, { id: '\\\\.\\DISPLAY2', name: 'LG TV', width: 1920, height: 1080, primary: false }] };
let favorites = games.slice(0, 4).map((g) => g.id);

export async function invoke(cmd, args) {
  switch (cmd) {
    case 'get_state':
      return { games: [...games], favorites: [...favorites], stats, settings: { ...settings }, theme: {}, themeDir: 'C:\\Users\\you\\AppData\\Roaming\\dev.lumen.launcher\\theme', running, user: 'Andrei', version: '0.1.0' };
    case 'scan_library':
      setTimeout(() => emit('library', { games: [...games], warnings: [] }), 700);
      return;
    case 'launch_game':
      running = { id: args.id, started: false };
      setTimeout(() => { if (running) { running.started = true; emit('game-started', { id: args.id, seconds: 0, detected: true }); } }, 1800);
      setTimeout(() => { if (running?.started) { running = null; emit('game-exited', { id: args.id, seconds: 4380, detected: true }); } }, 9000);
      return;
    case 'game_present':
      return !!games.find((g) => g.id === args.id)?.installed;
    case 'install_game':
      installs[args.id] = Date.now();
      return;
    case 'install_space':
      return { size: 62e9, free: 214e9, drive: 'D:' };
    case 'install_progress': {
      const t0 = installs[args.id];
      if (!t0 || Date.now() - t0 < 2500) return null;
      const total = 12e9;
      const done = Math.min(total, ((Date.now() - t0 - 2500) / 9000) * total);
      if (done >= total) games.find((g) => g.id === args.id).installed = true;
      return { installed: done >= total, done, total };
    }
    case 'cancel_launch':
      if (running && !running.started) running = null;
      return;
    case 'resume_game':
      if (!running?.started) throw new Error('No game is running.');
      return;
    case 'close_game':
      if (!running) return false;
      // Launch not detected yet: the interface clears its own state.
      if (!running.started) { running = null; return true; }
      { const id = running.id; running = null; setTimeout(() => emit('game-exited', { id, seconds: 1260, detected: true }), 400); }
      return false;
    case 'set_language':
      settings.language = args.language;
      return { ...settings };
    case 'set_bluetooth_name': {
      const names = { ...(settings.bluetoothNames || {}) };
      if (args.name.trim()) names[args.id] = args.name.trim(); else delete names[args.id];
      settings.bluetoothNames = names;
      return { ...settings };
    }
    case 'desktop_layout':
      return {
        buttons: ['a', 'b', 'x', 'y', 'lb', 'rb', 'lt', 'rt', 'view', 'menu', 'l3', 'r3', 'up', 'down', 'left', 'right'],
        actions: ['none', 'left_click', 'right_click', 'middle_click', 'enter', 'escape', 'tab', 'backspace', 'space', 'delete', 'up', 'down', 'left', 'right', 'page_up', 'page_down', 'home', 'end', 'win', 'alt_tab', 'back', 'forward', 'task_view', 'show_desktop', 'close_window', 'keyboard'],
        defaults: { a: 'left_click', b: 'escape', x: 'enter', y: 'keyboard', lb: 'back', rb: 'alt_tab', lt: 'right_click', rt: 'left_click', view: 'tab', menu: 'win', l3: 'middle_click', r3: 'none', up: 'up', down: 'down', left: 'left', right: 'right' },
      };
    case 'set_desktop_speed':
      if (args.mouse != null) settings.desktopMouseSpeed = args.mouse;
      if (args.scroll != null) settings.desktopScrollSpeed = args.scroll;
      return { ...settings };
    case 'set_desktop_button':
      if (args.button == null) settings.desktopMap = {};
      else settings.desktopMap = { ...settings.desktopMap, [args.button]: args.action };
      return { ...settings };
    case 'osk_type': case 'osk_edit': case 'osk_close':
      return null;
    case 'set_setting':
      settings[args.key] = args.value;
      return { ...settings };
    case 'add_game_folder':
      if (!settings.gameFolders.includes('D:\\Games')) settings.gameFolders.push('D:\\Games');
      return { ...settings, gameFolders: [...settings.gameFolders] };
    case 'remove_game_folder':
      settings.gameFolders = settings.gameFolders.filter((f) => f !== args.path);
      return { ...settings, gameFolders: [...settings.gameFolders] };
    case 'add_game': {
      // A manually added game, without a cover, only with the executable's icon.
      if (games.some((g) => g.id === 'manual:lantern')) throw new Error('Paper Lantern is already in the library.');
      games.push({
        id: 'manual:lantern', source: 'local', name: 'Paper Lantern', installDir: 'D:\\Games\\Paper Lantern',
        launchUri: '', launchArgs: [], cover: [], hero: [], logo: [], sizeBytes: 3.2e9,
        icon: uri('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect x="8" y="8" width="48" height="48" rx="12" fill="#f5b84a"/><path d="M32 16c8 8 10 16 0 32-10-16-8-24 0-32z" fill="#7a3a00"/></svg>'),
      });
      return 'Paper Lantern';
    }
    case 'remove_game': {
      const i = games.findIndex((g) => g.id === args.id);
      if (i < 0) return;
      if (!args.id.startsWith('manual:')) throw new Error('Only games you added by hand can be removed.');
      games.splice(i, 1);
      favorites = favorites.filter((f) => f !== args.id);
      return;
    }
    case 'set_favorite':
      favorites = favorites.filter((f) => f !== args.id);
      if (args.on) favorites.push(args.id);
      return [...favorites];
    case 'uninstall_game': {
      const g = games.find((x) => x.id === args.id);
      if (!g) throw new Error('The game is no longer in the library.');
      if (g.source === 'local') throw new Error('The game has no uninstaller. Open the game location and delete the folder manually.');
      if (g.source === 'steam') setTimeout(() => { g.installed = false; g.installDir = ''; }, 4000); // Steam finishes later
      if (g.source === 'steam') return { done: false, message: 'Confirm the uninstall in the Steam window, then refresh the library.' };
      games.splice(games.indexOf(g), 1);
      return { done: true, message: `${g.name} was uninstalled.` };
    }
    case 'accounts_list':
      return [
        { id: 'epic', name: 'Epic Games', loginUrl: 'https://example.invalid/login', connected: !!accounts.epic, user: accounts.epic || '', syncedAt: accounts.epic ? Math.floor(Date.now() / 1000) : 0, count: accounts.epic ? 12 : 0 },
        { id: 'ubisoft', name: 'Ubisoft Connect', loginUrl: null, connected: !!accounts.ubisoft, user: accounts.ubisoft || '', syncedAt: accounts.ubisoft ? Math.floor(Date.now() / 1000) : 0, count: accounts.ubisoft ? 7 : 0 },
      ];
    case 'account_open_login':
      return;
    case 'account_login':
      // Ubisoft asks for a verification code once, as an account with two-factor authentication does.
      if (args.id === 'ubisoft' && args.fields.email && !args.fields.code) return { status: 'needsCode', note: 'Ubisoft sent a verification code. Enter it to finish.' };
      accounts[args.id] = args.id === 'epic' ? 'Player One' : 'player.one';
      return { status: 'connected', note: '' };
    case 'account_logout':
      delete accounts[args.id];
      return;
    case 'account_sync':
      return accounts[args.id] ? 12 : 0;
    case 'detect_platforms':
      return [['steam', 'Steam'], ['epic', 'Epic Games Store'], ['gog', 'GOG Galaxy'], ['ea', 'EA app'], ['battlenet', 'Battle.net'], ['xbox', 'Xbox']].map(([id, name]) => ({ id, name, icon: id === 'gog' || id === 'ea' ? null : uri(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect x="6" y="6" width="52" height="52" rx="12" fill="#fff"/><text x="32" y="43" text-anchor="middle" font-size="32" font-weight="800" fill="#223">${name[0]}</text></svg>`) })).concat({ id: 'ubisoft', name: 'Ubisoft Connect', icon: null, installed: false });
    case 'open_platform':
      return;
    case 'uninstall_platform':
      return 'Follow the uninstaller\'s steps.';
    case 'audio_outputs':
      return AUDIO.map(([id, name]) => ({ id, name, current: id === audioOut }));
    case 'set_audio_output':
      audioOut = args.id;
      return;
    case 'video_state':
      return JSON.parse(JSON.stringify(video));
    case 'set_primary_display':
      video.displays.forEach((d) => { d.primary = d.id === args.id; });
      return;
    case 'set_display_mode':
      video.mode = args.mode;
      return;
    case 'pad_active_connection':
      return globalThis.__padVia || 'bluetooth'; // tests can switch it
    case 'usb_devices':
      return [{ id: 'USB\\VID_054C&PID_0CE6\\1', name: 'DualSense Wireless Controller' }];
    case 'bluetooth_paired':
      return btPaired.map((d) => ({ ...d }));
    case 'bluetooth_scan':
      await new Promise((r) => setTimeout(r, 1500));
      return btNearby.filter((d) => !btPaired.some((p) => p.id === d.id));
    case 'bluetooth_pair':
      btPaired.push({ ...btNearby.find((d) => d.id === args.id), paired: true });
      return;
    case 'bluetooth_remove':
      btPaired = btPaired.filter((d) => d.id !== args.id);
      return;
    case 'theme_file':
      throw new Error('no theme');
    case 'check_update':
      await new Promise((r) => setTimeout(r, 600));
      return { version: '0.3.0', url: 'https://github.com/BMAWebDev/Lumen/releases' };
    case 'check_os_updates':
      await new Promise((r) => setTimeout(r, 900));
      return { count: 2, titles: ['2026-11 Security Update (KB5132061)', 'Security Intelligence Update for Microsoft Defender Antivirus'], rebootRequired: false };
    case 'install_os_updates':
      await new Promise((r) => setTimeout(r, 2500));
      return { installed: 2, failed: 0, rebootRequired: true };
    case 'open_windows_update':
      return;
    case 'install_update':
      await new Promise((r) => setTimeout(r, 1200));
      throw new Error('Mock: nothing to install.');
    case 'clock_24h':
      return true;
    case 'battery':
      return { percent: 64, charging: false, plugged: false };
    case 'pad_batteries':
      return [{ kind: 'playstation', percent: 75, charging: false, connection: 'usb' }, { kind: 'xbox', percent: 26, charging: false, connection: 'bluetooth' }];
    default:
      return null;
  }
}

// Lets you simulate the Guide button from the console: lumenGuide()
window.lumenGuide = () => emit('guide', null);
window.lumenPadInput = (p) => emit('pad-input', p); // simulates a controller read over HID by the backend
