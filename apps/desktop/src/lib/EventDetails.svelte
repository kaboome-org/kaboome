<script lang="ts">
  // Everything an event brings along from Google: video call, location, guests,
  // rooms, description and a link back to Google Calendar. Read-only.
  import { api, type Attendee, type EventDto } from "./api";
  import { t } from "./i18n/index.svelte";
  import Checklist from "./Checklist.svelte";
  const noop = async () => {};

  let { event, onError }: { event: EventDto; onError: (msg: string) => void } = $props();

  const email = (a: string) => a.replace(/^mailto:/i, "");
  const guests = $derived((event.attendees ?? []).filter((a) => !a.resource));
  const rooms = $derived((event.attendees ?? []).filter((a) => a.resource));
  const organizer = $derived(event.organizer ? email(event.organizer) : "");

  /** Google descriptions may contain HTML: shown as text only, line breaks kept. */
  const description = $derived.by(() => {
    const html = (event.notes ?? "").replace(/<br\s*\/?>/gi, "\n").replace(/<\/p>/gi, "\n");
    const doc = new DOMParser().parseFromString(html, "text/html");
    return (doc.body.textContent ?? "").trim();
  });

  function status(a: Attendee): string {
    switch (a.status) {
      case "ACCEPTED":
        return t("details.accepted");
      case "DECLINED":
        return t("details.declined");
      case "TENTATIVE":
        return t("details.tentative");
      case "NEEDS-ACTION":
        return t("details.noReply");
      default:
        return "";
    }
  }

  async function open(url: string) {
    try {
      await api.openUrl(url);
    } catch (e) {
      onError(String(e));
    }
  }
</script>

<div class="details">
  {#if event.conference}
    <button class="btn primary join" onclick={() => open(event.conference!)}>{t("details.join")}</button>
    <span class="url">{event.conference}</span>
    {#if event.meeting?.id}<span>ID · {event.meeting.id}</span>{/if}
    {#each event.meeting?.phones ?? [] as number}
      <span>☎ {number}</span>
    {/each}
  {/if}

  {#if event.location}
    <section>
      <h4>{t("details.location")}</h4>
      <p>{event.location}</p>
    </section>
  {/if}

  {#if rooms.length}
    <section>
      <h4>{t("details.rooms")}</h4>
      <ul>
        {#each rooms as r (r.address)}
          <li><span>{r.name || email(r.address)}</span>{#if status(r)}<small>{status(r)}</small>{/if}</li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if organizer || guests.length}
    <section>
      <h4>{t("details.guests", { n: guests.length })}</h4>
      <ul>
        {#if organizer}
          <li><span>{organizer}</span><small>{t("details.organizer")}</small></li>
        {/if}
        {#each guests.filter((g) => email(g.address) !== organizer) as g (g.address)}
          <li class={g.status.toLowerCase()}>
            <span title={email(g.address)}>{g.name || email(g.address)}</span>
            <small>{status(g)}{g.optional ? ` · ${t("details.optional")}` : ""}</small>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if description}
    <section>
      <h4>{t("details.description")}</h4>
      <p class="text">{description}</p>
    </section>
  {/if}

  {#if event.checklist?.lines.length}
    <section>
      <h4>{t("task.checklist")}</h4>
      <Checklist checklist={event.checklist} readonly onStep={noop} onLeft={noop} {onError} />
    </section>
  {/if}

  {#if event.link}
    <button class="link" onclick={() => open(event.link!)}>{t("details.openGoogle")}</button>
  {/if}
</div>

<style>
  .details {
    display: flex;
    flex-direction: column;
    gap: 12px;
    font-size: 13px;
    user-select: text;
  }
  .join {
    align-self: flex-start;
  }
  .url {
    color: var(--text-soft);
    font-size: 12px;
    margin-top: -8px;
    word-break: break-all;
  }
  h4 {
    margin: 0 0 4px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-soft);
  }
  p {
    margin: 0;
  }
  .text {
    white-space: pre-wrap;
    max-height: 220px;
    overflow-y: auto;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  li {
    display: flex;
    justify-content: space-between;
    gap: 12px;
  }
  li span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  li small {
    color: var(--text-soft);
    flex: none;
  }
  li.declined span {
    text-decoration: line-through;
    color: var(--text-soft);
  }
  .link {
    align-self: flex-start;
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font-size: 13px;
  }
</style>
