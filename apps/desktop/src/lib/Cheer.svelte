<script lang="ts" module>
  // A small burst of emoji where the user started or finished something: a
  // moment of success, then gone. Quiet when the system asks for less motion.
  interface Particle {
    id: number;
    x: number;
    y: number;
    dx: number;
    dy: number;
    rot: number;
    emoji: string;
  }

  let particles = $state<Particle[]>([]);
  let seq = 0;

  const SETS = {
    start: ["💪", "🚀", "✨", "🔥"],
    done: ["🎉", "✅", "✨", "🌟", "🙌", "🥳"],
  } as const;

  /** Bursts from the middle of `anchor` (or the screen). */
  export function cheer(kind: keyof typeof SETS, anchor?: DOMRect) {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const x = anchor ? anchor.left + anchor.width / 2 : window.innerWidth / 2;
    const y = anchor ? anchor.top + Math.min(anchor.height, 40) / 2 : window.innerHeight / 3;
    const set = SETS[kind];
    const n = kind === "done" ? 14 : 7;
    const born: Particle[] = Array.from({ length: n }, (_, i) => {
      const angle = (i / n) * Math.PI * 2 + Math.random() * 0.6;
      const dist = (kind === "done" ? 70 : 45) + Math.random() * 40;
      return {
        id: ++seq,
        x,
        y,
        dx: Math.cos(angle) * dist,
        dy: Math.sin(angle) * dist - 30,
        rot: (Math.random() - 0.5) * 120,
        emoji: set[i % set.length],
      };
    });
    particles = [...particles, ...born];
    const ids = new Set(born.map((p) => p.id));
    setTimeout(() => (particles = particles.filter((p) => !ids.has(p.id))), 1000);
  }

  /** One of the encouraging lines (`cheer.start1..3`, `cheer.done1..3`). */
  export function cheerLine(kind: keyof typeof SETS): `cheer.${"start" | "done"}${1 | 2 | 3}` {
    return `cheer.${kind}${(1 + Math.floor(Math.random() * 3)) as 1 | 2 | 3}`;
  }
</script>

<div class="layer" aria-hidden="true">
  {#each particles as p (p.id)}
    <span class="p" style="left: {p.x}px; top: {p.y}px; --dx: {p.dx}px; --dy: {p.dy}px; --rot: {p.rot}deg">{p.emoji}</span>
  {/each}
</div>

<style>
  .layer {
    position: fixed;
    inset: 0;
    pointer-events: none;
    z-index: 100;
    overflow: hidden;
  }
  .p {
    position: absolute;
    font-size: 20px;
    line-height: 1;
    translate: -50% -50%;
    animation: fly 0.95s cubic-bezier(0.2, 0.7, 0.3, 1) forwards;
  }
  @keyframes fly {
    0% {
      transform: translate(0, 0) scale(0.4) rotate(0);
      opacity: 1;
    }
    70% {
      opacity: 1;
    }
    100% {
      transform: translate(var(--dx), calc(var(--dy) + 40px)) scale(1.1) rotate(var(--rot));
      opacity: 0;
    }
  }
</style>
