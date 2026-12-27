// Unified input: keyboard, gamepad (Gamepad API), mouse wheel.
// Emits abstract actions: up, down, left, right, confirm, back, menu, options,
// prevTab, nextTab, first, last. Directions repeat while held down.

const KEYS = {
  ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right',
  Enter: 'confirm', ' ': 'confirm',
  Escape: 'back', Backspace: 'back',
  Tab: 'menu', F1: 'menu',
  o: 'options', O: 'options',
  q: 'prevTab', Q: 'prevTab', e: 'nextTab', E: 'nextTab',
  Home: 'first', End: 'last',
};

// The "standard" mapping of the Gamepad API (Xbox / DualSense in Chromium).
const BUTTONS = {
  // 8 = View / Share (left), 9 = Menu / Options (right). Button 16 (Guide / PS) is missing
  // on purpose: `guide.rs` reads it natively and emits the "guide" event; if it were mapped
  // here too, one press would open the quick menu and close it right away.
  0: 'confirm', 1: 'back', 2: 'delete', 3: 'options', // 2 = square / X: deletes in the text popup only
  8: 'menu', 9: 'options',
  4: 'prevTab', 5: 'nextTab', 6: 'first', 7: 'last', // LB / RB, LT / RT (L1 / R1, L2 / R2)
  12: 'up', 13: 'down', 14: 'left', 15: 'right',
  11: 'mode', // R3: changes the character set of the on-screen keyboard
};
const DIRS = new Set(['up', 'down', 'left', 'right']);
const REPEATING = new Set([...DIRS, 'delete']); // held buttons that keep firing
// Sony controllers (DualShock 4, DualSense) have vendor ID 054c; WebView2 puts it in `id`.
const SONY = /054c|dualsense|dualshock|playstation|wireless controller/i;
const padKind = (p) => (SONY.test(p?.id || '') ? 'playstation' : 'xbox');
// A DualSense over Bluetooth sends the full report, which the webview cannot read, so the backend reads it
// and sends its buttons as events; they get this name so everything that matches gamepads by name still works.
const HID_DUALSENSE_ID = 'DualSense Wireless Controller (STANDARD GAMEPAD Vendor: 054c Product: 0ce6)';
const REPEAT_DELAY = 360;
const REPEAT_RATE = 95;
const STICK = 0.55;

// Steam Input (and similar tools) can turn a controller into keyboard keys while the controller is
// also read as a gamepad, so one press arrives twice. The source that fires an action first owns it
// for a while: the same action from the other source is dropped (and any key is dropped while a
// controller button is down, since the emulated key may differ from the button's action, as with
// B arriving as Enter). Held directions get a longer window
// because the emulated key only starts repeating after the OS repeat delay (~500 ms).
const DUPLICATE_MS = 120;
const DUPLICATE_DIR_MS = 700;
const KEY_SETTLE_MS = 30;
const PAD_ECHO_MS = 250; // keys this soon after any controller button come from the controller
const duplicateWindow =(a) => (DIRS.has(a) ? DUPLICATE_DIR_MS : DUPLICATE_MS);

