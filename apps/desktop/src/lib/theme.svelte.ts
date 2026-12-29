// Light, dark, or as the system says: a choice per device. The root element
// carries the result as `data-theme`; the colours for it are in app.css.
export type Theme = "system" | "light" | "dark";
export const THEMES: Theme[] = ["system", "light", "dark"];

const KEY = "kaboome.theme";

function load(): Theme {
  try {
    const saved = localStorage.getItem(KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    /* no storage: follow the system */
  }
  return "system";
}

const systemDark = window.matchMedia("(prefers-color-scheme: dark)");
let choice = $state<Theme>(load());
let system = $state<"light" | "dark">(systemDark.matches ? "dark" : "light");
const shown = $derived(choice === "system" ? system : choice);

function apply() {
  document.documentElement.setAttribute("data-theme", shown);
}

export const theme = {
  /** What the user chose. */
  get choice(): Theme {
    return choice;
  },
  /** What is shown. */
  get shown(): "light" | "dark" {
    return shown;
  },
  set(next: Theme) {
    choice = next;
    apply();
    try {
      localStorage.setItem(KEY, next);
    } catch {
      /* per device convenience only */
    }
  },
};

/** Called once at the start, before anything is drawn. */
export function startTheme() {
  systemDark.addEventListener("change", (e) => {
    system = e.matches ? "dark" : "light";
    apply();
  });
  apply();
}
