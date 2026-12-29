<script lang="ts" module>
  // Line icons on a 24 px grid, drawn with the text colour. Decoration only:
  // the button around one carries the label.
  export const ICONS = {
    calendar: "M4 8.5a3 3 0 0 1 3-3h10a3 3 0 0 1 3 3V17a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3zM4 10.5h16M8.5 3.5v4M15.5 3.5v4",
    calendarAdd: "M4 8.5a3 3 0 0 1 3-3h10a3 3 0 0 1 3 3V17a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3zM4 10h16M8.5 3.5v4M15.5 3.5v4M12 12.5v5M9.5 15h5",
    task: "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM8.5 12.2l2.5 2.5 4.5-5",
    focus: "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7z",
    home: "M4 11l8-7 8 7v8.5H4zM10 19.5v-5h4v5",
    mail: "M4 8a2.5 2.5 0 0 1 2.5-2.5h11A2.5 2.5 0 0 1 20 8v8a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 16zM4.5 8l7.5 5.5L19.5 8",
    chat: "M5 5.5h14a1.5 1.5 0 0 1 1.5 1.5v8a1.5 1.5 0 0 1-1.5 1.5h-7L8 20v-3.5H5A1.5 1.5 0 0 1 3.5 15V7A1.5 1.5 0 0 1 5 5.5zM8 9.5h8M8 12.5h5",
    plus: "M12 5v14M5 12h14",
    minus: "M5 12h14",
    close: "M6 6l12 12M18 6L6 18",
    check: "M5 12.5l4.5 4.5L19 7.5",
    left: "M15 5l-7 7 7 7",
    right: "M9 5l7 7-7 7",
    down: "M6 9l6 6 6-6",
    back: "M19 12H5M11 6l-6 6 6 6",
    forward: "M5 12h14M13 6l6 6-6 6",
    up: "M12 19V5M6 11l6-6 6 6",
    search: "M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13zM16 16l4.5 4.5",
    sync: "M19.5 9A8 8 0 0 0 5 8M4.5 4v4.5H9M4.5 15A8 8 0 0 0 19 16M19.5 20v-4.5H15",
    panel: "M6.5 5h11a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3h-11a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3zM14.5 5v14",
    clock: "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM12 7.5V12l3 2",
    place: "M12 21s-6.5-5.7-6.5-11a6.5 6.5 0 0 1 13 0c0 5.3-6.5 11-6.5 11zM12 7.7a2.3 2.3 0 1 0 0 4.6 2.3 2.3 0 0 0 0-4.6z",
    bell: "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15zM10 20.5h4",
    text: "M5 7h14M5 12h14M5 17h8",
    lock: "M8 10.5h8a2.5 2.5 0 0 1 2.5 2.5v4.5A2.5 2.5 0 0 1 16 20H8a2.5 2.5 0 0 1-2.5-2.5V13A2.5 2.5 0 0 1 8 10.5zM8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5",
    eye: "M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12zM12 9.2a2.8 2.8 0 1 0 0 5.6 2.8 2.8 0 0 0 0-5.6z",
    hidden: "M4 4l16 16M9.9 5.7A9 9 0 0 1 12 5.5c6 0 9.500 6.500 9.500 6.500a16 16 0 0 1-2.700 3.400M6.200 7.300A15.500 15.500 0 0 0 2.500 12S6 18.500 12 18.500a9 9 0 0 0 4.300-1.100M10 10.100a2.800 2.800 0 0 0 3.900 3.900",
    expand: "M13.5 4.5h6v6M19.5 4.5l-6.500 6.500M10.5 19.5h-6v-6M4.5 19.5l6.500-6.500",
    edit: "M5 19l1-4L16.5 4.5l3 3L9 18z",
    trash: "M5 7h14M9.5 7V4.5h5V7M7 7l1 13h8l1-13",
    settings: "M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM9 15a2 2 0 1 0 0 4 2 2 0 0 0 0-4z",
    moon: "M19.5 14A8 8 0 0 1 10 4.5a8 8 0 1 0 9.5 9.5z",
    devices: "M5 5h9a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM16.5 10h3A1.5 1.5 0 0 1 21 11.500v7a1.5 1.5 0 0 1-1.5 1.500h-3a1.5 1.5 0 0 1-1.5-1.500v-7a1.5 1.5 0 0 1 1.5-1.500zM6 19h6",
    help: "M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17zM9.7 9.5a2.3 2.3 0 1 1 3.3 2.2c-.7.4-1 .8-1 1.6M12 16.3v.1",
    play: "M8 5.5l10 6.5-10 6.500z",
    pause: "M8.5 6v12M15.5 6v12",
    repeat: "M17 3.500l3 3-3 3M4 11.500V10a3.5 3.5 0 0 1 3.5-3.500H20M7 20.500l-3-3 3-3M20 12.500V14a3.5 3.5 0 0 1-3.5 3.500H4",
    pin: "M9 4.500h6M10 4.500v5.500l-3 3.500h10L14 10V4.500M12 13.500v6",
    people: "M9 5.500a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM3.5 19a5.5 5.5 0 0 1 11 0M15.5 6a3 3 0 0 1 0 5.500M17 14a5.5 5.5 0 0 1 3.5 5",
    history: "M4.5 5v4.500H9M5 9.500A7.5 7.5 0 1 1 4.5 13M12 8v4.500l3 1.5",
    inbox: "M4 13l2.5-7.500h11L20 13v5.500H4zM4 13h4.500l1 2.500h5l1-2.500H20",
  } as const;
  export type IconName = keyof typeof ICONS;
</script>

<script lang="ts">
  let { name, size = 20, stroke = 1.8 }: { name: IconName; size?: number; stroke?: number } = $props();
</script>

<svg viewBox="0 0 24 24" width={size} height={size} stroke-width={stroke} aria-hidden="true"><path d={ICONS[name]} /></svg>

<style>
  svg {
    fill: none;
    stroke: currentColor;
    stroke-linecap: round;
    stroke-linejoin: round;
    flex: none;
    display: block;
  }
</style>
