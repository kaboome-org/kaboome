// The panel beside the calendar (tasks or assistant), remembered per device.
export interface PanelState {
  open: boolean;
  tab: "tasks" | "chat";
  /** The panel alone, without the calendar. */
  wide: boolean;
}

const KEY = "kaboome.panel";
/** Up to 0.1: three independent panels. */
const OLD_KEY = "kaboome.panels";

function read(key: string): Record<string, unknown> | null {
  try {
    const p: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
    return p && typeof p === "object" ? (p as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

export function loadPanel(): PanelState {
  const p = read(KEY);
  if (p) return { open: p.open !== false, tab: p.tab === "chat" ? "chat" : "tasks", wide: p.wide === true };
  const old = read(OLD_KEY);
  if (old && (old.tasks || old.calendar || old.chat)) {
    const open = !!(old.tasks || old.chat);
    return { open, tab: old.tasks || !old.chat ? "tasks" : "chat", wide: open && !old.calendar };
  }
  return { open: true, tab: "tasks", wide: false };
}

export function savePanel(p: PanelState) {
  try {
    localStorage.setItem(KEY, JSON.stringify(p));
  } catch {
    /* per device convenience only */
  }
}
