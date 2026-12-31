<script lang="ts">
  // Guests of an event: chosen ones as chips, a search field with ranked
  // suggestions (people from the calendar, groups, address books, a typed address).
  import { t } from "./i18n/index.svelte";
  import { api, type Attendee, type Person } from "./api";
  import { addGuest, emailOf, guestLabel, removeGuest } from "./guests";

  let {
    guests,
    onChange,
    labelledby,
  }: { guests: Attendee[]; onChange: (next: Attendee[]) => void; labelledby: string } = $props();

  let query = $state("");
  let results = $state<Person[]>([]);
  let active = $state(0);
  let open = $state(false);
  let seq = 0;
  /** Group members known so far: their chips carry the badge too. */
  let kaboome = $state<Set<string>>(new Set());

  async function search(q: string) {
    const mine = ++seq;
    try {
      const found = await api.people(q);
      if (mine !== seq) return;
      results = found.filter((p) => !guests.some((g) => emailOf(g.address) === p.email));
      for (const p of found) if (p.kaboome) kaboome.add(p.email);
      kaboome = new Set(kaboome);
      active = 0;
    } catch {
      results = [];
    }
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  function onInput() {
    open = true;
    clearTimeout(timer);
    timer = setTimeout(() => search(query), 120);
  }

  function pick(p: Person) {
    onChange(addGuest(guests, p));
    query = "";
    results = [];
    open = false;
  }

  function onKey(ev: KeyboardEvent) {
    if (!open || !results.length) {
      if (ev.key === "Enter" && query.trim()) {
        ev.preventDefault();
        search(query).then(() => results[0] && pick(results[0]));
      }
      return;
    }
    if (ev.key === "ArrowDown") {
      ev.preventDefault();
      active = (active + 1) % results.length;
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault();
      active = (active - 1 + results.length) % results.length;
    } else if (ev.key === "Enter") {
      ev.preventDefault();
      pick(results[active]);
    } else if (ev.key === "Escape") {
      ev.stopPropagation();
      open = false;
    }
  }

  const STATUS: Record<string, string> = {
    ACCEPTED: "people.accepted",
    DECLINED: "people.declined",
    TENTATIVE: "people.tentative",
    "NEEDS-ACTION": "people.pending",
  };
</script>

<div class="picker">
  {#if guests.length}
    <ul class="chips" aria-labelledby={labelledby}>
      {#each guests as g (g.address)}
        {const email = $derived(emailOf(g.address))}
        <li class="chip" title={email}>
          <span>{guestLabel(g)}</span>
          {#if kaboome.has(email)}<span class="badge" title={t("people.kaboomeHint")}>Kaboome</span>{/if}
          {#if STATUS[g.status]}<small class={`st ${g.status.toLowerCase()}`}>{t(STATUS[g.status] as "people.accepted")}</small>{/if}
          <button type="button" class="x" aria-label={t("people.remove", { name: guestLabel(g) })} onclick={() => onChange(removeGuest(guests, email))}>×</button>
        </li>
      {/each}
    </ul>
  {/if}
  <div class="search">
    <input
      type="text"
      role="combobox"
      aria-expanded={open && results.length > 0}
      aria-controls="people-list"
      aria-autocomplete="list"
      aria-labelledby={labelledby}
      aria-activedescendant={open && results.length ? `person-${active}` : undefined}
      placeholder={t("people.placeholder")}
      autocomplete="off"
      bind:value={query}
      oninput={onInput}
      onfocus={() => {
        open = true;
        search(query);
      }}
      onblur={() => setTimeout(() => (open = false), 150)}
      onkeydown={onKey}
    />
    {#if open && results.length}
      <ul class="list" id="people-list" role="listbox">
        {#each results as p, i (p.email)}
          <li
            id={`person-${i}`}
            role="option"
            aria-selected={i === active}
            class={{ active: i === active }}
            onmousedown={(ev) => {
              ev.preventDefault();
              pick(p);
            }}
          >
            <span class="name">{p.name || p.email}</span>
            {#if p.name}<span class="mail">{p.email}</span>{/if}
            {#if p.kaboome}<span class="badge" title={t("people.kaboomeHint")}>Kaboome</span>{/if}
            <small class="src">{t(`people.source.${p.source}`)}</small>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</div>

<style>
  .picker {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .chips {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border: 1px solid var(--line);
    border-radius: 16px;
    padding: 2px 4px 2px 10px;
    font-size: 13px;
  }
  .x {
    border: 0;
    background: none;
    padding: 0 4px;
    font-size: 15px;
    line-height: 1;
    color: var(--text-soft);
  }
  .badge {
    font-size: 10px;
    font-weight: 600;
    border-radius: 8px;
    padding: 1px 6px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .st {
    color: var(--text-soft);
  }
  .st.accepted {
    color: var(--ok, var(--accent));
  }
  .st.declined {
    color: var(--danger);
  }
  .search {
    position: relative;
  }
  .search input {
    width: 100%;
    box-sizing: border-box;
  }
  .list {
    position: absolute;
    z-index: 2;
    left: 0;
    right: 0;
    top: calc(100% + 2px);
    list-style: none;
    margin: 0;
    padding: 4px 0;
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    max-height: 240px;
    overflow-y: auto;
  }
  .list li {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 10px;
    font-size: 13px;
    cursor: pointer;
  }
  .list li.active {
    background: var(--accent-soft);
  }
  .mail,
  .src {
    color: var(--text-soft);
  }
  .src {
    margin-left: auto;
  }
</style>