export function createInput({ onAction, onDevice }) {
  const lastKey = new Map(); // action -> time of the latest keyboard press that was handled
  const lastPad = new Map(); // action -> time of the latest gamepad press that was handled
  let padActivity = -Infinity; // the last moment a controller button was down
  /** `true` if the other source handled this action a moment ago, so this one is an echo of it. */
  const echo = (other, a, now) => now - (other.get(a) ?? -Infinity) < duplicateWindow(a);

  let device = 'keyboard';
  let pad = 'xbox'; // type of the last gamepad used: 'xbox' or 'playstation'
  const setDevice = (d, kind = pad) => {
    if (d === device && kind === pad) return;
    device = d;
    pad = kind;
    onDevice?.(d, pad);
  };

  // --- Keyboard
  window.addEventListener('keydown', (ev) => {
    // Block browser shortcuts that would break the console experience.
    if (ev.key === 'F5' || (ev.ctrlKey && /^[rpfsu+=\-0]$/i.test(ev.key))) { ev.preventDefault(); return; }
    let a = KEYS[ev.key];
    // Typing in a text field: only Enter and Escape reach the interface; everything else is text.
    if (ev.target instanceof HTMLInputElement && ev.key !== 'Enter' && ev.key !== 'Escape') {
      a = null;
      // Steam Input turns the D-pad into arrow keys: in a text field they would also move the text cursor
      // (up / down jump to its start / end) while the controller already moves the on-screen keyboard.
      if (/^(Arrow(Up|Down|Left|Right)|Home|End)$/.test(ev.key) && allPads().length
        && (padHeld() || performance.now() - padActivity < PAD_ECHO_MS)) ev.preventDefault();
    }
    if (!a) return;
    ev.preventDefault();
    if (ev.repeat && !DIRS.has(a)) return;
    // With a controller connected the key waits a moment, so the gamepad loop can see the button
    // that Steam Input turned into this key (the key can arrive first).
    if (allPads().length) setTimeout(() => deliverKey(a), KEY_SETTLE_MS);
    else deliverKey(a);
  });

  function deliverKey(a) {
    // A controller button is down, or was a moment ago: the key is what Steam Input made of it
    // (possibly a different key than the button's own action, e.g. B arriving as Enter, and possibly
    // sent when the button is released). The gamepad loop handles the button itself.
    const now = performance.now();
    if (padHeld() || now - padActivity < PAD_ECHO_MS) return;
    if (echo(lastPad, a, now)) return;
    lastKey.set(a, now);
    setDevice('keyboard');
    onAction(a);
  }

  // --- Wheel: one focus step per tick
  let wheelAt = 0;
  window.addEventListener('wheel', (ev) => {
    const now = performance.now();
    if (now - wheelAt < 110) return;
    wheelAt = now;
    const vertical = Math.abs(ev.deltaY) >= Math.abs(ev.deltaX);
    const d = vertical ? ev.deltaY : ev.deltaX;
    if (!d) return;
    onAction(vertical ? (d > 0 ? 'down' : 'up') : (d > 0 ? 'right' : 'left'), { wheel: true });
  }, { passive: true });

  // --- Gamepad
  const held = new Map(); // action -> { next: timestamp }
  let polling = false;
  let lastPadId = null; // the controller that gave the latest input

  // Controllers the backend reads over HID, by serial number; shaped like Gamepad objects for `frame`.
  const hidPads = new Map();
  const allPads = () => [...(navigator.getGamepads ? [...navigator.getGamepads()].filter(Boolean) : []), ...hidPads.values()];
  /** An event from the backend with the state of a controller it reads itself. */
  function hidPad(e) {
    if (!e.connected) { hidPads.delete(e.serial); held.clear(); return; }
    hidPads.set(e.serial, {
      id: HID_DUALSENSE_ID,
      buttons: Array.from({ length: 18 }, (_, i) => ({ pressed: !!((e.buttons >> i) & 1) })),
      axes: [e.x, e.y],
    });
    startPolling();
  }

  /** Whether a controller button (or stick direction) that Lumen uses is pressed at this very moment. */
  function padHeld() {
    return allPads().some((p) => p.buttons.some((b, i) => b.pressed && BUTTONS[i])
      || Math.abs(p.axes[0] ?? 0) > STICK || Math.abs(p.axes[1] ?? 0) > STICK);
  }

  function frame(now) {
    const pads = allPads();
    if (!pads.length) { polling = false; held.clear(); return; }
    const active = new Map(); // action -> the gamepad that triggered it
    for (const p of pads) {
      p.buttons.forEach((b, i) => { if (b.pressed && BUTTONS[i]) active.set(BUTTONS[i], p); });
      const [x = 0, y = 0] = p.axes;
      if (x < -STICK) active.set('left', p); else if (x > STICK) active.set('right', p);
      if (y < -STICK) active.set('up', p); else if (y > STICK) active.set('down', p);
    }
    // Windows sends the controller state to inactive windows too: while you play, the presses
    // belong to the game. We mark them as held so they don't fire on their own when we regain focus.
    if (!document.hasFocus()) {
      held.clear();
      for (const a of active.keys()) held.set(a, { next: Infinity });
      requestAnimationFrame(frame);
      return;
    }
    const t = performance.now();
    // `held` still has the buttons of the previous frame, so the frame of a release counts too.
    if (active.size || held.size) padActivity = t;
    for (const [a, p] of active) {
      const h = held.get(a);
      if (!h) {
        held.set(a, { next: now + REPEAT_DELAY });
        if (echo(lastKey, a, t)) continue;
        lastPad.set(a, t);
        lastPadId = p.id;
        setDevice('gamepad', padKind(p));
        onAction(a);
      } else if (REPEATING.has(a) && now >= h.next) {
        h.next = now + REPEAT_RATE;
        if (echo(lastKey, a, t)) continue;
        lastPad.set(a, t);
        onAction(a, { repeat: true });
      }
    }
    for (const a of [...held.keys()]) if (!active.has(a)) held.delete(a);
    requestAnimationFrame(frame);
  }
  function startPolling() {
    if (polling) return;
    polling = true;
    requestAnimationFrame(frame);
  }
  window.addEventListener('gamepadconnected', (e) => { lastPadId = e.gamepad.id; setDevice('gamepad', padKind(e.gamepad)); startPolling(); });
  window.addEventListener('focus', startPolling);
  // A controller already connected at startup sets the type of the hints from the start.
  const first = navigator.getGamepads ? [...navigator.getGamepads()].find(Boolean) : null;
  if (first) pad = padKind(first);
  startPolling();

  // The `id` of the controller in use: the one that gave the latest input, if it is still connected,
  // else the first connected one. Null when there is no controller.
  function activePadId() {
    const pads = allPads();
    return (pads.find((p) => p.id === lastPadId) || pads[0])?.id ?? null;
  }

  return { get device() { return device; }, get pad() { return pad; }, get activePadId() { return activePadId(); }, setDevice, hidPad };
}
