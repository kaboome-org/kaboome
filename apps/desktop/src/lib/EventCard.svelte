<script lang="ts">
  // An event at a glance: what, when, where, who. Changing it is one step further.
  import { accountLabel, accountStyle } from "./accounts.svelte";
  import type { EventDto } from "./api";
  import { fmtDayMonth, fmtRange, sameDay } from "./dates";
  import Dialog from "./Dialog.svelte";
  import EventDetails from "./EventDetails.svelte";
  import { t } from "./i18n/index.svelte";
  import Icon from "./Icon.svelte";
  import NativeRemove from "./NativeRemove.svelte";
  import { readReminder } from "./reminder";
  import { describeRule } from "./rrule";

  let {
    event,
    at,
    onEdit,
    onDelete,
    onRemoveNative,
    onError,
    onClose,
  }: {
    event: EventDto;
    at: { x: number; y: number };
    onEdit: () => void;
    /** Kaboome's own events; asks before it deletes. */
    onDelete: () => void;
    onRemoveNative: () => void;
    onError: (message: string) => void;
    onClose: () => void;
  } = $props();

  const own = $derived(event.origin !== "google");
  const canEdit = $derived(own || !!event.editable);
  const [start, end] = $derived([new Date(event.start), new Date(event.end)]);
  const when = $derived.by(() => {
    if (!event.all_day) return fmtRange(start, end);
    const last = new Date(end.getTime() - 1);
    return sameDay(start, last) ? t("strip.allDay", { day: fmtDayMonth(start) }) : `${fmtDayMonth(start)} – ${fmtDayMonth(last)}`;
  });
  const reminder = $derived(readReminder(event.notes));
</script>

{#snippet actions()}
  {#if canEdit}<button class="icon-btn" onclick={onEdit} aria-label={t(event.host_other ? "card.answer" : "event.edit")} title={t(event.host_other ? "card.answer" : "event.edit")}><Icon name="edit" /></button>{/if}
  {#if own && !event.host_other}<button class="icon-btn" onclick={onDelete} aria-label={t("common.delete")} title={t("common.delete")}><Icon name="trash" /></button>{/if}
{/snippet}

<Dialog label={t("pop.event", { title: event.title || t("common.untitledPlain") })} {at} width={400} {onClose} {actions}>
  <div class="head">
    <i style={accountStyle(event.account)} aria-hidden="true"></i>
    <div>
      <h2>{event.title || t("common.untitled")}</h2>
      <p>{when}</p>
    </div>
  </div>
  <ul>
    {#if event.repeat}<li><Icon name="repeat" size={18} />{describeRule(event.repeat, start)}</li>{/if}
    {#if reminder !== "none"}<li><Icon name="bell" size={18} />{t(reminder === "other" ? "card.ownReminders" : `reminder.${reminder}`)}</li>{/if}
    <li><Icon name="calendar" size={18} />{accountLabel(event.account)} · {t(event.busy ? "common.busy" : "common.free")}</li>
    {#if own && event.fixed}<li><Icon name="lock" size={18} />{t("card.fixed")}</li>{/if}
    {#if own}<li><Icon name={event.encrypt ? "lock" : "unlock"} size={18} />{t(event.encrypt ? "event.encryptHint" : "card.plain")}</li>{/if}
  </ul>
  <EventDetails {event} {onError} />
  {#if !own}
    {#if !event.editable}<p class="soft">{t("details.readOnly")}</p>{/if}
    <div class="remove"><NativeRemove {event} onRemove={onRemoveNative} /></div>
  {/if}
</Dialog>

<style>
  .head {
    display: flex;
    gap: 14px;
  }
  .head i {
    flex: none;
    width: 14px;
    height: 14px;
    border-radius: 4px;
    margin-top: 8px;
    background: var(--acc);
  }
  h2 {
    margin: 0;
    font-size: 22px;
    font-weight: 600;
    letter-spacing: -0.3px;
    line-height: 1.2;
    overflow-wrap: anywhere;
  }
  p {
    margin: 6px 0 0;
    font-size: 15px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
    color: var(--text-soft);
  }
  li {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .soft {
    color: var(--text-soft);
    font-size: 13px;
    margin: 0;
  }
  .remove {
    display: flex;
    justify-content: flex-end;
  }
</style>
